//! The player's rules against an engine that only writes down what it is told. Its events are
//! handed in by the tests, so every order of events can be played through.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use logic::station::Station;
use music::features::Radio;
use music::{Features, MusicApi, PlaybackEvents, Shape, TrackId};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::*;
use crate::covers::Covers;
use crate::reports::Backlog;
use crate::session::{Account, Signed};
use crate::settings::{StreamAsk, StreamLevel, StreamNetwork};

/// The start of the name of a song that the engine panics on.
const BROKEN: &str = "boom";

/// What the engine was told, as `load a`, `queue b`, `fetch b`, `play`.
pub(crate) type Calls = Arc<Mutex<Vec<String>>>;

mod denied;
mod devices;
mod foresight;
mod listening;
mod passing;
mod reports;
mod sleep;

struct FakeEngine(Calls);

impl FakeEngine {
    fn note(&self, call: String) {
        self.0.lock().unwrap().push(call);
    }
}

impl music::Player for FakeEngine {
    fn load(&self, id: &TrackId, at: Duration, seamless: bool) -> Result<()> {
        assert!(!id.to_string().starts_with(BROKEN), "broken on purpose");
        let how = if seamless { "segue" } else { "load" };
        self.note(match at.as_millis() {
            0 => format!("{how} {id}"),
            at => format!("{how} {id} @{at}"),
        });
        Ok(())
    }
    fn load_paused_at(&self, id: &TrackId, _at: Duration) -> Result<()> {
        self.note(format!("hold {id}"));
        Ok(())
    }
    fn preload(&self, id: &TrackId, segue: bool) -> Result<()> {
        self.note(format!("{} {id}", if segue { "queue" } else { "fetch" }));
        Ok(())
    }
    fn unline(&self) {
        self.note("unline".into());
    }
    fn play(&self) {
        self.note("play".into());
    }
    fn pause(&self) {
        self.note("pause".into());
    }
    fn stop(&self) {
        self.note("stop".into());
    }
    fn seek(&self, at: Duration) {
        self.note(format!("seek {}", at.as_millis()));
    }
    fn set_gain(&self, _gain: f32) {}
    fn retune(&self, tuning: Tuning) -> bool {
        self.note(format!("retune {}", tuning.ask.quality.id()));
        true
    }
}

/// The tests hand events to the deck themselves, so the engine's own stream never has one.
struct Silent;

#[async_trait]
impl PlaybackEvents for Silent {
    async fn next(&mut self) -> Option<PlaybackEvent> {
        std::future::pending().await
    }
}

pub(crate) struct FakeFactory(pub Calls);

impl PlaybackFactory for FakeFactory {
    fn start(&self, _config: PlaybackConfig) -> (Box<dyn music::Player>, Box<dyn PlaybackEvents>) {
        self.0.lock().unwrap().push("start".into());
        (Box::new(FakeEngine(self.0.clone())), Box::new(Silent))
    }
}

