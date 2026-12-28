//! Puts the home page together: the shelves of what was played lately, of new releases, of stations
//! and of editors' picks, then what the service lists, and a mix of the library where the service picks
//! nothing. The rules and figures are `logic::home`'s.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Result;
use logic::home::{
    PLAYED_TITLE, RECENT_LIMIT, RETRIES, SmartPlaylistScan, blank, composed, editors_shelf,
    library_mix, played_shelf, pruned, quick_picks, smart_playlists, stations_shelf,
};
use music::features::{EditorsPicks, Radio, SmartPlaylists, Stations};
use music::{Album, GenreItem, GenreSection, Playlist, SectionLink, Track};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use crate::borrowed;
use crate::catalogue::heard;
use crate::covers::Covers;
use crate::guard::caught;
use crate::library::{Covered, Libraries, now};
use crate::models::HomeFeed;
use crate::player::ai;
use crate::releases::Feeds;
use crate::session::{Accounts, Signed};

/// How long the stored editors' picks stand in for the provider's own.
const KEEP_EDITORS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long the provider has to list the playlists that may be smart.
const LIST_WAIT: Duration = Duration::from_secs(12);

/// Where a home feed lands as it fills. Every call carries the whole feed so far, so each one
/// replaces the last. Called from a background thread, also after `home` has returned.
#[uniffi::export(with_foreign)]
pub trait HomeSink: Send + Sync {
    /// A feed to show at once. What was drawn before stays where it was, with the cards it had.
    fn feed(&self, feed: HomeFeed);
    /// The feed as the provider has it now, to put in place once the page is out of sight, since
    /// it moves what is drawn.
    fn settled(&self, feed: HomeFeed);
}

impl Covered for GenreSection {
    fn covers(&mut self, change: &mut dyn FnMut(&str) -> Option<String>) {
        for item in &mut self.items {
            match item {
                GenreItem::Track(track) => track.covers(change),
                GenreItem::Album(album) => album.covers(change),
                GenreItem::Playlist(playlist) => playlist.covers(change),
                GenreItem::Artist(artist) => artist.covers(change),
                GenreItem::Genre(genre) => {
                    genre.cover = genre.cover.take().and_then(|cover| change(&cover))
                }
                GenreItem::Station(station) => {
                    station.cover = station.cover.take().and_then(|cover| change(&cover))
                }
            }
        }
    }
}

/// The shelf of editors' picks as the cache keeps it.
#[derive(Serialize, Deserialize)]
struct Stored {
    saved: i64,
    shelf: GenreSection,
}

/// What a home page is made of.
#[derive(Default)]
struct Parts {
    /// What the provider listed as played lately.
    recent: Vec<GenreItem>,
    /// The provider's picks, or a mix from the library when it has none.
    picks: Vec<GenreItem>,
    /// Whether the last mix of the library is in, after which nothing more comes for Quick picks.
    mixed: bool,
    /// The provider's shelves as its feed listed them.
    sections: Vec<GenreSection>,
    released: Vec<Album>,
    editors: Option<GenreSection>,
    /// What was played lately: at first what the phone logged, then with what the provider remembers
    /// from other devices.
    played: Option<GenreSection>,
    /// Whether the provider plays the stations its feed lists.
    plays_stations: bool,
    /// The playlists the provider fills by rules, which stand beside its stations.
    smart: Vec<Playlist>,
    feeding: bool,
    /// The provider's shelves as they came, when some list a playlist without its name.
    unnamed: Option<Vec<GenreSection>>,
}

/// What a home page draws.
#[derive(Clone, Default, PartialEq)]
struct Drawn {
    quick_picks: Vec<GenreItem>,
    /// Whether Quick picks are empty only because they are still on their way.
    picking: bool,
    page: Vec<GenreSection>,
}

impl Drawn {
    fn is_empty(&self) -> bool {
        self.quick_picks.is_empty() && self.page.is_empty()
    }
}

