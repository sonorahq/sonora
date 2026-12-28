//! How a queue goes on by itself: the station it follows, the recommendations smart shuffle mixes in
//! and the similar songs autoplay puts behind it.
//!
//! [`Order`] decides what is asked for, when, and what becomes of the answer. The app only
//! carries the request to the provider. After every change it asks for whatever
//! [`Order::wants`] names, hands the answer to [`Order::land`] and then calls [`Order::go_on`].

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result};
use music::connect::Repeat;
use music::features::{AiMarks, Radio};
use music::{Features, MusicApi, Track, TrackId};

use super::{Order, QueueKind, tagged};
use crate::ai::drop_marked;
use crate::library::Shelf;
use crate::live::ListenMode;
use crate::origin::{Origin, Provenance, Whence};
use crate::smart::{self, Mixed, Source, Supply};
use crate::station::{self, Next, Station, Stretch, runs_low, unheard};

/// How many similar songs one answer adds behind the queue.
const SIMILAR_LIMIT: usize = 20;

/// Numbers every request ever made, so an answer meant for another order is never taken for one
/// of this order's own.
static TICKETS: AtomicU64 = AtomicU64::new(1);

/// What a queue needs to go on, which tells the app whose provider to ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Want {
    /// More of the station the queue follows.
    Station(Origin),
    /// Songs for smart shuffle to mix into the collection the queue plays.
    Recommendations(Origin),
    /// Songs like the one that plays.
    Similar(TrackId),
}

impl Want {
    /// The shelf whose provider is to be asked.
    pub fn shelf(&self) -> Shelf {
        match self {
            Self::Station(source) | Self::Recommendations(source) => source.shelf(),
            Self::Similar(seed) => Shelf::of_track(seed),
        }
    }
}

/// A request for more songs, made by [`Order::ask`]. A newer one replaces it.
#[derive(Clone, Debug)]
pub struct Request<O> {
    ticket: u64,
    /// What the songs it brings are queued with.
    origin: O,
    kind: Kind,
}

#[derive(Clone, Debug)]
enum Kind {
    Station {
        source: Origin,
        from: Option<Next>,
    },
    Recommendations {
        mixed: Mixed,
        from: Source,
    },
    Similar {
        seed: TrackId,
        heard: HashSet<TrackId>,
    },
}

/// What a provider answered to a [`Request`].
#[derive(Clone, Debug)]
pub struct Fetched {
    tracks: Vec<Track>,
    next: After,
}

/// Where the next request of the same kind goes on.
#[derive(Clone, Debug)]
enum After {
    Station(Option<Next>),
    Recommendations(Option<Source>),
}

impl From<Stretch> for Fetched {
    fn from((tracks, next): Stretch) -> Self {
        Self {
            tracks,
            next: After::Station(next),
        }
    }
}

/// The request that is out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    ticket: u64,
    pub(super) want: Asking,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asking {
    Station,
    Recommendations,
    Similar,
}

/// What became of the answer to a [`Request`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Landing<O> {
    /// The queue had moved on from the request, so nothing changed.
    Overtaken,
    /// The queue took what came, which may be nothing new.
    Taken,
    /// The radio the listener started never brought a song.
    NoRadio(O),
    /// The similar songs could not be fetched.
    NoSimilar(O),
}

impl<O> Request<O> {
    /// Asks the provider behind `client`, which has `features`. With `skip_ai` the songs it marks
    /// as made by AI are left out.
    pub async fn fetch(
        &self,
        client: &dyn MusicApi,
        features: &Features,
        skip_ai: bool,
    ) -> Result<Fetched> {
        match &self.kind {
            Kind::Station { source, from } => {
                let stretch = source
                    .station_stretch(client, features, from.as_ref(), skip_ai)
                    .await?;
                Ok(stretch.into())
            }
            Kind::Recommendations { mixed, from } => {
                let (mut tracks, next) = smart::draw(client, features, mixed, from.clone()).await?;
                if skip_ai {
                    drop_marked(features.get::<dyn AiMarks>(), &mut tracks).await;
                }
                Ok(Fetched {
                    tracks,
                    next: After::Recommendations(next),
                })
            }
            Kind::Similar { seed, heard } => {
                let radio = features
                    .get::<dyn Radio>()
                    .context("the provider seeds no radio")?;
                let marks = match skip_ai {
                    true => features.get::<dyn AiMarks>(),
                    false => None,
                };
                let tracks =
                    station::unheard_radio(&*radio, &seed.to_string(), heard, marks).await?;
                Ok((tracks, None).into())
            }
        }
    }
}