/// A radio that answers with the ids it was made with, or fails when it has none.
struct FakeRadio(Option<Vec<&'static str>>);

#[async_trait]
impl Radio for FakeRadio {
    async fn track_radio(
        &self,
        _id: &str,
        _from: Option<&str>,
    ) -> Result<(Vec<music::Track>, Option<String>)> {
        match &self.0 {
            Some(ids) => Ok((songs(ids), None)),
            None => anyhow::bail!("no answer"),
        }
    }
}

/// The player asks a catalogue only whether it is there, and tells it what was played. It is not
/// there while `offline` is set, and its session has ended once `ended` is.
#[derive(Default)]
pub(crate) struct NoCatalogue {
    pub slug: String,
    pub offline: Arc<AtomicBool>,
    pub ended: Arc<AtomicBool>,
    pub plays: Calls,
    /// The reports about what plays, as `one Playing a 0`.
    pub reports: Calls,
    /// The answers to a playlist that is opened, in the order it is asked for.
    pub lists: Lists,
    /// The songs that are liked, by their ids.
    pub favorites: Arc<Mutex<Vec<&'static str>>>,
}

/// Answers a test sends when it wants to.
pub(crate) type Lists =
    Arc<Mutex<std::collections::VecDeque<tokio::sync::oneshot::Receiver<music::PlaylistDetail>>>>;

#[async_trait]
impl MusicApi for NoCatalogue {
    async fn report(&self, id: &str, report: music::Report, at: Duration) -> Result<()> {
        self.reports
            .lock()
            .unwrap()
            .push(format!("{report:?} {id} {}", at.as_secs()));
        Ok(())
    }
    async fn played(&self, id: &str, _: SystemTime) -> Result<()> {
        self.reports.lock().unwrap().push(format!("Counted {id}"));
        Ok(())
    }
    async fn report_play(&self, id: &str, from: Option<music::PlayedFrom<'_>>) -> Result<()> {
        let from = match from {
            Some(music::PlayedFrom::Playlist(from) | music::PlayedFrom::Station(from)) => from,
            _ => "nowhere",
        };
        self.reports
            .lock()
            .unwrap()
            .push(format!("Started {id} from {from}"));
        Ok(())
    }
    fn alive(&self) -> bool {
        !self.ended.load(Ordering::Relaxed)
    }
    async fn streamed(&self, stream: music::Stream) -> Result<()> {
        let play = format!("{} {} {:?}", self.slug, stream.track_id, stream.stopped);
        self.plays.lock().unwrap().push(play);
        Ok(())
    }
    fn share_url(&self, _: music::MediaKind, _: &str) -> Option<String> {
        None
    }
    async fn profile(&self) -> Result<music::UserProfile> {
        match self.offline.load(Ordering::Relaxed) {
            true => anyhow::bail!("error sending request"),
            false => anyhow::bail!("no profile"),
        }
    }
    async fn artist(&self, _: &str) -> Result<music::Artist> {
        unreachable!()
    }
    async fn artist_profile(&self, _: &str) -> Result<music::ArtistProfile> {
        unreachable!()
    }
    async fn artist_images(&self, _: Vec<String>) -> Result<HashMap<String, String>> {
        unreachable!()
    }
    async fn saved_tracks(&self) -> Result<Vec<music::Track>> {
        Ok(songs(&self.favorites.lock().unwrap()))
    }
    async fn set_track_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn track(&self, _: &str) -> Result<music::Track> {
        unreachable!()
    }
    async fn credits(&self, _: &str) -> Result<Vec<music::Credit>> {
        unreachable!()
    }
    async fn playlists(&self) -> Result<Vec<music::Playlist>> {
        unreachable!()
    }
    async fn create_playlist(&self, _: &str) -> Result<String> {
        unreachable!()
    }
    async fn rename_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn delete_playlist(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn remove_playlist_from_library(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn add_playlist_to_library(&self, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn add_track_to_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn remove_track_from_playlist(&self, _: &str, _: &str) -> Result<()> {
        unreachable!()
    }
    async fn saved_albums(&self) -> Result<Vec<music::Album>> {
        unreachable!()
    }
    async fn set_album_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn saved_artists(&self) -> Result<Vec<music::SavedArtist>> {
        unreachable!()
    }
    async fn set_artist_saved(&self, _: &str, _: bool) -> Result<()> {
        unreachable!()
    }
    async fn album(&self, _: &str) -> Result<music::AlbumDetail> {
        unreachable!()
    }
    async fn album_tracks(&self, _: &str) -> Result<Vec<music::Track>> {
        unreachable!()
    }
    async fn playlist(&self, _: &str) -> Result<music::PlaylistDetail> {
        let answer = self
            .lists
            .lock()
            .unwrap()
            .pop_front()
            .expect("a playlist is not opened");
        Ok(answer.await?)
    }
    async fn playlist_tracks(&self, _: &str) -> Result<Vec<music::Track>> {
        unreachable!()
    }
    async fn playlist_covers(&self, _: &str, _: usize) -> Result<Vec<String>> {
        unreachable!()
    }
    async fn search(&self, _: &str) -> Result<Vec<music::Track>> {
        unreachable!()
    }
}

/// Everything the deck told the app.
#[derive(Default)]
struct Told {
    playbacks: Mutex<Vec<Playback>>,
    progress: Mutex<Vec<u64>>,
    problems: Mutex<Vec<Problem>>,
    notices: Mutex<Vec<PlayerNotice>>,
    sessions: Mutex<Vec<Together>>,
    session_notices: Mutex<Vec<SessionNotice>>,
}

impl Listener for Told {
    fn playback(&self, playback: Playback) {
        self.playbacks.lock().unwrap().push(playback);
    }
    fn progress(&self, position_ms: u64, _duration_ms: u64) {
        self.progress.lock().unwrap().push(position_ms);
    }
    fn queue(&self, _queue: Queue) {}
    fn problem(&self, problem: Problem) {
        self.problems.lock().unwrap().push(problem);
    }
    fn notice(&self, notice: PlayerNotice) {
        self.notices.lock().unwrap().push(notice);
    }
    fn session(&self, together: Together) {
        self.sessions.lock().unwrap().push(together);
    }
    fn session_notice(&self, notice: SessionNotice) {
        self.session_notices.lock().unwrap().push(notice);
    }
    fn session_follows(&self, _slug: String) {}
}

/// A song of three minutes. One whose name starts with `x` is not streamed by its provider.
pub(crate) fn song(id: &str) -> music::Track {
    music::Track {
        id: Some(TrackId::from(id)),
        name: id.to_owned(),
        playable: !id.starts_with('x'),
        duration: Duration::from_secs(180),
        ..Default::default()
    }
}

fn songs(ids: &[&str]) -> Vec<music::Track> {
    ids.iter().map(|id| song(id)).collect()
}

/// Songs queued by hand.
fn queued(slug: &str, ids: &[&str], placement: QueuePlacement) -> Command {
    Command::Place {
        slug: slug.into(),
        tracks: songs(ids),
        origin: None,
        placement,
    }
}

fn album() -> Origin {
    Origin {
        kind: OriginKind::Album,
        id: "al".into(),
        name: "Album".into(),
    }
}

/// A folder of its own for the files of one test, gone with it.
pub(crate) struct Folder(pub std::path::PathBuf);

impl Folder {
    pub fn new() -> Self {
        let path = std::env::temp_dir().join(format!("sonora-core-{:x}", fastrand::u64(..)));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// A service whose session can be brought back while the switch for a lost network is off.
#[derive(Default)]
pub(crate) struct FakeProvider {
    calls: Calls,
    plays: Calls,
    reports: Calls,
    offline: Arc<AtomicBool>,
    stored: AtomicBool,
}

#[async_trait]
impl music::MusicProvider for FakeProvider {
    fn name(&self) -> &'static str {
        "One"
    }
    fn slug(&self) -> &'static str {
        "one"
    }
    fn public_art(&self) -> bool {
        true
    }
    fn sign_in_options(&self) -> Vec<music::SignIn> {
        Vec::new()
    }
    fn stored(&self) -> bool {
        self.stored.load(Ordering::Relaxed)
    }
    async fn restore(&self) -> Result<Option<music::ProviderSession>> {
        if self.offline.load(Ordering::Relaxed) {
            anyhow::bail!("error sending request");
        }
        Ok(self.stored().then(|| music::ProviderSession {
            profile: music::UserProfile {
                id: "one".into(),
                display_name: "one".into(),
                ..Default::default()
            },
            api: Arc::new(NoCatalogue {
                slug: "one".into(),
                offline: self.offline.clone(),
                ended: Arc::default(),
                plays: self.plays.clone(),
                reports: self.reports.clone(),
                ..Default::default()
            }),
            playback: Arc::new(FakeFactory(self.calls.clone())),
            shape: Shape::Saved,
            authenticated: true,
            features: Features::default(),
        }))
    }
    async fn sign_in(
        &self,
        _: music::SignIn,
        _: music::PromptSink,
        _: music::InputSource,
    ) -> Result<music::ProviderSession> {
        unreachable!()
    }
    fn sign_out(&self) {
        self.stored.store(false, Ordering::Relaxed);
    }
}

/// A phone with a network unless `cut` is set, which holds the songs in `kept`.
#[derive(Default)]
struct FakeStock {
    cut: AtomicBool,
    kept: Mutex<Vec<&'static str>>,
}

impl Stock for FakeStock {
    fn vault(&self) -> Option<Arc<music::vault::Vault>> {
        None
    }
    fn has(&self, _slug: &str, id: &str) -> bool {
        self.kept.lock().unwrap().contains(&id)
    }
    fn online(&self) -> bool {
        !self.cut.load(Ordering::Relaxed)
    }
}

struct Rig {
    deck: Deck,
    stock: Arc<FakeStock>,
    provider: Arc<FakeProvider>,
    /// What the providers heard was played.
    plays: Calls,
    /// What the providers heard of the playing song.
    reports: Calls,
    scrobblers: Arc<reports::FakeScrobblers>,
    ended: Arc<AtomicBool>,
    calls: Calls,
    told: Arc<Told>,
    incoming: UnboundedReceiver<Command>,
    folder: Arc<Folder>,
    offline: Arc<AtomicBool>,
}

impl Rig {
    /// A deck with the account `one` signed in, whose provider has no radio.
    fn new() -> Self {
        Self::in_folder(Arc::new(Folder::new()))
    }

    fn in_folder(folder: Arc<Folder>) -> Self {
        let (calls, plays, heard) = (Calls::default(), Calls::default(), Calls::default());
        let scrobblers = Arc::<reports::FakeScrobblers>::default();
        let offline = Arc::<AtomicBool>::default();
        let provider = Arc::new(FakeProvider {
            calls: calls.clone(),
            plays: plays.clone(),
            reports: heard.clone(),
            offline: offline.clone(),
            stored: AtomicBool::new(true),
        });
        let accounts = Arc::new(Accounts::of(vec![provider.clone()]));
        let told = Arc::new(Told::default());
        let (commands, incoming) = unbounded_channel();
        let covers = Arc::new(Covers::in_memory());
        let stock = Arc::new(FakeStock::default());
        let deck = Deck::new(
            accounts,
            stock.clone(),
            Arc::new(History::open(folder.0.join("history.json"), covers.clone())),
            Keeper::new(folder.0.join("queue.json"), covers),
            Reports::new(
                scrobblers.clone(),
                Backlog::open(folder.0.join("scrobbles.json")),
                told.clone(),
            ),
            Outward {
                listener: told.clone(),
                shown: Arc::default(),
                commands,
            },
        );
        let mut rig = Self {
            deck,
            stock,
            provider,
            plays,
            reports: heard,
            scrobblers,
            ended: Arc::default(),
            calls,
            told,
            incoming,
            folder,
            offline,
        };
        rig.sign_in("one", Features::default());
        rig
    }

    fn with_radio(answer: Option<Vec<&'static str>>) -> Self {
        let mut rig = Self::new();
        rig.sign_in(
            "one",
            Features::default().with::<dyn Radio>(Arc::new(FakeRadio(answer))),
        );
        rig
    }

    fn sign_in(&mut self, slug: &str, features: Features) {
        self.deck.accounts.put(
            slug,
            Signed {
                api: Arc::new(NoCatalogue {
                    slug: slug.into(),
                    offline: self.offline.clone(),
                    ended: self.ended.clone(),
                    plays: self.plays.clone(),
                    reports: self.reports.clone(),
                    ..Default::default()
                }),
                playback: Arc::new(FakeFactory(self.calls.clone())),
                shape: Shape::Saved,
                features,
                account: Account {
                    slug: slug.into(),
                    kind: slug.into(),
                    service: slug.into(),
                    name: slug.into(),
                    avatar: None,
                    profile: Some("ada".into()),
                    page: None,
                    authenticated: true,
                    away: false,
                    opening: false,
                    catalog: false,
                    downloads: false,
                },
                person: "Ada".into(),
            },
        );
    }

    /// The way in to this deck, whose commands wait until the test carries them out.
    fn handle(&self) -> Handle {
        Handle {
            commands: self.deck.commands.clone(),
            shown: self.deck.shown.clone(),
            starts: Arc::default(),
            taps: Arc::default(),
            accounts: self.deck.accounts.clone(),
            stock: self.stock.clone(),
        }
    }

    fn send(&mut self, command: Command) -> &mut Self {
        self.deck.take(command);
        self
    }

    fn event(&mut self, event: PlaybackEvent) -> &mut Self {
        let generation = self.deck.generation;
        self.send(Command::Engine(generation, event))
    }

    /// Carries out what the deck sends itself until `done` says so.
    async fn until(&mut self, done: impl Fn(&Command) -> bool) {
        self.until_within(5, done).await;
    }

    async fn until_within(&mut self, seconds: u64, done: impl Fn(&Command) -> bool) {
        loop {
            let command =
                tokio::time::timeout(Duration::from_secs(seconds), self.incoming.recv()).await;
            let command = command
                .expect("the deck sent itself nothing")
                .expect("the deck holds a sender");
            let last = done(&command);
            self.deck.take(command);
            if last {
                return;
            }
        }
    }

    async fn similar(&mut self) {
        self.until(|command| matches!(command, Command::Refilled(..)))
            .await;
    }

    async fn due(&mut self) {
        self.until(|command| matches!(command, Command::Due(_)))
            .await;
    }

    /// Queues `ids` as an album and starts the one at `index`, as far as the engine playing it.
    fn album(&mut self, ids: &[&str], index: usize) -> &mut Self {
        self.send(Command::Play {
            slug: "one".into(),
            tracks: songs(ids),
            index,
            origin: Some(album()),
        });
        self.sounds()
    }

    /// The engine reports sound from the current track.
    fn sounds(&mut self) -> &mut Self {
        let id = self.deck.current_id();
        self.event(PlaybackEvent::Playing {
            id,
            at: Duration::ZERO,
        })
    }

    fn reaches(&mut self, seconds: u64) -> &mut Self {
        let id = self.deck.current_id();
        self.event(PlaybackEvent::Position {
            id,
            at: Duration::from_secs(seconds),
        })
    }

    /// The current track plays to its end.
    fn ends(&mut self) -> &mut Self {
        self.reaches(175);
        let id = self.deck.current_id();
        self.event(PlaybackEvent::Ended { id })
    }

    /// The current track does not load although the network is there.
    fn fails(&mut self) -> &mut Self {
        let id = self.deck.current_id();
        self.event(PlaybackEvent::Unavailable {
            id,
            cause: Unplayable::Failed,
        });
        let ticket = self.deck.ticket;
        self.send(Command::Probed {
            ticket,
            answer: Answer::There,
            timed_out: false,
        })
    }

    /// Waits for an answer about the network.
    async fn probed(&mut self) {
        self.until(|command| matches!(command, Command::Probed { .. }))
            .await;
    }

    /// Stops the app and starts it again with what it wrote.
    fn restart(self) -> Self {
        self.deck.keeper.settle();
        self.deck.history.settle();
        let folder = self.folder.clone();
        drop(self);
        Self::in_folder(folder)
    }

    fn current(&self) -> String {
        self.deck
            .order
            .current()
            .map(|track| track.name.clone())
            .unwrap_or_default()
    }

    fn past(&self) -> String {
        self.deck
            .order
            .past()
            .map(|track| track.name.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn upcoming(&self) -> String {
        self.deck
            .order
            .upcoming()
            .map(|track| track.name.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn uid(&self, position: QueuePosition) -> String {
        self.deck.order.uid(position).unwrap().to_owned()
    }

    /// What the engine was told since the last look.
    fn calls(&self) -> String {
        std::mem::take(&mut *self.calls.lock().unwrap()).join(", ")
    }

    fn problems(&self) -> usize {
        self.told.problems.lock().unwrap().len()
    }
}

/// A radio that goes on for two stretches, the second of which starts with a song heard before.
struct LongRadio;

#[async_trait]
impl Radio for LongRadio {
    async fn track_radio(
        &self,
        _id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<music::Track>, Option<String>)> {
        Ok(match from {
            None => (songs(&["seed", "r1", "xr", "r2"]), Some("more".into())),
            Some(_) => (songs(&["r1", "r3"]), None),
        })
    }
}

fn tuned(seed: &str) -> Command {
    let origin = Origin {
        kind: OriginKind::Radio,
        id: seed.into(),
        name: seed.into(),
    };
    let source = logic::origin::Origin::radio(&TrackId::from(seed));
    Command::Radio(radio::Tuned {
        slug: "one".into(),
        station: Some(Station::opening(origin.clone(), source)),
        origin,
        opener: songs(&[seed]),
    })
}

impl Rig {
    async fn stretched(&mut self) {
        self.until(|command| matches!(command, Command::Refilled(..)))
            .await;
    }
}

#[tokio::test]
async fn a_radio_plays_its_song_and_fills_the_queue_behind_it() {
    let mut rig = Rig::new();
    rig.sign_in(
        "one",
        Features::default().with::<dyn Radio>(Arc::new(LongRadio)),
    );
    rig.send(tuned("seed")).sounds();
    assert_eq!((rig.current(), rig.upcoming()), ("seed".into(), "".into()));
    rig.stretched().await;
    assert_eq!(rig.upcoming(), "r1 r2");
    // Few songs are left, so the rest is asked for at once, without what was heard already.
    rig.stretched().await;
    assert_eq!(rig.upcoming(), "r1 r2 r3");
    assert!(rig.deck.order.station().is_none());
    assert_eq!(rig.deck.order.similar().count(), 0);
}

#[tokio::test]
async fn a_song_that_ends_before_its_radio_arrives_waits_for_it() {
    let mut rig = Rig::new();
    rig.sign_in(
        "one",
        Features::default().with::<dyn Radio>(Arc::new(LongRadio)),
    );
    rig.send(tuned("seed")).sounds().ends();
    assert_eq!(rig.deck.status, Status::Loading);
    rig.stretched().await;
    assert_eq!(rig.current(), "r1");
}

#[tokio::test]
async fn a_radio_that_never_comes_leaves_the_song_and_says_so() {
    let mut rig = Rig::with_radio(None);
    rig.send(tuned("seed")).sounds();
    rig.stretched().await;
    assert_eq!(rig.current(), "seed");
    assert!(
        rig.told
            .problems
            .lock()
            .unwrap()
            .contains(&Problem::NoRadio {
                name: "seed".into()
            })
    );
}

#[tokio::test]
async fn another_queue_ends_the_radio() {
    let mut rig = Rig::new();
    rig.sign_in(
        "one",
        Features::default().with::<dyn Radio>(Arc::new(LongRadio)),
    );
    rig.send(tuned("seed")).album(&["a", "b"], 0);
    rig.stretched().await;
    assert_eq!((rig.current(), rig.upcoming()), ("a".into(), "b".into()));
}

#[tokio::test]
async fn a_cleared_radio_stays_empty_and_undo_brings_it_back() {
    let mut rig = Rig::new();
    rig.sign_in(
        "one",
        Features::default().with::<dyn Radio>(Arc::new(LongRadio)),
    );
    rig.send(Command::Autoplay(false))
        .send(tuned("seed"))
        .sounds();
    rig.stretched().await;
    // More of it is on its way by now.
    rig.send(Command::ClearUpcoming);
    rig.stretched().await;
    assert_eq!(rig.upcoming(), "");
    let undo = rig.told.notices.lock().unwrap().last().cloned();
    let Some(PlayerNotice::QueueCleared { undo }) = undo else {
        panic!("nothing to undo")
    };
    rig.send(Command::PutBack(undo));
    assert_eq!(rig.upcoming(), "r1 r2");
    rig.stretched().await;
    assert_eq!(rig.upcoming(), "r1 r2 r3");
}

#[tokio::test]
async fn a_radio_cleared_while_the_queue_waits_for_it_ends_the_queue() {
    let mut rig = Rig::new();
    rig.sign_in(
        "one",
        Features::default().with::<dyn Radio>(Arc::new(LongRadio)),
    );
    rig.send(Command::Autoplay(false))
        .send(tuned("seed"))
        .sounds()
        .ends();
    assert_eq!(rig.deck.status, Status::Loading);
    rig.send(Command::ClearUpcoming);
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("seed".into(), Status::Paused)
    );
    rig.stretched().await;
    assert_eq!((rig.current(), rig.upcoming()), ("seed".into(), "".into()));
}

#[tokio::test]
async fn a_song_without_a_radio_plays_on_its_own() {
    let mut rig = Rig::new();
    rig.send(tuned("seed")).sounds();
    assert_eq!(rig.current(), "seed");
    assert_eq!(rig.problems(), 0);
}

/// A station whose second stretch is its last.
struct FakeStations;

#[async_trait]
impl music::features::Stations for FakeStations {
    async fn station(&self, _: &str) -> Result<music::Station> {
        unreachable!()
    }
    fn share_url(&self, _: &str) -> Option<String> {
        None
    }
    async fn stretch(
        &self,
        id: &str,
        from: Option<&str>,
    ) -> Result<(Vec<music::Track>, Option<String>)> {
        assert_eq!(id, "st");
        Ok(match from {
            None => unreachable!("the opener was read before"),
            Some("st") => (songs(&["s2", "s3"]), Some("late".into())),
            Some(_) => (songs(&["s4"]), None),
        })
    }
}

fn station() -> Command {
    let origin = Origin {
        kind: OriginKind::Station,
        id: "st".into(),
        name: "Station".into(),
    };
    let source = origin.source().expect("a provider's own station");
    let next = logic::station::Next::Provider("late".into());
    Command::Radio(radio::Tuned {
        slug: "one".into(),
        station: Some(Station::from(origin.clone(), source, next)),
        origin,
        opener: songs(&["s1", "s2"]),
    })
}

fn with_stations(rig: &mut Rig) {
    rig.sign_in(
        "one",
        Features::default().with::<dyn music::features::Stations>(Arc::new(FakeStations)),
    );
}

#[tokio::test]
async fn a_station_plays_on_from_where_it_stopped() {
    let mut rig = Rig::new();
    with_stations(&mut rig);
    rig.send(station()).sounds();
    rig.stretched().await;
    assert_eq!(
        (rig.current(), rig.upcoming()),
        ("s1".into(), "s2 s4".into())
    );
    assert!(rig.deck.order.station().is_none());
}

#[tokio::test]
async fn a_station_goes_on_after_a_restart() {
    let mut rig = Rig::new();
    with_stations(&mut rig);
    rig.send(station()).sounds();
    let mut rig = rig.restart();
    with_stations(&mut rig);
    rig.send(Command::Adopt("one".into()));
    rig.stretched().await;
    assert_eq!(
        (rig.current(), rig.upcoming()),
        ("s1".into(), "s2 s3".into())
    );
}

fn rest_of_the_album(ids: &[&str]) -> Command {
    Command::Complete {
        slug: "one".into(),
        origin: album(),
        rest: songs(ids),
    }
}

#[tokio::test]
async fn the_rest_of_a_collection_joins_the_part_that_plays() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 1)
        .send(queued("one", &["q"], QueuePlacement::End));
    rig.send(rest_of_the_album(&["c", "d"]));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a".into(), "b".into(), "q c d".into())
    );
    // Another queue took its place meanwhile.
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["z"]),
        index: 0,
        origin: None,
    });
    rig.send(rest_of_the_album(&["e"]));
    assert_eq!(rig.upcoming(), "");
}

#[tokio::test]
async fn the_rest_of_a_shuffled_collection_is_shuffled_in() {
    let mut rig = Rig::new();
    rig.send(Command::Shuffle(true)).album(&["a", "b"], 0);
    let rest: Vec<String> = (0..40).map(|number| format!("c{number}")).collect();
    rig.send(rest_of_the_album(
        &rest.iter().map(String::as_str).collect::<Vec<_>>(),
    ));
    let (ahead, straight) = (rig.upcoming(), format!("b {}", rest.join(" ")));
    assert_eq!(ahead.split(' ').count(), 41);
    assert_ne!(ahead, straight);
    rig.send(Command::Shuffle(false));
    assert_eq!((rig.current(), rig.upcoming()), ("a".into(), straight));
}

#[tokio::test]
async fn songs_are_placed_next_after_the_asked_ones_and_last() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    for (id, placement) in [
        ("n", QueuePlacement::Next),
        ("e", QueuePlacement::End),
        ("l", QueuePlacement::Last),
    ] {
        rig.send(Command::Place {
            slug: "one".into(),
            tracks: songs(&[id]),
            origin: Some(album()),
            placement,
        });
    }
    assert_eq!(rig.upcoming(), "n e b l");
}