impl Parts {
    /// Takes in one lot of the feed, which is all of it so far.
    fn take(&mut self, feed: music::HomeFeed) {
        self.recent = feed.listen_again;
        self.recent.truncate(RECENT_LIMIT);
        if let Some(picks) = feed.quick_picks {
            self.picks = items(picks);
        }
        let unnamed = feed
            .sections
            .iter()
            .any(|section| section.items.iter().any(blank));
        self.unnamed = unnamed.then(|| feed.sections.clone());
        self.sections = pruned(&feed.sections);
    }

    /// Whether the provider's feed brought anything.
    fn arrived(&self) -> bool {
        !self.sections.is_empty() || !self.recent.is_empty()
    }

    /// The page as it belongs, whatever is on screen.
    fn drawn(&self) -> Drawn {
        let quick_picks = self.quick_picks();
        Drawn {
            picking: self.picking(&quick_picks),
            quick_picks,
            page: self.compose(&self.sections, None),
        }
    }

    /// The page for a listener who looks at `before`. A shelf already drawn stays where it is
    /// with the cards it has, one that only arrives now goes to the end, and Quick picks grow at
    /// their end only.
    fn drawn_over(&self, before: &Drawn) -> Drawn {
        let sections: Vec<GenreSection> = self
            .sections
            .iter()
            .map(|section| {
                before
                    .page
                    .iter()
                    .find(|shown| shown.title == section.title)
                    .unwrap_or(section)
                    .clone()
            })
            .collect();
        let mut quick_picks = self.quick_picks();
        if !quick_picks.starts_with(&before.quick_picks) {
            quick_picks.clone_from(&before.quick_picks);
        }
        Drawn {
            picking: self.picking(&quick_picks),
            quick_picks,
            page: self.compose(
                &sections,
                Some(&before.page).filter(|page| !page.is_empty()),
            ),
        }
    }

    /// The recent items, then the picks that are not among them already.
    fn quick_picks(&self) -> Vec<GenreItem> {
        quick_picks(&self.recent, &self.picks)
    }

    fn picking(&self, quick_picks: &[GenreItem]) -> bool {
        quick_picks.is_empty() && !self.mixed
    }

    /// What was played lately, the new releases, the stations and the editors' picks, then the
    /// provider's other shelves. `held` is the page on screen, whose shelves stay where they are.
    /// All of them wait for the feed, and only the stations show without one.
    fn compose(
        &self,
        sections: &[GenreSection],
        held: Option<&Vec<GenreSection>>,
    ) -> Vec<GenreSection> {
        let held = held.map(Vec::as_slice);
        let stations = stations_shelf(
            self.plays_stations,
            &self.recent,
            &self.sections,
            &self.smart,
        );
        if sections.is_empty() && (self.feeding || self.recent.is_empty()) {
            return match self.feeding && held.is_none() {
                true => Vec::new(),
                false => composed(&[], None, &[], None, stations, held),
            };
        }
        composed(
            sections,
            self.played.as_ref(),
            &self.released,
            self.editors.as_ref(),
            stations,
            held,
        )
    }
}

/// The shelf of what the phone logged as played lately.
async fn logged(accounts: &Accounts, slug: &str) -> Option<GenreSection> {
    let plays = accounts.history.get()?.logged(&accounts.scope(slug)?).await;
    played_shelf(
        &plays
            .inspect_err(|error| log::warn!("home: no plays to show: {error:#}"))
            .ok()?,
    )
}

/// The home pages of every account: what is stored of them and the reads under way.
pub(crate) struct Homes {
    cache: storage::Cache,
    covers: Arc<Covers>,
    library: Arc<Libraries>,
    releases: Arc<Feeds>,
    reads: Mutex<HashMap<String, AbortHandle>>,
}

/// One read of a home page, from its first lot to the last shelf added to it.
struct Read {
    homes: Arc<Homes>,
    accounts: Arc<Accounts>,
    slug: String,
    signed: Arc<Signed>,
    sink: Arc<dyn HomeSink>,
    state: Mutex<(Parts, Drawn)>,
}