impl<O: Provenance> Order<O> {
    /// Whether similar songs follow the queue once it runs out, as the listener set it.
    pub fn autoplay(&self) -> bool {
        self.autoplay
    }

    /// Turns the similar songs on, which asks for new ones, or off, which drops them.
    pub fn set_autoplay(&mut self, on: bool) {
        self.autoplay = on;
        self.seeded = None;
        if !on {
            self.drop_similar();
        }
    }

    /// Whether the repeat mode leaves room for similar songs. Repeating the whole queue does not,
    /// since it would never loop back to its start with them behind it.
    pub fn suggestions_allowed(&self) -> bool {
        self.repeat != Repeat::All
    }

    /// Whether similar songs follow the queue right now.
    pub fn suggesting(&self) -> bool {
        self.autoplay && self.suggestions_allowed()
    }

    /// The station the queue follows, while there is more of it.
    pub fn station(&self) -> Option<&Station<O>> {
        self.station.as_ref()
    }

    /// Follows `station` from here on, which is the one the queue was just started from. A queue
    /// that holds another collection by now stays as it is.
    pub fn follow(&mut self, station: Station<O>) {
        if self.context_origin() != Some(&station.origin) {
            return;
        }
        self.asked = None;
        self.station = Some(station);
        self.changed();
    }

    /// Lets go of the station, so nothing more of it comes, and answers it.
    pub(super) fn leave_station(&mut self) -> Option<Station<O>> {
        let station = self.station.take()?;
        self.asked = self.asked.filter(|asked| asked.want != Asking::Station);
        self.changed();
        Some(station)
    }

    /// Drops the similar songs and whatever was asked for them.
    pub(super) fn drop_similar(&mut self) {
        self.seeded = None;
        self.asked = self.asked.filter(|asked| asked.want != Asking::Similar);
        if self.drop_suggested() {
            self.suggested += 1;
            self.changed();
        }
    }

    /// Forgets the station and every request, as for a queue that is replaced.
    pub(super) fn forget_supply(&mut self) {
        self.station = None;
        self.seeded = None;
        self.asked = None;
        self.supply = None;
        self.dry = None;
    }

    /// Calls off smart shuffle's recommendations, so it starts over when it comes back.
    pub(super) fn forget_recommendations(&mut self) {
        self.supply = None;
        self.dry = None;
        self.call_off_draw();
    }

    /// Stops waiting for recommendations that are on their way, as nothing is left to mix them into.
    pub(super) fn call_off_draw(&mut self) {
        self.asked = self
            .asked
            .filter(|asked| asked.want != Asking::Recommendations);
    }

    /// The collection smart shuffle can mix recommendations into, which only a playlist or the saved
    /// songs are. [`smart::offered`] says whether its provider has any.
    pub fn smart_source(&self) -> Option<Origin> {
        self.context_origin()?
            .source()
            .filter(|source| matches!(source.whence, Whence::Playlist | Whence::Saved))
    }

    /// How far the recommendations for the collection in its current order have been drawn.
    fn supply(&self) -> Supply {
        self.supply
            .as_ref()
            .filter(|(round, _)| *round == self.round())
            .map(|(_, supply)| supply.clone())
            .unwrap_or_default()
    }