#[tokio::test]
async fn a_collection_queued_into_silence_plays_from_its_first_song_that_can() {
    let mut rig = Rig::new();
    let (tracks, placement) = (songs(&["x1", "a"]), QueuePlacement::End);
    rig.send(Command::Place {
        slug: "one".into(),
        tracks,
        origin: Some(album()),
        placement,
    });
    assert_eq!(rig.current(), "a");
    assert_eq!(rig.deck.order.origin(), Some(&album()));
}

#[tokio::test]
async fn an_album_plays_from_the_chosen_song_and_queues_around_it() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d"], 1);
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a".into(), "b".into(), "c d".into())
    );
    assert_eq!(rig.calls(), "start, load b");
    assert_eq!(rig.deck.status, Status::Playing);
    assert_eq!(rig.deck.order.origin(), Some(&album()));
}

#[tokio::test]
async fn a_single_song_is_a_queue_of_one_that_ends() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).ends();
    assert_eq!((rig.past(), rig.current()), (String::new(), "a".into()));
    assert_eq!(
        (rig.deck.status, rig.deck.now()),
        (Status::Paused, Duration::ZERO)
    );
    rig.calls();
    rig.send(Command::Toggle);
    assert_eq!((rig.current(), rig.calls()), ("a".into(), "load a".into()));
}