impl Read {
    fn state(&self) -> MutexGuard<'_, (Parts, Drawn)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes what the page is made of and shows the outcome when it differs.
    fn change(&self, edit: impl FnOnce(&mut Parts)) {
        let (shown, settled) = {
            let mut state = self.state();
            let (parts, drawn) = &mut *state;
            edit(parts);
            let settled = parts.drawn();
            let shown = parts.drawn_over(drawn);
            if shown == *drawn {
                return self.settle(&settled, &shown);
            }
            *drawn = shown.clone();
            (shown, settled)
        };
        if !shown.is_empty() {
            self.sink.feed(self.copy(&shown));
        }
        self.settle(&settled, &shown);
    }

    fn settle(&self, settled: &Drawn, shown: &Drawn) {
        if settled != shown && !settled.is_empty() {
            self.sink.settled(self.copy(settled));
        }
    }

    fn copy(&self, drawn: &Drawn) -> HomeFeed {
        let copier = self.accounts.copier(&self.slug);
        HomeFeed {
            quick_picks: copier.items(&drawn.quick_picks),
            picking: drawn.picking,
            shelves: copier.shelves(&drawn.page),
        }
    }

    /// Reads the provider's feed once.
    async fn feed(&self) -> Result<()> {
        self.state().0.feeding = true;
        let outcome = async {
            let mut feed = self.signed.api.home_paged().await?;
            let mut failure = None;
            while let Some(lot) = feed.recv().await {
                match lot {
                    Ok(lot) => {
                        failure = None;
                        self.change(|parts| parts.take(lot));
                    }
                    Err(error) => failure = Some(error),
                }
            }
            failure.map_or(Ok(()), Err)
        }
        .await;
        self.change(|parts| parts.feeding = false);
        outcome.inspect_err(|error| {
            log::warn!("home: the feed of {} did not load: {error:#}", self.slug)
        })
    }

    /// Mixes picks from the library and the radio of its songs where the provider gave none.
    async fn mix(&self) {
        if !self.state().0.picks.is_empty() {
            return;
        }
        let lists = self
            .homes
            .library
            .open(&self.slug, &self.signed, false)
            .await;
        let radio = self.signed.features.get::<dyn Radio>();
        let marks = ai::marks(&self.accounts, &self.signed);
        let mixed = library_mix(&lists.songs, &lists.albums, radio.as_deref(), marks).await;
        self.change(|parts| parts.picks = mixed);
    }

    /// Reads the editors' picks, which take the place of the stored ones and are stored in turn.
    async fn pick(&self) {
        let Some(picks) = self.signed.features.get::<dyn EditorsPicks>() else {
            return;
        };
        let shelf = match picks.editors_picks().await {
            Ok(detail) => editors_shelf(detail),
            Err(error) => return log::warn!("home: no editors' picks: {error:#}"),
        };
        if let Some(shelf) = shelf.clone() {
            let (homes, slug) = (self.homes.clone(), self.slug.clone());
            tokio::task::spawn_blocking(move || homes.remember(&slug, shelf))
                .await
                .ok();
        }
        self.change(|parts| parts.editors = shelf);
    }

    /// Reads which playlists the provider fills by rules, for the shelf of stations. What does not
    /// answer is read again after every pause, and what did stays on the page meanwhile.
    async fn smart(&self) {
        let Some(smart) = self.signed.features.get::<dyn SmartPlaylists>() else {
            return;
        };
        let mut pauses = RETRIES.into_iter();
        let mut scan: Option<SmartPlaylistScan> = None;
        loop {
            let read = match scan.take() {
                Some(scan) => Some(scan.retry(smart.as_ref()).await),
                None => match tokio::time::timeout(LIST_WAIT, self.signed.api.playlists()).await {
                    Ok(Ok(playlists)) => Some(smart_playlists(playlists, smart.as_ref()).await),
                    Ok(Err(error)) => {
                        log::warn!("home: no smart playlists: {error:#}");
                        None
                    }
                    Err(_) => None,
                },
            };
            if let Some(scan) = &read {
                self.change(|parts| parts.smart = scan.playlists().cloned().collect());
                if !scan.incomplete() {
                    return;
                }
            }
            scan = read;
            let Some(pause) = pauses.next() else {
                return;
            };
            tokio::time::sleep(pause).await;
        }
    }