    /// What to ask a provider for now, or `None` while the queue has enough or an answer is on its
    /// way. A station comes first, and similar songs only follow a queue that has none.
    pub fn wants(&self) -> Option<Want> {
        let asked = self.asked.map(|asked| asked.want);
        if let Some(station) = &self.station {
            let wanted = asked != Some(Asking::Station) && runs_low(self.ahead());
            return wanted.then(|| Want::Station(station.source().clone()));
        }
        let id = self.current()?.id.as_ref();
        let answered = match asked {
            Some(Asking::Similar) => self.seeded.as_ref() != id,
            Some(Asking::Station | Asking::Recommendations) => false,
            None => true,
        };
        if !answered {
            return None;
        }
        if self.dry != Some(self.revision)
            && self.wants_recommendations()
            && self.supply().next().is_some()
            && let Some(source) = self.smart_source()
        {
            return Some(Want::Recommendations(source));
        }
        let held = self.similar().next().is_some();
        if !self.suggesting() || held && !runs_low(self.upcoming.len()) {
            return None;
        }
        id.filter(|id| self.seeded.as_ref() != Some(id) && !ListenMode::of_id(Some(id)).live())
            .cloned()
            .map(Want::Similar)
    }

    /// Makes the request [`Order::wants`] names, to a provider with `features`. A provider that has
    /// nothing of the kind is not asked: the queue goes without, and may want something else
    /// instead.
    pub fn ask(&mut self, features: &Features) -> Option<Request<O>> {
        let (origin, kind, want) = match self.wants()? {
            Want::Station(source) if !source.goes_on(features) => {
                self.leave_station();
                return None;
            }
            Want::Station(source) => {
                let station = self.station.as_ref()?;
                let from = station.next().cloned();
                (
                    station.origin.clone(),
                    Kind::Station { source, from },
                    Asking::Station,
                )
            }
            Want::Recommendations(_) if !smart::offered(features) => {
                self.supply = Some((self.round(), Supply::spent()));
                return None;
            }
            Want::Recommendations(source) => {
                let kind = Kind::Recommendations {
                    mixed: self.mixed(&source),
                    from: self.supply().next()?.clone(),
                };
                (
                    self.context_origin()?.clone(),
                    kind,
                    Asking::Recommendations,
                )
            }
            Want::Similar(seed) => {
                let origin = O::radio_of(self.current()?);
                self.seeded = Some(seed.clone());
                self.asked = None;
                if !features.has::<dyn Radio>() {
                    return None;
                }
                let heard = self.ids();
                (origin, Kind::Similar { seed, heard }, Asking::Similar)
            }
        };
        let ticket = TICKETS.fetch_add(1, Ordering::Relaxed);
        self.asked = Some(Asked { ticket, want });
        Some(Request {
            ticket,
            origin,
            kind,
        })
    }

    /// What recommendations are drawn for. The saved songs have no id, so the queue's own copy of
    /// them stands for the collection.
    fn mixed(&self, source: &Origin) -> Mixed {
        match source.whence {
            Whence::Playlist => Mixed::Playlist(source.id.to_string()),
            _ => Mixed::Songs(
                self.collection()
                    .filter_map(|track| track.provider_id().map(str::to_owned))
                    .collect(),
            ),
        }
    }

    /// Takes the answer to `request`. A station that fails is let go of, and so is one that keeps
    /// bringing songs the queue has heard. Similar songs that fail are asked for again with the
    /// next track, or once more when the queue runs out, and recommendations with the next change.
    pub fn land(&mut self, request: Request<O>, answer: Result<Fetched>) -> Landing<O> {
        if self
            .asked
            .take_if(|asked| asked.ticket == request.ticket)
            .is_none()
        {
            return Landing::Overtaken;
        }
        let Request { origin, kind, .. } = request;
        let Fetched { mut tracks, next } = match answer {
            Ok(fetched) => fetched,
            Err(error) => return self.missed(origin, kind, &error),
        };
        unheard(&mut tracks, &self.ids());
        match (kind, next) {
            (Kind::Similar { .. }, _) => {
                tracks.truncate(SIMILAR_LIMIT);
                self.suggest(tracks, origin);
            }
            (_, After::Recommendations(next)) => {
                let mut supply = self.supply();
                supply.landed(tracks.len(), next);
                self.supply = Some((self.round(), supply));
                self.recommend(tracks, origin);
            }
            (_, After::Station(next)) => {
                self.station = self
                    .station
                    .take()
                    .and_then(|station| station.landed(tracks.len(), next));
                self.extend_context(tracks, origin);
            }
        }
        Landing::Taken
    }