#[tokio::test]
async fn an_unavailable_pick_leaves_what_plays_alone() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.calls();
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["x1", "c"]),
        index: 0,
        origin: None,
    });
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.calls()),
        ("a".into(), "b".into(), String::new())
    );
    assert_eq!(*rig.told.problems.lock().unwrap(), [Problem::Unavailable]);
}

#[tokio::test]
async fn songs_the_provider_does_not_stream_are_passed_over() {
    let mut rig = Rig::new();
    rig.album(&["a", "x1", "x2", "b", "x3"], 0);
    rig.calls();
    rig.reaches(175);
    assert_eq!(rig.calls(), "queue b");
    rig.event(PlaybackEvent::Ended {
        id: Some("a".into()),
    })
    .sounds();
    assert_eq!((rig.current(), rig.calls()), ("b".into(), "segue b".into()));
    // only an unavailable song is left, so there is nowhere to go
    assert!(!rig.told.playbacks.lock().unwrap().last().unwrap().has_next);
    rig.send(Command::Next);
    assert_eq!((rig.current(), rig.calls()), ("b".into(), String::new()));
    assert_eq!(rig.problems(), 0);
}

#[tokio::test]
async fn a_collection_opens_with_a_song_that_plays_or_any_of_them_shuffled() {
    let mut rig = Rig::new();
    let play = |shuffled| Command::PlayAny {
        slug: "one".into(),
        tracks: songs(&["x1", "a", "b", "c", "d", "e", "f"]),
        origin: None,
        shuffled,
        opener: None,
    };
    rig.send(play(false));
    assert_eq!(rig.current(), "a");
    let mut opened = std::collections::HashSet::new();
    for _ in 0..200 {
        rig.send(play(true));
        opened.insert(rig.current());
    }
    assert!(rig.deck.order.shuffle());
    assert_eq!(opened.len(), 6);
}

#[tokio::test]
async fn a_collection_opens_with_a_download_without_a_network() {
    let mut rig = Rig::new();
    rig.stock.cut.store(true, Ordering::Relaxed);
    rig.stock.kept.lock().unwrap().push("c");
    let tracks = || songs(&["a", "b", "c", "d"]);
    rig.send(Command::PlayAny {
        slug: "one".into(),
        tracks: tracks(),
        origin: None,
        shuffled: false,
        opener: None,
    });
    assert_eq!(rig.current(), "c");
    rig.stock.kept.lock().unwrap().clear();
    rig.send(Command::PlayAny {
        slug: "one".into(),
        tracks: tracks(),
        origin: None,
        shuffled: false,
        opener: None,
    });
    assert_eq!(
        rig.current(),
        "a",
        "with none downloaded the first song waits for the network"
    );
}

#[tokio::test]
async fn previous_restarts_a_song_that_is_under_way_and_steps_back_at_its_start() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 1).reaches(10);
    rig.calls();
    rig.send(Command::Previous);
    assert_eq!((rig.current(), rig.calls()), ("b".into(), "seek 0".into()));
    rig.event(PlaybackEvent::Seeked {
        id: Some("b".into()),
        at: Duration::ZERO,
    });
    rig.send(Command::Previous);
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.calls()),
        ("a".into(), "b".into(), "load a".into())
    );
    rig.sounds().send(Command::Previous);
    assert_eq!((rig.current(), rig.calls()), ("a".into(), "seek 0".into()));
}

#[tokio::test]
async fn a_swipe_steps_back_from_the_middle_of_a_song() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 1)
        .reaches(100)
        .send(Command::StepBack);
    assert_eq!(rig.current(), "a");
}

#[tokio::test]
async fn a_burst_of_skips_loads_only_the_last_song() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d", "e"], 0);
    rig.calls();
    rig.send(Command::Next)
        .send(Command::Next)
        .send(Command::Next);
    assert_eq!((rig.current(), rig.calls()), ("d".into(), "load b".into()));
    rig.due().await;
    assert_eq!(rig.calls(), "");
    rig.due().await;
    assert_eq!(rig.calls(), "load d");
}

#[tokio::test]
async fn repeat_off_ends_the_queue_with_its_first_song_ready() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).ends().sounds().ends();
    assert_eq!(
        (rig.past(), rig.current(), rig.deck.status),
        (String::new(), "a".into(), Status::Paused)
    );
    assert_eq!(rig.upcoming(), "b");
    rig.calls();
    rig.send(Command::Resume);
    assert_eq!(rig.calls(), "load a");
}

#[tokio::test]
async fn repeat_all_joins_the_last_song_to_the_first() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 1).send(Command::Repeat(Repeat::All));
    rig.calls();
    rig.ends();
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.calls()),
        ("a".into(), "b".into(), "queue a, segue a".into())
    );
    rig.sounds().send(Command::Next).sounds();
    rig.calls();
    rig.send(Command::Next);
    assert_eq!(rig.current(), "a");
}

#[tokio::test]
async fn repeat_one_plays_the_song_again_but_next_moves_on() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).send(Command::Repeat(Repeat::One));
    rig.calls();
    rig.ends();
    assert_eq!((rig.current(), rig.calls()), ("a".into(), "segue a".into()));
    rig.sounds().send(Command::Next);
    assert_eq!(rig.current(), "b");
}