    /// Names the playlists the feed listed without a name, and gives the ones without a picture
    /// one of their songs' covers.
    async fn dress(&self) {
        let (unnamed, mut dressed, mut recent) = {
            let parts = &mut self.state().0;
            (
                parts.unnamed.take(),
                parts.sections.clone(),
                parts.recent.clone(),
            )
        };
        let named = unnamed.is_some();
        if let Some(sections) = unnamed {
            dressed = pruned(&self.signed.api.name_home_playlists(sections).await);
        }
        let items = || {
            recent
                .iter()
                .chain(dressed.iter().flat_map(|section| &section.items))
        };
        if items()
            .any(|item| matches!(item, GenreItem::Playlist(playlist) if playlist.cover.is_none()))
        {
            let items = recent
                .iter_mut()
                .chain(dressed.iter_mut().flat_map(|section| &mut section.items));
            borrowed::covers(&*self.signed.api, borrowed::among(items)).await;
        } else if !named {
            return;
        }
        // These cards are drawn already, so what they lack does not wait for the page to be left.
        let drawn = {
            let mut state = self.state();
            for (shown, item) in state.1.quick_picks.iter_mut().zip(&recent) {
                if identity(shown) == identity(item) {
                    shown.clone_from(item);
                }
            }
            for shown in &mut state.1.page {
                if let Some(section) = dressed.iter().find(|section| section.title == shown.title) {
                    shown.items.clone_from(&section.items);
                }
            }
            self.copy(&state.1)
        };
        self.sink.feed(drawn);
        self.change(|parts| {
            parts.sections = dressed;
            parts.recent = recent;
        });
    }

    /// Adds what the provider remembers from other devices to what was played lately, unless it has
    /// a shelf of that itself.
    async fn recall(&self) {
        if self
            .state()
            .0
            .sections
            .iter()
            .any(|section| section.title == PLAYED_TITLE)
        {
            return;
        }
        let (Some(history), Some(scope)) =
            (self.accounts.history.get(), self.accounts.scope(&self.slug))
        else {
            return;
        };
        match history.opened(&scope, heard(&self.signed).await).await {
            Ok(log) => self.change(|parts| parts.played = played_shelf(&log.plays)),
            Err(error) => log::warn!("home: no plays to show: {error:#}"),
        }
    }

    /// Everything after the first answer that the page need not wait for.
    async fn finish(&self) {
        for pause in RETRIES {
            if self.state().0.arrived() {
                break;
            }
            tokio::time::sleep(pause).await;
            self.feed().await.ok();
        }
        let mix = async {
            self.mix().await;
            self.change(|parts| parts.mixed = true);
        };
        futures::join!(self.dress(), mix, self.recall());
        let lacking = {
            let state = self.state();
            let listed = state
                .0
                .sections
                .iter()
                .any(|section| section.more == Some(SectionLink::Releases));
            state.0.arrived() && !listed
        };
        if lacking && let Some(latest) = self.homes.releases.freshen(&self.slug, &self.signed).await
        {
            self.change(|parts| parts.released = latest);
        }
    }
}

impl Homes {
    pub fn new(
        cache: storage::Cache,
        covers: Arc<Covers>,
        library: Arc<Libraries>,
        releases: Arc<Feeds>,
    ) -> Self {
        Self {
            cache,
            covers,
            library,
            releases,
            reads: Mutex::default(),
        }
    }

    fn reads(&self) -> MutexGuard<'_, HashMap<String, AbortHandle>> {
        self.reads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stops the read of an account's page and drops what was stored of it.
    pub fn forget(&self, slug: &str) {
        if let Some(read) = self.reads().remove(slug) {
            read.abort();
        }
        if let Err(error) = self.cache.forget(&editors_key(slug)) {
            log::warn!("home: cannot forget the editors' picks of {slug}: {error:#}");
        }
    }