    /// Notes that a request of this `kind` failed.
    fn missed(&mut self, origin: O, kind: Kind, error: &anyhow::Error) -> Landing<O> {
        match kind {
            Kind::Station { from, .. } => {
                log::warn!("queue: cannot continue the station: {error:#}");
                self.leave_station();
                match from {
                    Some(_) => Landing::Taken,
                    None => Landing::NoRadio(origin),
                }
            }
            Kind::Recommendations { .. } => {
                log::warn!("queue: cannot draw recommendations: {error:#}");
                self.dry = Some(self.revision);
                Landing::Taken
            }
            Kind::Similar { .. } => {
                log::warn!("queue: cannot load similar songs: {error:#}");
                Landing::NoSimilar(origin)
            }
        }
    }

    /// Adds similar songs behind the ones already there.
    fn suggest(&mut self, tracks: Vec<Track>, origin: O) {
        if tracks.is_empty() {
            return;
        }
        if self.similar().next().is_none() {
            self.suggested += 1;
        }
        self.upcoming
            .extend(tagged(tracks, Some(origin), QueueKind::Suggested));
        self.changed();
    }

    /// Adds the next stretch of the station the queue was started from, both to the source and
    /// after what is queued.
    pub(super) fn extend_context(&mut self, tracks: Vec<Track>, origin: O) {
        let at = self.context_end();
        let entries: Vec<_> = tagged(tracks, Some(origin), QueueKind::Context).collect();
        self.source.extend(entries.iter().cloned());
        self.insert_entries(at, entries);
        self.changed();
    }