#[tokio::test]
async fn shuffle_mixes_what_is_ahead_and_unshuffling_restores_the_order() {
    let mut rig = Rig::new();
    let ids: Vec<String> = (0..40).map(|n| format!("s{n:02}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    rig.album(&ids, 3).send(Command::Shuffle(true));
    assert_eq!(rig.current(), "s03");
    assert_ne!(rig.upcoming(), ids[4..].join(" "));
    assert_eq!(rig.deck.order.upcoming().len(), 39);
    rig.send(Command::Shuffle(false));
    assert_eq!(
        (rig.current(), rig.upcoming()),
        ("s03".into(), ids[4..].join(" "))
    );
}

#[tokio::test]
async fn play_next_goes_first_and_the_queue_behind_what_was_queued_by_hand() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.send(queued("one", &["q1", "q2"], QueuePlacement::End));
    rig.send(queued("one", &["n"], QueuePlacement::Next));
    rig.send(queued("one", &["q3"], QueuePlacement::End));
    assert_eq!(rig.upcoming(), "n q1 q2 q3 b");
    // a song queued by hand comes from no collection
    rig.send(Command::Next);
    assert_eq!((rig.current(), rig.deck.order.origin()), ("n".into(), None));
}

#[tokio::test]
async fn queueing_while_nothing_plays_starts_playing() {
    let mut rig = Rig::new();
    rig.send(queued("one", &["a", "b"], QueuePlacement::End));
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.calls()),
        ("a".into(), "b".into(), "start, load a".into())
    );
}

#[tokio::test]
async fn songs_of_two_accounts_share_a_queue() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b"], 0)
        .send(queued("two", &["t"], QueuePlacement::Next));
    assert_eq!((rig.upcoming(), rig.problems()), ("t b".into(), 0));
    // a song of another account has no join, and each plays in an engine of its own
    rig.calls();
    rig.reaches(175);
    assert_eq!(rig.calls(), "");
    rig.event(PlaybackEvent::Ended {
        id: Some("a".into()),
    })
    .sounds();
    assert_eq!(
        (rig.current(), rig.deck.playing_slug().as_deref()),
        ("t".into(), Some("two"))
    );
    assert_eq!(rig.calls(), "stop, start, segue t");
    // the queue keeps knowing whose song it was after a restart
    let mut rig = rig.restart();
    rig.sign_in("two", Features::default());
    rig.send(Command::Adopt("one".into()));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a".into(), "t".into(), "b".into())
    );
    assert_eq!(rig.deck.playing_slug().as_deref(), Some("two"));
    rig.send(Command::Next);
    assert_eq!(rig.deck.playing_slug().as_deref(), Some("one"));
}

#[tokio::test]
async fn each_play_is_reported_to_the_account_of_its_song() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b"], 0)
        .send(queued("two", &["t"], QueuePlacement::Next));
    rig.ends().sounds();
    // a pause, a seek and a load of the same song again leave the play as it is
    rig.send(Command::Pause)
        .send(Command::Resume)
        .sounds()
        .send(Command::Seek(Duration::from_secs(5)));
    let heard = Some((TrackId::from("t"), Duration::from_secs(5)));
    rig.event(PlaybackEvent::OutputChanged { heard }).sounds();
    rig.send(Command::Next).sounds();
    rig.ends();
    tokio::task::yield_now().await;
    assert_eq!(
        *rig.plays.lock().unwrap(),
        ["one a Finished", "two t Skipped", "one b Finished"]
    );
}

#[tokio::test]
async fn an_ended_session_is_replaced_before_the_song_counts_as_failed() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(40);
    rig.ended.store(true, Ordering::Relaxed);
    rig.calls();
    rig.event(PlaybackEvent::Unavailable {
        id: Some("a".into()),
        cause: Unplayable::Failed,
    });
    rig.probed().await;
    assert!(rig.current() == "a" && rig.calls().starts_with("stop, start, load a @40"));
    assert_eq!(rig.problems(), 0);
    // a song that fails with the new session as well fails by itself
    rig.fails();
    assert_eq!((rig.current(), rig.problems()), ("b".into(), 1));
}

#[tokio::test]
async fn a_session_that_ended_between_songs_is_replaced_first() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.ended.store(true, Ordering::Relaxed);
    rig.calls();
    rig.send(Command::Next);
    assert_eq!(
        (rig.deck.status, rig.calls()),
        (Status::Loading, String::new())
    );
    rig.probed().await;
    assert_eq!(rig.calls(), "stop, start, load b");
}

#[tokio::test]
async fn a_session_the_service_refuses_stops_and_says_so() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.ended.store(true, Ordering::Relaxed);
    rig.provider.stored.store(false, Ordering::Relaxed);
    rig.event(PlaybackEvent::Unavailable {
        id: Some("a".into()),
        cause: Unplayable::Failed,
    });
    rig.probed().await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
    assert_eq!(*rig.told.problems.lock().unwrap(), [Problem::Gated]);
    rig.send(Command::Resume);
    assert_eq!((rig.deck.status, rig.problems()), (Status::Paused, 2));
}

#[tokio::test]
async fn the_queue_of_an_account_that_is_away_waits_for_it() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(20).send(Command::Pause);
    let mut rig = rig.restart();
    rig.deck.accounts.sign_out("one");
    rig.provider.stored.store(true, Ordering::Relaxed);
    rig.offline.store(true, Ordering::Relaxed);
    assert!(
        rig.deck
            .accounts
            .restore("one")
            .await
            .unwrap()
            .unwrap()
            .away
    );
    rig.send(Command::Adopt("one".into()));
    assert_eq!((rig.current(), rig.upcoming()), ("a".into(), "b".into()));
    rig.send(Command::Resume).probed().await;
    assert_eq!(*rig.told.problems.lock().unwrap(), [Problem::Offline]);
    rig.offline.store(false, Ordering::Relaxed);
    rig.probed().await;
    assert!(rig.calls().starts_with("start, load a @20"));
}

#[tokio::test]
async fn a_song_chosen_before_its_account_is_back_loads_once_it_is() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(20).send(Command::Pause);
    let mut rig = rig.restart();
    rig.deck.accounts.sign_out("one");
    rig.provider.stored.store(true, Ordering::Relaxed);
    rig.deck.accounts.expect_kept();
    rig.send(Command::Adopt("one".into()));
    assert_eq!(
        (rig.current(), rig.deck.status, rig.deck.now().as_secs()),
        ("a".into(), Status::Paused, 20)
    );
    // One that was downloaded meanwhile is no reason to pass over the one that was asked for.
    rig.stock.kept.lock().unwrap().push("c");
    let chosen = Command::PlayAny {
        slug: "one".into(),
        tracks: songs(&["b", "c"]),
        origin: None,
        shuffled: false,
        opener: None,
    };
    rig.send(chosen);
    assert_eq!(
        (rig.current(), rig.deck.status, rig.calls()),
        ("b".into(), Status::Loading, String::new())
    );
    rig.deck.accounts.restore("one").await.unwrap();
    rig.probed().await;
    assert_eq!((rig.calls().as_str(), rig.problems()), ("start, load b", 0));
}

/// Waits until `done` holds for what the player told.
async fn heard(told: &Told, done: impl Fn(&Told) -> bool) {
    let waiting = async {
        while !done(told) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("the player says nothing");
}

#[tokio::test]
async fn a_provider_that_panics_leaves_a_player_that_goes_on() {
    let mut rig = Rig::new();
    rig.album(&["a", "boom", "c"], 0)
        .send(Command::Repeat(Repeat::All))
        .calls();
    let Rig {
        deck,
        incoming,
        told,
        calls,
        ..
    } = rig;
    let commands = deck.commands.clone();
    tokio::spawn(deck.run(incoming));
    commands.send(Command::Next).ok();
    heard(&told, |told| !told.problems.lock().unwrap().is_empty()).await;

    assert_eq!(*told.problems.lock().unwrap(), [Problem::Unavailable]);
    let shown = told.playbacks.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        (
            shown.track.unwrap().name.as_str(),
            shown.status,
            shown.repeat
        ),
        ("boom", Status::Paused, Repeat::All)
    );
    assert_eq!((shown.has_previous, shown.has_next), (true, true));
    // The old engine is told to stop, and the queue goes on from the broken song in a new one.
    commands.send(Command::Next).ok();
    let loads = |calls: &Calls| calls.lock().unwrap().iter().any(|call| call == "load c");
    let calls = calls.clone();
    heard(&told, |_| loads(&calls)).await;
    assert_eq!(calls.lock().unwrap().join(", "), "stop, start, load c");
    // Asking for it again breaks again, without taking the player along.
    commands.send(Command::Previous).ok();
    heard(&told, |told| told.problems.lock().unwrap().len() == 2).await;
    commands.send(Command::Next).ok();
    heard(&told, |_| {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| *call == "load c")
            .count()
            == 2
    })
    .await;
}