    /// Reads a home page into `sink` and returns once the provider's feed is in, or nothing of it
    /// came. What takes longer lands in the sink afterwards, until the page is read again.
    pub async fn read(
        self: &Arc<Self>,
        accounts: Arc<Accounts>,
        slug: String,
        signed: Arc<Signed>,
        sink: Arc<dyn HomeSink>,
    ) -> Result<()> {
        let (answer, answered) = oneshot::channel();
        let homes = self.clone();
        let owner = slug.clone();
        let task = tokio::spawn(async move {
            let (stored, released) = {
                let (kept, owner) = (homes.clone(), slug.clone());
                let stored = tokio::task::spawn_blocking(move || kept.remembered(&owner))
                    .await
                    .ok()
                    .flatten();
                (stored, homes.releases.latest(&slug, &signed).await)
            };
            let played = logged(&accounts, &slug).await;
            let parts = Parts {
                released,
                editors: stored,
                played,
                plays_stations: signed.features.has::<dyn Stations>(),
                feeding: true,
                ..Parts::default()
            };
            let read = Read {
                homes,
                accounts,
                slug,
                signed,
                sink,
                state: Mutex::new((parts, Drawn::default())),
            };
            let first = async {
                let outcome = caught(read.feed()).await;
                if !read.state().0.arrived() {
                    // With nothing else to show, the page waits for a mix of the library.
                    read.mix().await;
                }
                let empty = read.state().1.is_empty();
                answer
                    .send(outcome.or_else(|error| if empty { Err(error) } else { Ok(()) }))
                    .ok();
                read.finish().await;
            };
            futures::join!(first, read.pick(), read.smart());
        });
        if let Some(before) = self.reads().insert(owner, task.abort_handle()) {
            before.abort();
        }
        answered.await.unwrap_or(Ok(()))
    }

    /// The stored shelf of editors' picks, unless it is too old. This blocks on the disk.
    fn remembered(&self, slug: &str) -> Option<GenreSection> {
        let stored = self
            .cache
            .read(&editors_key(slug), |text| {
                serde_json::from_str::<Stored>(text).ok()
            })
            .inspect_err(|error| log::warn!("home: {error:#}"))
            .ok()???;
        if now().saturating_sub(stored.saved) >= KEEP_EDITORS.as_secs() as i64 {
            return None;
        }
        let mut shelf = stored.shelf;
        shelf.covers(&mut |cover| self.covers.signed(slug, cover));
        Some(shelf)
    }

    fn remember(&self, slug: &str, mut shelf: GenreSection) {
        shelf.covers(&mut |cover| Some(self.covers.bare(slug, cover)));
        let saved = now();
        let written = serde_json::to_string(&Stored { saved, shelf })
            .map_err(anyhow::Error::from)
            .and_then(|value| self.cache.write(&editors_key(slug), &value, saved));
        if let Err(error) = written {
            log::warn!("home: cannot store the editors' picks: {error:#}");
        }
    }
}

fn editors_key(slug: &str) -> String {
    format!("home-editors-v2/{slug}/")
}

fn items(tracks: Vec<Track>) -> Vec<GenreItem> {
    tracks.into_iter().map(GenreItem::Track).collect()
}