    /// Puts the songs a collection was missing when it started behind the ones it had, or in among
    /// them when they play shuffled. A queue that holds something else by now stays as it is.
    pub fn complete(&mut self, rest: Vec<Track>, origin: O) {
        if self.context_origin() != Some(&origin) {
            return;
        }
        self.extend_context(rest, origin);
        if self.shuffle() {
            self.reorder();
            self.changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use anyhow::{Result, anyhow, bail};
    use async_trait::async_trait;
    use music::connect::{Repeat, Shuffle};
    use music::features::{Radio, Stations};
    use music::{Features, ItemId, Track, TrackId};

    use super::super::{Fetched, Landing, Onward, Order, QueuePosition, Request, Want};
    use crate::origin::Origin;
    use crate::smart::Source;
    use crate::station::{DRY_LIMIT, Next, Station};

    /// Says that a provider has radios and stations. Every answer is made by the test.
    struct Offered;

    #[async_trait]
    impl Radio for Offered {
        async fn track_radio(
            &self,
            _: &str,
            _: Option<&str>,
        ) -> Result<(Vec<Track>, Option<String>)> {
            bail!("the test answers")
        }
    }

    #[async_trait]
    impl Stations for Offered {
        async fn station(&self, _: &str) -> Result<music::Station> {
            bail!("the test answers")
        }

        fn share_url(&self, _: &str) -> Option<String> {
            None
        }

        async fn stretch(&self, _: &str, _: Option<&str>) -> Result<(Vec<Track>, Option<String>)> {
            bail!("the test answers")
        }
    }

    fn features() -> Features {
        Features::default()
            .with::<dyn Radio>(Arc::new(Offered))
            .with::<dyn Stations>(Arc::new(Offered))
    }

    fn songs(ids: &[&str]) -> Vec<Track> {
        let song = |id: &&str| Track {
            id: Some(TrackId::from(*id)),
            name: (*id).to_owned(),
            playable: true,
            ..Default::default()
        };
        ids.iter().map(song).collect()
    }

    fn stretch(ids: &[&str], next: Option<&str>) -> Result<Fetched> {
        let next = next.map(|next| Next::Provider(next.to_owned()));
        Ok((songs(ids), next).into())
    }

    fn picks(ids: &[&str], next: Option<Source>) -> Result<Fetched> {
        Ok(Fetched {
            tracks: songs(ids),
            next: super::After::Recommendations(next),
        })
    }

    /// A playlist of seven that shuffles smartly, with its first request for recommendations out.
    fn smart() -> (Order<Origin>, Request<Origin>) {
        let playlist = Origin::playlist(ItemId::provider("list"));
        let mut order = Order::new(Shuffle::Smart);
        order.start(
            songs(&["a", "b", "c", "d", "e", "f", "g"]),
            0,
            Some(playlist),
        );
        assert!(matches!(order.wants(), Some(Want::Recommendations(_))));
        let request = order.ask(&features()).unwrap();
        (order, request)
    }

    fn plays(_: &str, track: &Track) -> bool {
        track.playable
    }

    fn radio() -> Origin {
        Origin::radio(&TrackId::from("seed")).named("seed")
    }

    fn album() -> Origin {
        Origin::album(ItemId::provider("album"))
    }

    /// A song's radio that was just started, with its first request out.
    fn tuned() -> (Order<Origin>, Request<Origin>) {
        let mut order = Order::new(false);
        order.start(songs(&["seed"]), 0, Some(radio()));
        order.follow(Station::opening(radio(), radio()));
        let request = order.ask(&features()).expect("a new radio asks at once");
        (order, request)
    }

    fn upcoming(order: &Order<Origin>) -> String {
        let names: Vec<_> = order.upcoming().map(|track| track.name.as_str()).collect();
        names.join(" ")
    }

    #[test]
    fn a_cleared_radio_stays_empty_even_when_a_late_answer_comes() {
        let (mut order, first) = tuned();
        order.land(first, stretch(&["a", "b"], Some("more")));
        let late = order.ask(&features()).expect("few songs are left");

        let taken = order.clear_upcoming();

        assert_eq!(taken.len(), 2);
        assert_eq!(order.wants(), None);
        assert_eq!(
            order.land(late, stretch(&["c"], Some("even more"))),
            Landing::Overtaken
        );
        assert_eq!(upcoming(&order), "");
        assert_eq!(order.ended(plays), None);
        assert_eq!(order.go_on(plays), Some(Onward::End));
    }

    #[test]
    fn a_radio_cleared_before_its_first_songs_does_not_start() {
        let (mut order, first) = tuned();
        assert!(order.can_clear());
        assert!(!order.clear_upcoming().is_empty());
        assert!(!order.can_clear());
        assert_eq!(order.land(first, stretch(&["a"], None)), Landing::Overtaken);
        assert_eq!(upcoming(&order), "");
    }

    #[test]
    fn undoing_a_clear_brings_the_radio_back_with_its_songs() {
        let (mut order, first) = tuned();
        order.land(first, stretch(&["a", "b"], Some("more")));
        let before = order.station().cloned();

        let taken = order.clear_upcoming();
        order.put_back(taken);

        assert_eq!(upcoming(&order), "a b");
        assert_eq!(order.station().cloned(), before);
        let more = order.ask(&features()).expect("the radio goes on");
        order.land(more, stretch(&["c"], None));
        assert_eq!(upcoming(&order), "a b c");
    }

    #[test]
    fn undoing_a_clear_does_not_bring_a_radio_into_another_collection() {
        let (mut order, first) = tuned();
        order.land(first, stretch(&["a"], Some("more")));
        let taken = order.clear_upcoming();
        order.start(songs(&["x"]), 0, Some(album()));
        order.put_back(taken);
        assert_eq!(order.station(), None);
    }

    #[test]
    fn autoplay_follows_a_cleared_radio_and_only_then() {
        let (mut order, first) = tuned();
        order.set_autoplay(true);
        order.land(first, stretch(&["a"], Some("more")));
        assert!(matches!(order.wants(), Some(Want::Station(_))));

        order.clear_upcoming();

        assert_eq!(order.wants(), Some(Want::Similar(TrackId::from("seed"))));
        let similar = order.ask(&features()).unwrap();
        order.land(similar, stretch(&["seed", "s1", "s2"], None));
        assert_eq!(upcoming(&order), "s1 s2");
        // what autoplay brought is its own switch's business
        assert!(!order.can_clear());
        order.clear_upcoming();
        assert_eq!(upcoming(&order), "s1 s2");
    }

    #[test]
    fn a_clear_asks_again_for_similar_songs_the_queue_held() {
        let mut order = Order::new(false);
        order.set_autoplay(true);
        order.start(songs(&["a", "b"]), 0, Some(album()));
        let similar = order.ask(&features()).unwrap();
        order.land(similar, stretch(&["b"], None));
        assert_eq!(order.wants(), None);
        order.clear_upcoming();
        assert_eq!(order.wants(), Some(Want::Similar(TrackId::from("a"))));
    }

    #[test]
    fn a_clear_while_the_queue_waits_ends_it() {
        let (mut order, _first) = tuned();
        assert_eq!(order.ended(plays), None);
        assert_eq!(order.go_on(plays), None);
        order.clear_upcoming();
        assert_eq!(order.go_on(plays), Some(Onward::End));
    }

    #[test]
    fn a_queue_that_ran_out_goes_on_with_what_arrives() {
        let (mut order, first) = tuned();
        assert_eq!(order.ended(plays), None);
        order.land(first, stretch(&["a"], None));
        let Some(Onward::Play(next)) = order.go_on(plays) else {
            panic!("the radio brought a song");
        };
        assert_eq!(next.name, "a");
        assert!(!order.waiting());
    }

    #[test]
    fn a_radio_that_never_starts_says_so_and_one_that_stops_does_not() {
        let (mut order, first) = tuned();
        assert_eq!(
            order.land(first, Err(anyhow!("offline"))),
            Landing::NoRadio(radio())
        );
        assert_eq!(order.station(), None);

        let (mut order, first) = tuned();
        order.land(first, stretch(&["a"], Some("more")));
        let more = order.ask(&features()).unwrap();
        assert_eq!(order.land(more, Err(anyhow!("offline"))), Landing::Taken);
        assert_eq!(order.station(), None);
    }

    #[test]
    fn a_radio_that_repeats_itself_is_let_go() {
        let (mut order, mut request) = tuned();
        for _ in 1..DRY_LIMIT {
            order.land(request, stretch(&["seed"], Some("more")));
            request = order.ask(&features()).expect("the radio is not dry yet");
        }
        order.land(request, stretch(&["seed"], Some("more")));
        assert_eq!(order.station(), None);
    }

    #[test]
    fn a_provider_without_a_radio_is_never_asked() {
        let mut order = Order::new(false);
        order.set_autoplay(true);
        order.start(songs(&["seed"]), 0, Some(radio()));
        order.follow(Station::opening(radio(), radio()));
        while order.wants().is_some() {
            assert!(order.ask(&Features::default()).is_none());
        }
        assert_eq!(order.ended(plays), None);
        while order.wants().is_some() {
            assert!(order.ask(&Features::default()).is_none());
        }
        assert_eq!(order.go_on(plays), Some(Onward::End));
    }

    #[test]
    fn similar_songs_that_failed_are_asked_for_once_more_at_the_end() {
        let mut order = Order::new(false);
        order.set_autoplay(true);
        order.start(songs(&["a"]), 0, Some(album()));
        let first = order.ask(&features()).unwrap();
        order.land(first, Err(anyhow!("offline")));
        assert_eq!(order.wants(), None);

        order.ended(plays);
        let second = order.ask(&features()).expect("one more try");
        order.land(second, Err(anyhow!("offline")));
        assert_eq!(order.wants(), None);
        assert_eq!(order.go_on(plays), Some(Onward::End));
    }

    #[test]
    fn reaching_the_similar_songs_leaves_the_station() {
        let mut order = Order::new(false);
        order.set_autoplay(true);
        order.start(songs(&["a"]), 0, Some(radio()));
        let similar = order.ask(&features()).unwrap();
        order.land(similar, stretch(&["s"], None));
        order.follow(Station::from(
            radio(),
            radio(),
            Next::Provider("more".to_owned()),
        ));
        order.skip(plays);
        assert_eq!(order.station(), None);
    }

    #[test]
    fn repeating_the_queue_drops_the_similar_songs() {
        let mut order = Order::new(false);
        order.set_autoplay(true);
        order.start(songs(&["a", "b"]), 0, Some(album()));
        let similar = order.ask(&features()).unwrap();
        order.land(similar, stretch(&["s"], None));
        assert_eq!(upcoming(&order), "b s");
        order.set_repeat(Repeat::All);
        assert_eq!((upcoming(&order).as_str(), order.wants()), ("b", None));
        order.set_repeat(Repeat::Off);
        assert!(matches!(order.wants(), Some(Want::Similar(_))));
    }

    #[test]
    fn a_restart_follows_a_providers_station_but_no_other_radio() {
        let origin = Origin::station(ItemId::provider("st"));
        let mut order = Order::new(false);
        order.start(songs(&["a"]), 0, Some(origin.clone()));
        let mut next = Order::new(false);
        next.revive(order.record("one").unwrap());
        assert_eq!(next.station(), Station::lasting(&origin).as_ref());

        // a cleared one is not followed again
        next.clear_upcoming();
        assert_eq!(next.record("one").unwrap().station, None);

        let (order, _) = tuned();
        assert_eq!(order.record("one").unwrap().station, None);
    }

    #[test]
    fn the_rest_of_a_collection_only_joins_that_collection() {
        let mut order = Order::new(false);
        order.start(songs(&["a", "b"]), 0, Some(album()));
        order.complete(songs(&["c"]), album());
        order.complete(songs(&["d"]), radio());
        assert_eq!(upcoming(&order), "b c");
        assert_eq!(
            order.kind(QueuePosition::Upcoming(1)),
            Some(Default::default())
        );
    }

    #[test]
    fn smart_shuffle_draws_until_its_picks_reach_far_enough() {
        let (mut order, first) = smart();
        assert_eq!(order.wants(), None);
        order.land(first, picks(&["p1", "a"], Some(Source::Radio(None))));
        // one pick landed, and three more songs of the playlist want another behind them
        assert_eq!(order.upcoming().position(|song| song.name == "p1"), Some(3));
        let second = order.ask(&features()).expect("another pick fits");
        order.land(second, picks(&["p2"], Some(Source::Radio(None))));
        assert_eq!(order.upcoming().position(|song| song.name == "p2"), Some(7));
        assert_eq!(order.wants(), None);
    }

    #[test]
    fn a_failed_draw_waits_for_the_next_change_of_the_queue() {
        let (mut order, first) = smart();
        order.land(first, Err(anyhow!("offline")));
        assert_eq!(order.wants(), None);
        order.skip(plays);
        assert!(matches!(order.wants(), Some(Want::Recommendations(_))));
    }

    #[test]
    fn plain_shuffle_calls_a_draw_off() {
        let (mut order, first) = smart();
        order.set_shuffle_mode(Shuffle::On);
        assert_eq!(order.land(first, picks(&["p1"], None)), Landing::Overtaken);
        assert_eq!(order.upcoming().len(), 6);
    }

    #[test]
    fn a_reset_draws_afresh_and_asks_for_similar_songs_again() {
        let (mut order, first) = smart();
        order.set_autoplay(true);
        order.reset();
        assert_eq!(order.land(first, picks(&["p1"], None)), Landing::Overtaken);
        order.set_shuffle(false);
        let similar = order.ask(&features()).unwrap();
        order.land(similar, stretch(&["s"], None));
        order.reset();
        assert!(matches!(order.wants(), Some(Want::Similar(_))));
    }

    #[test]
    fn a_clear_does_not_wait_for_a_draw() {
        let (mut order, _first) = smart();
        order.set_autoplay(true);
        order.clear_upcoming();
        assert!(matches!(order.wants(), Some(Want::Similar(_))));
    }

    #[test]
    fn similar_songs_wait_for_a_draw_to_land() {
        let (mut order, first) = smart();
        order.set_autoplay(true);
        assert_eq!(order.wants(), None);
        order.land(first, picks(&[], None));
        assert!(matches!(order.wants(), Some(Want::Similar(_))));
    }
}