#[tokio::test]
async fn an_engine_that_ends_by_itself_is_replaced_once_for_the_same_place() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(30).calls();
    let gone = |rig: &Rig| Command::Gone(rig.deck.generation);
    let old = gone(&rig);
    rig.send(old);
    assert_eq!(rig.calls(), "stop, start, load a @30000");
    // Word of the engine that was replaced says nothing about the new one.
    let old = Command::Gone(rig.deck.generation - 1);
    rig.send(old);
    assert_eq!((rig.calls().as_str(), rig.problems()), ("", 0));
    let again = gone(&rig);
    rig.send(again).due().await;
    assert_eq!((rig.current(), rig.problems()), ("b".into(), 1));
    // A paused song waits for the listener.
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0)
        .reaches(30)
        .send(Command::Pause)
        .calls();
    let paused = gone(&rig);
    rig.send(paused);
    assert_eq!(
        (
            rig.calls().as_str(),
            rig.deck.now().as_secs(),
            rig.problems()
        ),
        ("stop", 30, 0)
    );
    rig.send(Command::Resume);
    assert_eq!(rig.calls(), "start, load a @30000");
}

#[tokio::test]
async fn signing_out_takes_only_that_accounts_songs() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b"], 0)
        .send(queued("two", &["t", "u"], QueuePlacement::End));
    rig.send(Command::Forget("two".into()));
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.deck.status),
        ("a".into(), "b".into(), Status::Playing)
    );
}

#[tokio::test]
async fn what_arrives_of_an_account_after_its_sign_out_is_left_out() {
    let mut rig = Rig::with_radio(Some(vec!["s"]));
    rig.album(&["a", "b"], 0);
    let Some(Command::Refilled(_, request, _)) = rig.incoming.recv().await else {
        panic!("no songs were asked for")
    };
    rig.send(Command::Forget("two".into()));
    rig.send(queued("two", &["t"], QueuePlacement::End));
    rig.send(Command::Refilled(
        "two".into(),
        request,
        Ok((songs(&["u"]), None).into()),
    ));
    assert_eq!(rig.upcoming(), "b");

    let handle = rig.handle();
    let start = handle.claim();
    handle.send(Command::Forget("two".into()));
    assert!(
        !handle.holds(start),
        "a collection that still loads does not start"
    );
}

#[tokio::test]
async fn a_play_is_noted_for_the_profile_and_for_nobody_after_the_sign_out() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).sounds();
    rig.deck.accounts.sign_out("one");
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["b"]),
        index: 0,
        origin: None,
    })
    .sounds();
    rig.send(Command::Forget("one".into()));
    assert_eq!(rig.deck.history.names("one:ada"), ["a"]);
    assert!(rig.deck.history.names("one").is_empty());
}

#[tokio::test]
async fn a_queue_that_waits_for_its_account_loses_the_songs_of_one_that_leaves() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b"], 0)
        .send(queued("two", &["t"], QueuePlacement::End))
        .send(Command::Pause);
    let mut rig = rig.restart();
    rig.send(Command::Forget("two".into()));
    let mut rig = rig.restart();
    rig.send(Command::Adopt("one".into()));
    assert_eq!((rig.current(), rig.upcoming()), ("a".into(), "b".into()));
}

#[tokio::test]
async fn only_youtube_waits_for_its_token() {
    crate::minting::unsettle();
    let mut rig = Rig::new();
    rig.sign_in("youtube", Features::default());
    let refuse = |rig: &mut Rig, slug: &str| {
        rig.send(Command::Play {
            slug: slug.into(),
            tracks: songs(&["a", "b"]),
            index: 0,
            origin: None,
        });
        let id = rig.deck.current_id();
        rig.event(PlaybackEvent::Unavailable {
            id: id.clone(),
            cause: Unplayable::Failed,
        });
        rig.deck.retried == id
    };
    assert!(!refuse(&mut rig, "one"));
    assert!(refuse(&mut rig, "youtube"));
}

#[tokio::test]
async fn a_lost_network_holds_the_song_until_it_is_back() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.offline.store(true, Ordering::Relaxed);
    rig.calls();
    rig.event(PlaybackEvent::Unavailable {
        id: Some("a".into()),
        cause: Unplayable::Failed,
    });
    rig.probed().await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Loading)
    );
    assert_eq!(*rig.told.problems.lock().unwrap(), [Problem::Offline]);
    rig.offline.store(false, Ordering::Relaxed);
    rig.probed().await;
    assert_eq!((rig.current(), rig.calls()), ("a".into(), "load a".into()));
}

#[tokio::test]
async fn a_connection_that_returns_ends_the_wait_for_the_next_look() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.offline.store(true, Ordering::Relaxed);
    rig.event(PlaybackEvent::Unavailable {
        id: Some("a".into()),
        cause: Unplayable::Failed,
    });
    rig.probed().await;
    rig.calls();
    rig.offline.store(false, Ordering::Relaxed);
    let asked = Instant::now();
    rig.send(Command::Linked).probed().await;
    assert!(asked.elapsed() < PROBE[0]);
    assert_eq!((rig.current(), rig.calls()), ("a".into(), "load a".into()));
}

#[tokio::test]
async fn a_song_that_never_comes_is_asked_for_again_and_then_passed_over() {
    let mut rig = Rig::new();
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["a", "b"]),
        index: 0,
        origin: None,
    });
    rig.calls();
    let ticket = rig.deck.ticket;
    rig.send(Command::Overdue(ticket));
    assert_eq!(
        (rig.current(), rig.calls()),
        ("a".into(), "stop, start, load a".into())
    );
    // the first load's limit says nothing about the second
    rig.send(Command::Overdue(ticket));
    assert_eq!(rig.calls(), "");
    let ticket = rig.deck.ticket;
    rig.send(Command::Overdue(ticket)).probed().await;
    assert_eq!((rig.current(), rig.problems()), ("b".into(), 1));
    // a song that plays is never overdue
    rig.due().await;
    let ticket = rig.deck.ticket;
    rig.sounds().send(Command::Overdue(ticket));
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("b".into(), Status::Playing)
    );
}

#[tokio::test]
async fn a_pause_while_the_network_is_gone_stays_a_pause() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.offline.store(true, Ordering::Relaxed);
    rig.event(PlaybackEvent::Unavailable {
        id: Some("a".into()),
        cause: Unplayable::Failed,
    });
    rig.probed().await;
    rig.send(Command::Pause);
    rig.calls();
    let ticket = rig.deck.ticket;
    rig.send(Command::Probed {
        ticket,
        answer: Answer::There,
        timed_out: false,
    });
    assert_eq!(
        (rig.current(), rig.deck.status, rig.calls()),
        ("a".into(), Status::Paused, String::new())
    );
}

#[tokio::test]
async fn jumps_go_both_ways_and_keep_the_rest() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d"], 0);
    let c = rig.uid(QueuePosition::Upcoming(1));
    rig.send(Command::Jump(c));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a b".into(), "c".into(), "d".into())
    );
    let a = rig.uid(QueuePosition::Past(0));
    rig.send(Command::Jump(a));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        (String::new(), "a".into(), "b c d".into())
    );
}

#[tokio::test]
async fn an_edit_takes_back_the_song_that_was_lined_up() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d"], 0).reaches(175);
    assert!(rig.calls().ends_with("queue b"));
    let b = rig.uid(QueuePosition::Upcoming(0));
    rig.send(Command::Remove(b)).reaches(176);
    assert_eq!(
        (rig.upcoming(), rig.calls()),
        ("c d".into(), "unline, queue c".into())
    );
    rig.send(Command::Move(1, 0)).reaches(177);
    assert_eq!(
        (rig.upcoming(), rig.calls()),
        ("d c".into(), "unline, queue d".into())
    );
    rig.send(Command::ClearUpcoming).reaches(178);
    assert_eq!(
        (rig.upcoming(), rig.calls()),
        (String::new(), "unline".into())
    );
}

#[tokio::test]
async fn a_gapless_join_never_stops_the_clock_or_the_play_state() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).ends().sounds();
    let playbacks = rig.told.playbacks.lock().unwrap();
    let first = playbacks
        .iter()
        .position(|playback| playback.status == Status::Playing)
        .unwrap();
    assert!(
        playbacks[first..]
            .iter()
            .all(|playback| playback.status == Status::Playing)
    );
    assert_eq!(playbacks.last().unwrap().track.as_ref().unwrap().id, "b");
}

#[tokio::test]
async fn similar_songs_follow_the_queue_and_go_with_the_switch() {
    let mut rig = Rig::with_radio(Some(vec!["a", "s1", "x1", "s2"]));
    rig.album(&["a", "b"], 0).similar().await;
    // what the queue holds already and what does not play are left out
    assert_eq!(rig.upcoming(), "b s1 s2");
    rig.send(Command::Repeat(Repeat::All));
    assert_eq!(rig.upcoming(), "b");
    rig.send(Command::Repeat(Repeat::Off)).similar().await;
    assert_eq!(rig.upcoming(), "b s1 s2");
    rig.send(Command::Autoplay(false));
    assert_eq!(rig.upcoming(), "b");
}