/// The id of a playlist's card, which is the only kind that is dressed after it is drawn.
fn identity(item: &GenreItem) -> Option<&str> {
    match item {
        GenreItem::Playlist(playlist) => Some(playlist.id.as_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use logic::home::{EDITORS_TITLE, RELEASES_TITLE, STATIONS_TITLE};

    use music::{ArtistRef, ItemId, TrackId};

    use super::*;

    fn track(index: usize, artist: usize, playable: bool) -> Track {
        Track {
            id: Some(TrackId::from(format!("track-{index}"))),
            name: format!("Track {index}"),
            playable,
            artists: format!("Artist {artist}").into(),
            artist_refs: std::sync::Arc::from([ArtistRef {
                name: format!("Artist {artist}"),
                id: Some(ItemId::provider(format!("artist-{artist}"))),
                channel: false,
            }]),
            duration: Duration::from_secs(180),
            ..Default::default()
        }
    }

    fn shelf(title: &str, ids: &[usize], more: Option<SectionLink>) -> GenreSection {
        let items = ids
            .iter()
            .map(|id| GenreItem::Track(track(*id, *id, true)))
            .collect();
        GenreSection {
            title: title.to_owned(),
            items,
            more,
        }
    }

    fn titles(drawn: &Drawn) -> Vec<&str> {
        drawn
            .page
            .iter()
            .map(|section| section.title.as_str())
            .collect()
    }

    fn parts() -> Parts {
        Parts {
            sections: vec![shelf("one", &[1], None), shelf("two", &[2], None)],
            released: vec![Album::default()],
            editors: Some(shelf(EDITORS_TITLE, &[9], Some(SectionLink::Picks))),
            ..Parts::default()
        }
    }

    #[test]
    fn added_shelves_lead_in_place_of_the_providers_own() {
        let mut own = Parts {
            played: Some(shelf(PLAYED_TITLE, &[5], None)),
            ..parts()
        };
        own.sections.push(shelf("New releases", &[3], None));
        own.sections.push(shelf("Recently played", &[4], None));
        assert_eq!(
            titles(&own.drawn()),
            [PLAYED_TITLE, RELEASES_TITLE, EDITORS_TITLE, "one", "two"]
        );
        own.released.clear();
        assert_eq!(
            titles(&own.drawn()),
            [PLAYED_TITLE, "New releases", EDITORS_TITLE, "one", "two"]
        );
    }

    #[test]
    fn nothing_is_added_to_a_feed_that_brought_nothing() {
        let mut empty = Parts {
            sections: Vec::new(),
            ..parts()
        };
        assert!(empty.drawn().is_empty());
        empty.recent = vec![GenreItem::Track(track(1, 1, true))];
        assert_eq!(titles(&empty.drawn()), [RELEASES_TITLE, EDITORS_TITLE]);
        empty.feeding = true;
        assert!(titles(&empty.drawn()).is_empty());
    }

    #[test]
    fn stations_wait_for_the_feed_and_show_without_one() {
        let waiting = || Parts {
            feeding: true,
            smart: vec![Playlist::default()],
            played: Some(shelf(PLAYED_TITLE, &[5], None)),
            ..Parts::default()
        };
        let mut fed = waiting();
        assert!(titles(&fed.drawn()).is_empty());
        fed.sections = vec![shelf("one", &[1], None)];
        assert_eq!(titles(&fed.drawn()), [PLAYED_TITLE, STATIONS_TITLE, "one"]);

        let mut failed = waiting();
        failed.feeding = false;
        let alone = failed.drawn_over(&Drawn::default());
        assert_eq!(titles(&alone), [STATIONS_TITLE]);
        failed.feeding = true;
        assert_eq!(titles(&failed.drawn_over(&alone)), [STATIONS_TITLE]);
    }

    #[test]
    fn a_page_in_view_only_grows_at_its_end() {
        let mut parts = Parts {
            released: Vec::new(),
            editors: None,
            ..parts()
        };
        parts.picks = items(vec![track(1, 1, true)]);
        let before = parts.drawn_over(&Drawn::default());
        parts.sections[0] = shelf("one", &[7], None);
        parts.released = vec![Album::default()];
        parts.picks = items(vec![track(8, 8, true)]);
        let after = parts.drawn_over(&before);
        assert_eq!(titles(&after), ["one", "two", RELEASES_TITLE]);
        assert_eq!(after.page[0], before.page[0]);
        assert_eq!(after.quick_picks, before.quick_picks);
        assert_eq!(titles(&parts.drawn()), [RELEASES_TITLE, "one", "two"]);
    }
}