/// The engine may have gone on to the similar song by the time it hears that the song is taken back.
#[tokio::test]
async fn a_queue_that_ends_leaves_a_silent_engine() {
    let mut rig = Rig::with_radio(Some(vec!["s1"]));
    rig.album(&["a"], 0).similar().await;
    rig.reaches(175);
    assert!(rig.calls().ends_with("queue s1"));
    rig.send(Command::Autoplay(false)).ends();
    assert_eq!(
        (rig.current(), rig.deck.status, rig.calls()),
        ("a".into(), Status::Paused, "unline, pause".into())
    );
    rig.event(PlaybackEvent::Playing {
        id: Some(TrackId::from("s1")),
        at: Duration::ZERO,
    });
    assert_eq!(rig.deck.status, Status::Paused);
    rig.send(Command::Resume);
    assert_eq!(rig.calls(), "load a");
}

#[tokio::test]
async fn a_queue_that_runs_out_waits_for_the_similar_songs_under_way() {
    let mut rig = Rig::with_radio(Some(vec!["s1", "s2"]));
    rig.album(&["a"], 0).ends();
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Loading)
    );
    rig.similar().await;
    assert_eq!((rig.current(), rig.upcoming()), ("s1".into(), "s2".into()));
    assert!(rig.calls().ends_with("segue s1"));
}

#[tokio::test]
async fn a_radio_that_fails_is_asked_once_more_and_then_the_queue_ends() {
    let mut rig = Rig::with_radio(None);
    rig.album(&["a"], 0).similar().await;
    rig.reaches(20).ends();
    assert_eq!(rig.deck.status, Status::Loading);
    rig.similar().await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
    assert!(rig.incoming.try_recv().is_err());
}

#[tokio::test]
async fn a_pause_during_the_wait_holds_the_first_similar_song() {
    let mut rig = Rig::with_radio(Some(vec!["s1"]));
    rig.album(&["a"], 0)
        .ends()
        .send(Command::Pause)
        .similar()
        .await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("s1".into(), Status::Paused)
    );
    rig.calls();
    rig.send(Command::Toggle);
    assert_eq!(rig.calls(), "load s1");
}

#[tokio::test]
async fn a_provider_without_a_radio_just_ends() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).ends();
    assert_eq!(rig.deck.status, Status::Paused);
}

#[tokio::test]
async fn a_song_that_fails_is_passed_over_and_three_in_a_row_stop() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d", "e"], 0);
    rig.calls();
    rig.fails().due().await;
    assert_eq!((rig.current(), rig.calls()), ("b".into(), "load b".into()));
    rig.fails().due().await;
    rig.fails();
    assert_eq!(
        (rig.current(), rig.deck.status, rig.problems()),
        ("d".into(), Status::Paused, 3)
    );
    rig.calls();
    // the network is back, and play has to load a song the engine never got
    rig.send(Command::Toggle).due().await;
    assert_eq!(rig.calls(), "load d");
    // the count starts over with the listener's own choice
    rig.fails().due().await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("e".into(), Status::Loading)
    );
}

#[tokio::test]
async fn the_last_song_stays_when_it_fails_and_play_tries_it_again() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(40).fails();
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
    rig.calls();
    rig.send(Command::Toggle).due().await;
    let calls = rig.calls();
    assert!(calls.starts_with("load a @40"), "{calls}");
}

#[tokio::test]
async fn a_throttled_song_is_asked_for_again() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.calls();
    rig.event(PlaybackEvent::Throttled {
        id: Some("a".into()),
    });
    assert_eq!(
        (rig.current(), rig.deck.status, rig.problems()),
        ("a".into(), Status::Loading, 0)
    );
    rig.due().await;
    assert!(rig.calls().starts_with("load a"));
}

#[tokio::test]
async fn a_song_whose_stream_breaks_goes_on_where_it_stopped() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(40);
    rig.calls();
    rig.event(PlaybackEvent::Ended {
        id: Some("a".into()),
    });
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Loading)
    );
    assert!(rig.calls().starts_with("load a @40"));
    // the server is there but does not serve it yet, so the song is tried again in a moment
    rig.fails();
    assert_eq!(
        (rig.current(), rig.deck.status, rig.problems()),
        ("a".into(), Status::Loading, 0)
    );
    rig.due().await;
    assert!(rig.calls().starts_with("load a @40"));
    // it plays on, and a second break further along is taken up as well
    rig.sounds().reaches(90).event(PlaybackEvent::Ended {
        id: Some("a".into()),
    });
    assert!(rig.calls().starts_with("load a @90"));
}

#[tokio::test]
async fn a_song_that_always_ends_in_one_place_is_left_there() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0)
        .reaches(40)
        .event(PlaybackEvent::Ended {
            id: Some("a".into()),
        });
    rig.reaches(40).event(PlaybackEvent::Ended {
        id: Some("a".into()),
    });
    assert_eq!(rig.current(), "b");
}

#[tokio::test]
async fn a_refusal_stops_and_play_asks_again() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).event(PlaybackEvent::Blocked);
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
    rig.calls();
    rig.send(Command::Resume);
    assert!(rig.calls().starts_with("load a"));
}

#[tokio::test]
async fn a_pause_while_a_song_loads_holds_and_a_late_end_does_not_play_on() {
    let mut rig = Rig::new();
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["a", "b"]),
        index: 0,
        origin: None,
    });
    rig.send(Command::Pause);
    rig.calls();
    rig.sounds();
    assert_eq!(
        (rig.deck.status, rig.calls()),
        (Status::Paused, "pause".into())
    );
    rig.send(Command::Resume).sounds();
    assert_eq!(rig.deck.status, Status::Playing);
    rig.send(Command::Pause);
    rig.calls();
    rig.event(PlaybackEvent::Ended {
        id: Some("a".into()),
    });
    assert_eq!(
        (rig.current(), rig.deck.status, rig.calls()),
        ("b".into(), Status::Paused, "pause".into())
    );
}

#[tokio::test]
async fn answers_the_listener_has_overtaken_change_nothing() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0)
        .send(Command::Pause)
        .send(Command::Resume);
    rig.event(PlaybackEvent::Paused {
        id: Some("a".into()),
        at: Duration::from_secs(1),
    });
    assert_ne!(rig.deck.status, Status::Paused);
    // another song's events are about one fetched ahead or left behind
    rig.sounds().event(PlaybackEvent::Ended {
        id: Some("z".into()),
    });
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Playing)
    );
}

#[tokio::test]
async fn a_long_silence_closes_the_output() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(50).send(Command::Pause);
    rig.event(PlaybackEvent::Paused {
        id: Some("a".into()),
        at: Duration::from_secs(50),
    });
    rig.send(Command::Quiet);
    assert!(rig.deck.engine.is_some());
    rig.deck.quiet_since = Some(SystemTime::now() - Duration::from_secs(600));
    rig.calls();
    rig.send(Command::Quiet);
    assert_eq!(
        (rig.calls(), rig.deck.engine.is_none(), rig.current()),
        ("stop".into(), true, "a".into())
    );
    rig.send(Command::Resume);
    let calls = rig.calls();
    assert!(
        calls.starts_with("start") && calls.contains("load a @50000"),
        "{calls}"
    );
}

#[tokio::test]
async fn a_long_pause_loads_the_song_afresh_where_it_stood() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(50).send(Command::Pause);
    rig.event(PlaybackEvent::Paused {
        id: Some("a".into()),
        at: Duration::from_secs(50),
    });
    rig.deck.paused_at = Some(SystemTime::now() - Duration::from_secs(600));
    rig.calls();
    rig.send(Command::Resume);
    assert_eq!(rig.calls(), "load a @50000");
}

#[tokio::test]
async fn the_clock_parks_at_a_seek_until_its_sound_is_heard() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(10);
    rig.calls();
    rig.told.progress.lock().unwrap().clear();
    rig.send(Command::Seek(Duration::from_secs(90)));
    // reports from before the seek are still on their way
    rig.reaches(10).reaches(11);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(rig.deck.now(), Duration::from_secs(90));
    // the engine stopped a packet short of the target
    rig.event(PlaybackEvent::Seeked {
        id: Some("a".into()),
        at: Duration::from_millis(89_960),
    });
    assert_eq!(*rig.told.progress.lock().unwrap(), [90_000]);
    std::thread::sleep(Duration::from_millis(20));
    assert!(rig.deck.now() > Duration::from_secs(90));
}

#[tokio::test]
async fn a_seek_waits_for_the_one_before_it_and_only_the_last_is_sent() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0);
    rig.calls();
    for at in [30, 60, 90] {
        rig.send(Command::Seek(Duration::from_secs(at)));
    }
    assert_eq!(rig.calls(), "seek 30000");
    rig.event(PlaybackEvent::Seeked {
        id: Some("a".into()),
        at: Duration::from_secs(30),
    });
    assert_eq!(
        (rig.calls(), rig.deck.now()),
        ("seek 90000".into(), Duration::from_secs(90))
    );
}

#[tokio::test]
async fn a_seek_while_paused_holds_and_past_the_end_stops_there() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).send(Command::Pause);
    rig.calls();
    rig.send(Command::Seek(Duration::from_secs(999)));
    assert_eq!(
        (rig.calls(), rig.deck.now()),
        ("seek 180000".into(), Duration::from_secs(180))
    );
    assert_eq!(rig.deck.status, Status::Paused);
}

#[tokio::test]
async fn a_report_about_something_else_carries_the_position_of_that_moment() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(30);
    std::thread::sleep(Duration::from_millis(120));
    rig.send(Command::Shuffle(true));
    let at = rig
        .told
        .playbacks
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .position_ms;
    assert!((30_120..31_000).contains(&at), "{at}");
}

#[tokio::test]
async fn an_engine_gone_silent_stops_the_clock() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(30);
    rig.deck.since = rig.deck.since.map(|since| since - Duration::from_secs(20));
    assert_eq!(rig.deck.now(), Duration::from_secs(30) + LONGEST_COUNT);
}

#[tokio::test]
async fn a_new_output_plays_on_from_what_was_heard_and_stays_paused_when_it_was() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0).reaches(30);
    rig.calls();
    rig.event(PlaybackEvent::OutputChanged {
        heard: Some(("a".into(), Duration::from_secs(29))),
    });
    assert_eq!(rig.calls(), "stop, start, load a @29000");
    rig.sounds().reaches(31).send(Command::Pause);
    rig.calls();
    rig.event(PlaybackEvent::OutputChanged { heard: None });
    assert_eq!(
        (rig.calls(), rig.deck.status),
        ("stop".into(), Status::Paused)
    );
}

#[tokio::test]
async fn a_new_session_of_the_account_gets_a_new_engine() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.sign_in("one", Features::default());
    rig.calls();
    rig.send(Command::Next);
    assert_eq!(rig.calls(), "stop, start, load b");
}

#[tokio::test]
async fn signing_out_drops_the_queue_and_the_engine() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.calls();
    rig.send(Command::Forget("two".into()));
    assert_eq!(rig.current(), "a");
    rig.send(Command::Forget("one".into()));
    assert_eq!(
        (rig.current(), rig.upcoming(), rig.calls()),
        (String::new(), String::new(), "stop".into())
    );
    rig.deck.keeper.settle();
    assert_eq!(rig.deck.keeper.read().queue, None);
}

#[tokio::test]
async fn a_switch_to_another_account_stops_the_song_and_empties_the_queue() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b", "c"], 0)
        .send(Command::Next)
        .sounds()
        .send(queued("two", &["t"], QueuePlacement::End))
        .send(Command::Sleep(Some(Sleep::EndOfTrack)));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a".into(), "b".into(), "t c".into())
    );
    rig.calls();
    rig.send(Command::Leave);
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        Default::default()
    );
    assert_eq!(
        (
            rig.calls().as_str(),
            rig.deck.status,
            rig.deck.sleep.is_none()
        ),
        ("stop", Status::Idle, true)
    );
    // Neither account finds the queue again, now or after the next start.
    rig.send(Command::Adopt("one".into())).send(Command::Resume);
    assert_eq!((rig.current(), rig.calls()), Default::default());
    let mut rig = rig.restart();
    rig.send(Command::Adopt("one".into()));
    assert_eq!(rig.current(), "");
}

#[tokio::test]
async fn a_switch_before_the_kept_queue_is_back_drops_it() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).send(Command::Pause);
    let mut rig = rig.restart();
    rig.send(Command::Leave).send(Command::Adopt("one".into()));
    assert_eq!(rig.current(), "");
}

#[tokio::test]
async fn the_queue_and_the_settings_come_back_after_a_restart() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c"], 1)
        .send(Command::Repeat(Repeat::All))
        .send(Command::Autoplay(false));
    // paused, since the clock of a playing song runs on until it is written
    let id = rig.deck.current_id();
    rig.send(Command::Pause).event(PlaybackEvent::Paused {
        id,
        at: Duration::from_secs(65),
    });
    let mut rig = rig.restart();
    assert_eq!(
        (rig.deck.repeat(), rig.deck.order.autoplay()),
        (Repeat::All, false)
    );
    // another account comes back first, and a setting changes meanwhile
    rig.send(Command::Adopt("two".into()))
        .send(Command::Repeat(Repeat::Off));
    assert_eq!(rig.current(), "");
    rig.send(Command::Adopt("one".into()));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a".into(), "b".into(), "c".into())
    );
    assert_eq!(
        (rig.deck.status, rig.deck.now()),
        (Status::Paused, Duration::from_secs(65))
    );
    assert_eq!(rig.deck.order.origin(), Some(&album()));
    assert_eq!(rig.calls(), "");
    rig.send(Command::Toggle);
    assert_eq!(rig.calls(), "start, load b @65000");
}

#[tokio::test]
async fn a_queue_started_first_is_not_replaced_by_the_last_launchs() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0);
    let mut rig = rig.restart();
    rig.album(&["z"], 0).send(Command::Adopt("one".into()));
    assert_eq!(rig.current(), "z");
}

#[tokio::test]
async fn the_history_notes_each_play_once_and_outlives_a_restart() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0)
        .send(Command::Pause)
        .send(Command::Resume);
    rig.sounds().ends().sounds();
    let names = |history: &History| -> Vec<String> { history.names("one:ada") };
    assert_eq!(names(&rig.deck.history), ["b", "a"]);
    rig.send(Command::Play {
        slug: "one".into(),
        tracks: songs(&["b"]),
        index: 0,
        origin: None,
    })
    .sounds();
    assert_eq!(
        names(&rig.deck.history),
        ["b", "a"],
        "the same song again is the same play"
    );
    rig.deck.history.settle();
    let open = || {
        History::open(
            rig.folder.0.join("history.json"),
            Arc::new(Covers::in_memory()),
        )
    };
    let again = open();
    assert_eq!(names(&again), ["b", "a"]);
    again.remove("one:bob", "b");
    assert_eq!(names(&again), ["b", "a"], "another profile keeps its own");
    again.remove("one:ada", "b");
    assert_eq!(names(&again), ["a"]);
    again.leave("one");
    again.settle();
    assert_eq!(names(&open()), ["a"], "a sign-out keeps the plays");
}

#[tokio::test]
async fn a_broken_file_reads_as_a_first_launch() {
    let folder = Folder::new();
    std::fs::write(folder.0.join("queue.json"), b"{ not json").unwrap();
    std::fs::write(folder.0.join("history.json"), b"[").unwrap();
    let rig = Rig::in_folder(Arc::new(folder));
    assert!(rig.deck.order.autoplay() && rig.deck.revivable.is_none());
}

#[tokio::test]
async fn without_a_network_the_queue_goes_from_download_to_download() {
    let mut rig = Rig::new();
    rig.stock.kept.lock().unwrap().extend(["a", "c"]);
    rig.stock.cut.store(true, Ordering::Relaxed);
    rig.album(&["a", "b", "c", "d"], 0).ends();
    assert_eq!(rig.current(), "c");
    rig.send(Command::Next);
    assert_eq!(
        rig.current(),
        "d",
        "it waits on the next song when none is kept"
    );
}

/// Changes what streams on mobile data, which every engine of these tests plays over.
fn streams_at(rig: &mut Rig, level: StreamLevel, reload: bool) {
    rig.deck.accounts.settings.meter(true);
    rig.deck.accounts.settings.set_stream(
        "one",
        StreamNetwork::Mobile,
        StreamAsk {
            level,
            format: None,
            bitrate: None,
        }
        .into(),
    );
    rig.send(Command::Retune { reload });
}

#[tokio::test]
async fn a_chosen_quality_loads_the_playing_song_again_where_it_is() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(60);
    rig.calls();
    streams_at(&mut rig, StreamLevel::Low, true);
    let calls = rig.calls();
    assert!(calls.starts_with("retune low, load a @60"), "{calls}");
    streams_at(&mut rig, StreamLevel::Low, true);
    assert_eq!(rig.calls(), "");
}

#[tokio::test]
async fn a_changed_network_waits_for_the_next_song() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(175);
    assert!(rig.calls().contains(" b"));
    streams_at(&mut rig, StreamLevel::Low, false);
    assert_eq!(rig.calls(), "retune low");
    assert_eq!(
        (rig.deck.status, rig.deck.lined.clone()),
        (Status::Playing, None)
    );
}

#[tokio::test]
async fn a_paused_song_takes_a_chosen_quality_when_it_goes_on() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0).reaches(60).send(Command::Pause);
    rig.calls();
    streams_at(&mut rig, StreamLevel::Normal, true);
    assert_eq!(
        (rig.calls(), rig.deck.status),
        ("retune normal".into(), Status::Paused)
    );
    rig.send(Command::Resume);
    let calls = rig.calls();
    assert!(calls.starts_with("load a @60"), "{calls}");
}
