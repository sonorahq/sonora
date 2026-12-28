//! The Rust half of the phone apps: the desktop app's providers, queue rules and playback engines
//! behind one object that Swift and Kotlin call through UniFFI.
//!
//! The app owns everything the listener sees. This crate owns what the desktop app already
//! decided: how a service is signed in to and read, what plays after what, and how it sounds.

uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
mod android;
mod apple;
mod arrange;
mod artist_songs;
mod borrowed;
mod browse;
mod catalogue;
mod checks;
mod collections;
mod comments;
mod connect;
mod covers;
mod downloads;
mod folders;
mod guard;
mod history;
mod home;
mod keeper;
mod library;
mod links;
mod logging;
mod lyrics;
mod minting;
mod models;
mod network;
mod opened;
mod pages;
mod player;
mod playlists;
mod profile;
mod ranking;
mod releases;
mod reports;
mod reposts;
mod retiring;
mod scrobbling;
mod search;
mod session;
mod settings;
mod shelved;
mod song;
mod spectrum;
mod streams;
mod systemplayer;
mod webplayer;

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use music::SignInFailure;
use tokio::runtime::Runtime;
use tokio::task::{AbortHandle, JoinHandle};

pub use arrange::{Arrangement, Choices, Sieve, SortChoice, SortField, Sorting, Span};
pub use browse::{BrowseDetail, BrowsePage, BrowseSink, Featured};
pub use catalogue::ArtistSink;
pub use checks::BrowserCheck;
pub use collections::{Abilities, LibraryIds, QueueAnswer, QueuePlace, SongCredit};
pub use comments::{CommentSheet, CommentThread, SongComment, SongComments, TimedComment};
pub use connect::{DeviceWatcher, PlaybackDevice, PlaybackDeviceKind};
pub use covers::cover_key;
pub use downloads::{
    CollectionDownload, CollectionKind, DownloadList, DownloadPause, DownloadSettings,
    DownloadState, DownloadUsage, Downloaded, DownloadsLeft, DownloadsListener, DownloadsUnderway,
};
pub use folders::{PlaylistFolder, PlaylistRow};
pub use home::HomeSink;
pub use library::{
    AlbumList, ArtistList, LibraryListener, LibraryPart, ListState, PlaylistList, SongList,
};
pub use links::{ItemKind, LinkAnswer, ShareWays};
pub use lyrics::{
    Lyrics, LyricsAnswer, LyricsLane, LyricsLine, LyricsListener, LyricsSubmitter, LyricsWord,
};
pub use models::*;
pub use opened::{DiscographyKind, DiscographyList, ReleasePage};
pub use player::{
    Listener, Origin, OriginKind, Playback, PlayerNotice, Problem, Queue, Queued, QueuedAs, Repeat,
    SessionMember, SessionNotice, SessionServerAnswer, SessionWait, SharedSession, SkippedPart,
    SleepTimer, Status, Together,
};
pub use playlists::{CoverChange, EditedPlaylist, PlaylistError, PlaylistRights};
pub use profile::{PeoplePage, ProfileCircle, ProfileDetail, ProfileSink};
pub use releases::{
    ReleaseFeed, ReleaseFilter, ReleaseGroup, ReleaseListener, ReleasePeriod, ReleaseStep,
};
pub use scrobbling::{LinkForm, LinkOutcome, LinkPage, Scrobbler};
pub use search::SearchSink;
pub use session::{
    Account, AccountChoice, AccountKind, AccountWatcher, Identity, KeptAccount, ServerConnection,
    ServerLibraries, ServerLibrary, Service, SignInMethod, SignInPrompt, SignInPrompts,
    SignInRequest, WebSignIn,
};
pub use settings::{
    EqualizerPreset, EqualizerSound, LyricsSource, Preferences, SessionServer, StreamAsk,
    StreamChoice, StreamFormat, StreamLevel, StreamNetwork, StreamOffer,
};
pub use song::{
    CreditGroup, CreditedPerson, DescriptionPart, KeptSong, Person, SongArtist, SongAudience,
    SongCounts, SongDate, SongDetail, SongFan, SongFeatures, SongListening, SongNotes, SongPeople,
    SongPlace,
};
pub use systemplayer::{
    SystemPlayer, SystemPlayerReport, SystemPlayerStanding, SystemPlayerState, SystemPlayerTrouble,
    SystemSong,
};
pub use webplayer::{AppleOutput, WebPlayer, WebPlayerPage};

use player::{Command, Sleep};
use session::Accounts;

/// A call that needs an account reached a service nobody is signed in to.
#[derive(Debug)]
pub(crate) struct NotSignedIn;

impl std::fmt::Display for NotSignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not signed in")
    }
}

impl std::error::Error for NotSignedIn {}

/// Why a sign-in did not go through, so the app can say something more useful than "failed".
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum SignInProblem {
    Premium,
    Subscription,
    Region,
    /// A kept or handed over session is no longer good.
    Credentials,
    /// The server did not accept the username and password typed.
    Password,
    Network,
    Blocked,
    Cancelled,
    Refused,
}

/// What a failed call tells the app. `message` is English meant for a log and is never shown.
#[derive(Debug, uniffi::Error)]
pub enum CoreError {
    NotSignedIn,
    /// The service could not be reached.
    Offline,
    /// The service asked for fewer requests.
    Busy,
    /// The service refuses the network the phone connects from.
    Blocked,
    SignIn {
        problem: SignInProblem,
        message: String,
    },
    Failed {
        message: String,
    },
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotSignedIn => f.write_str("not signed in"),
            Self::Offline => f.write_str("the service could not be reached"),
            Self::Busy => f.write_str("the service is busy"),
            Self::Blocked => f.write_str("the service refuses this network"),
            Self::SignIn { message, .. } | Self::Failed { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for CoreError {}

impl From<anyhow::Error> for CoreError {
    fn from(error: anyhow::Error) -> Self {
        if error.downcast_ref::<NotSignedIn>().is_some() {
            return Self::NotSignedIn;
        }
        let message = format!("{error:#}");
        let Some(failure) = error.downcast_ref::<SignInFailure>() else {
            if music::trouble::offline(&message) {
                return Self::Offline;
            }
            if music::trouble::busy(&message) {
                return Self::Busy;
            }
            if music::trouble::blocked(&message) {
                return Self::Blocked;
            }
            return Self::Failed { message };
        };
        let problem = match failure.0 {
            music::SignInProblem::Premium => SignInProblem::Premium,
            music::SignInProblem::Subscription => SignInProblem::Subscription,
            music::SignInProblem::Region => SignInProblem::Region,
            music::SignInProblem::Credentials => SignInProblem::Credentials,
            music::SignInProblem::Password => SignInProblem::Password,
            music::SignInProblem::Network => SignInProblem::Network,
            music::SignInProblem::Blocked => SignInProblem::Blocked,
            music::SignInProblem::Cancelled => SignInProblem::Cancelled,
            music::SignInProblem::Refused => SignInProblem::Refused,
        };
        Self::SignIn { problem, message }
    }
}

/// The whole core. The app makes one at launch and keeps it for as long as it runs.
#[derive(uniffi::Object)]
pub struct Sonora {
    runtime: Runtime,
    accounts: Arc<Accounts>,
    history: Arc<history::History>,
    covers: Arc<covers::Covers>,
    network: Arc<network::Network>,
    lyricist: Arc<lyrics::Lyricist>,
    downloads: Arc<downloads::Downloads>,
    pages: Arc<pages::Pages>,
    scrobbling: Arc<scrobbling::Scrobbling>,
    /// The search under way and the account it asks, which the next one stops.
    searching: Mutex<Option<(String, AbortHandle)>>,
    player: player::Handle,
    /// Held by the playlist change under way, since one is made at a time.
    changes: Arc<tokio::sync::Mutex<()>>,
}

impl Sonora {
    /// Runs `work` on the core's own runtime, which the providers' network code expects to be
    /// inside, and hands its answer back to the task of the app that waits for it.
    pub(crate) async fn run<T, F>(&self, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        self.answer(self.runtime.spawn(work)).await
    }

    /// Runs a search like `run` does and stops the one before it. An app cannot stop a call it no
    /// longer waits for, so typing would leave a search running for every letter.
    pub(crate) async fn run_search<T, F>(&self, slug: String, work: F) -> Result<T, CoreError>
    where
        T: Send + 'static,
        F: Future<Output = anyhow::Result<T>> + Send + 'static,
    {
        let task = self.runtime.spawn(work);
        let running = (slug, task.abort_handle());
        let before = self
            .searching
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(running);
        if let Some((_, before)) = before {
            before.abort();
        }
        self.answer(task).await
    }

    async fn answer<T>(&self, task: JoinHandle<anyhow::Result<T>>) -> Result<T, CoreError> {
        answered(task).await
    }
}

/// What a call that ran on the core's own runtime tells the app.
pub(crate) async fn answered<T>(task: JoinHandle<anyhow::Result<T>>) -> Result<T, CoreError> {
    match task.await {
        Ok(answer) => answer.map_err(|error| {
            log::warn!("core: a call failed: {error:#}");
            CoreError::from(error)
        }),
        Err(error) => Err(CoreError::Failed {
            message: format!("the call was cut short: {error}"),
        }),
    }
}

#[uniffi::export]
impl Sonora {
    /// Starts the core. `log_file` is where it writes its log, inside the app's caches folder, and
    /// `data_dir` an existing folder for what has to last.
    /// The providers find their own folders under the app's home, as the system sets it.
    #[uniffi::constructor]
    pub fn start(
        log_file: String,
        data_dir: String,
        listener: Arc<dyn Listener>,
    ) -> Result<Arc<Self>, CoreError> {
        logging::start(&log_file);
        // reqwest is built without a crypto provider, so a client built before this line panics.
        // A second install only means another crate got there first.
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        // A panic in a call that returns no error ends the app, and this is all that is left of it.
        std::panic::set_hook(Box::new(|info| {
            log::error!(
                "panic: {info}\n{}",
                std::backtrace::Backtrace::force_capture()
            );
        }));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .map_err(|error| CoreError::Failed {
                message: format!("cannot start the runtime: {error}"),
            })?;
        let data = std::path::Path::new(&data_dir);
        let accounts = {
            // Some providers build their clients in `new`, which needs the runtime around it.
            let _inside = runtime.enter();
            Arc::new(Accounts::new(settings::Settings::open(
                data.join("settings.json"),
            )))
        };
        let covers = Arc::new(covers::Covers::new());
        let caches = std::path::Path::new(&log_file).parent().unwrap_or(data);
        // Everything that belongs to downloads. The app keeps this folder out of backups.
        let offline = data.join("offline");
        std::fs::create_dir_all(&offline).map_err(|error| CoreError::Failed {
            message: format!("cannot make a folder: {error}"),
        })?;
        let network = Arc::new(network::Network::new());
        let sources = accounts.lyrics_sources();
        let lyricist = Arc::new(lyrics::Lyricist::new(
            sources,
            accounts.settings.clone(),
            caches,
            &offline,
            network.clone(),
        ));
        let cleaner = lyricist.clone();
        runtime.spawn(async move { cleaner.migrate().await });
        let pages = Arc::new(pages::Pages::new(caches, covers.clone()));
        let scrobbling = Arc::new(scrobbling::Scrobbling::new());
        let history = Arc::new(history::History::open(
            data.join("history.json"),
            covers.clone(),
        ));
        accounts.history.set(history.clone()).ok();
        accounts.expect_kept();
        let downloads = downloads::Downloads::open(
            runtime.handle().clone(),
            accounts.clone(),
            covers.clone(),
            lyricist.clone(),
            network.clone(),
            caches,
            &offline,
        );
        let player = player::start(
            runtime.handle(),
            accounts.clone(),
            downloads.clone(),
            history.clone(),
            keeper::Keeper::new(data.join("queue.json"), covers.clone()),
            reports::Reports::new(
                Arc::new(scrobbling::Linked {
                    scrobbling: scrobbling.clone(),
                    accounts: accounts.clone(),
                }),
                reports::Backlog::open(data.join("scrobbles.json")),
                listener.clone(),
            ),
            listener,
        );
        log::info!(
            "core: started with {} providers",
            accounts.providers().len()
        );
        Ok(Arc::new(Self {
            runtime,
            accounts,
            history,
            covers,
            pages,
            network,
            lyricist,
            downloads,
            scrobbling,
            searching: Mutex::default(),
            player,
            changes: Arc::default(),
        }))
    }

    /// Every service the app can sign in to, in the order the sign-in page lists them.
    pub fn services(&self) -> Vec<Service> {
        self.accounts.services()
    }

    /// The accounts signed in right now. Right after the start that is every kept one, marked as
    /// opening until its `restore` has returned.
    pub fn accounts(&self) -> Vec<Account> {
        self.accounts.accounts()
    }

    /// Brings back the sign-in kept for `slug`, and the queue of the last launch when it played
    /// from there. Answers nothing when no sign-in is kept, and an account marked as away when its
    /// service cannot be reached. The app calls it once for every kept account when it starts,
    /// and what is asked of an account meanwhile waits for it.
    pub async fn restore(&self, slug: String) -> Result<Option<Account>, CoreError> {
        // The queue shows at once, and its songs load when the account is back.
        if self.accounts.is_opening(&slug) {
            self.player.send(Command::Adopt(slug.clone()));
        }
        let accounts = self.accounts.clone();
        let restored = slug.clone();
        let account = self
            .run(async move { accounts.restore(&restored).await })
            .await?;
        if account.is_some() {
            self.player.send(Command::Adopt(slug));
        }
        Ok(account)
    }

    /// Tells `watcher` when an account comes back or is refused, and from the first call on asks
    /// for such accounts again until they are settled.
    pub fn watch_accounts(&self, watcher: Arc<dyn AccountWatcher>) {
        if self.accounts.watch(watcher) {
            let accounts = self.accounts.clone();
            self.runtime.spawn(async move {
                guard::lasting("the look after the accounts", || accounts.look_after()).await
            });
        }
    }

    /// Asks at once for every account that is not there, as when the app comes to the front.
    pub fn check_accounts(&self) {
        self.accounts.check();
        self.player.send(Command::Wake);
    }

    /// Signs in to `slug`. It returns once the provider has a session or gave up, and asks for
    /// whatever it needs on the way through `prompts`. The app shows the account from then on, so one
    /// that was not on show before stops the music as `show_account` does.
    pub async fn sign_in(
        &self,
        slug: String,
        request: SignInRequest,
        prompts: Arc<dyn SignInPrompts>,
    ) -> Result<Account, CoreError> {
        let (accounts, pages, covers) = (
            self.accounts.clone(),
            self.pages.clone(),
            self.covers.clone(),
        );
        let signed = slug.clone();
        let before = accounts.before(&slug);
        let account = self
            .run(async move {
                let account = accounts.sign_in(&signed, request, prompts).await?;
                // What the pages kept may be another account's.
                pages.forget(&signed);
                covers.open(&signed);
                Ok(account)
            })
            .await?;
        self.welcome(&slug, before);
        self.player.send(Command::Adopt(slug));
        Ok(account)
    }

    /// Answers the prompt the sign-in of `slug` waits on.
    pub fn answer_sign_in(&self, slug: String, input: String) {
        self.accounts.answer(&slug, input);
    }

    /// Gives up the sign-in of `slug` that is under way, which then fails as cancelled.
    pub fn cancel_sign_in(&self, slug: String) {
        self.accounts.abandon(&slug);
    }

    /// Signs out of `slug`. When the pages showed it, nothing goes on playing.
    pub fn sign_out(&self, slug: String) {
        self.player.send(Command::Forget(slug.clone()));
        self.see_off(&slug);
        self.history.leave(&slug);
        // A search that went on would leave what it finds for the next account.
        let searching = |(owner, _): &mut (String, AbortHandle)| *owner == slug;
        let search = self
            .searching
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take_if(searching);
        if let Some((_, search)) = search {
            search.abort();
        }
        // Whatever reads for the account ends up nowhere once it is gone, so the pages go after it.
        self.accounts.sign_out(&slug);
        self.pages.forget(&slug);
        self.covers.forget(&slug);
    }

    /// Plays `track_ids` of `provider` starting at `index` and queues the rest. The ids are ones
    /// the core handed out in a listing.
    ///
    /// Like every call that stands for a tap on the player, it answers at once with what the tap
    /// will lead to. The player's own word follows through the listener with the same `tap` or a
    /// later one, and counts for more.
    pub fn play(
        &self,
        provider: String,
        track_ids: Vec<String>,
        index: u32,
        origin: Option<Origin>,
    ) -> Playback {
        let tracks = self.accounts.pooled(&provider, &track_ids);
        let index = collections::found_at(&track_ids, &tracks, index as usize);
        let more = origin.clone().filter(|origin| {
            origin.kind == OriginKind::Playlist
                && tracks.get(index).is_some_and(|track| track.playable)
                && self.accounts.is_partial(&provider, &origin.id)
        });
        let held = more.is_some().then(|| tracks.clone());
        let playback = self.player.tap(Command::Play {
            slug: provider.clone(),
            tracks,
            index,
            origin,
        });
        if let (Some(origin), Some(held)) = (more, held) {
            self.complete(provider, origin, held);
        }
        playback
    }

    /// Plays a whole collection from the song it opens with, which is a random one when shuffle
    /// is on. `shuffled` turns shuffle on first.
    pub fn play_all(
        &self,
        provider: String,
        track_ids: Vec<String>,
        shuffled: bool,
        origin: Option<Origin>,
    ) -> Playback {
        let tracks = self.accounts.pooled(&provider, &track_ids);
        self.player.tap(Command::PlayAny {
            slug: provider,
            tracks,
            origin,
            shuffled,
            opener: None,
        })
    }

    pub fn toggle_play(&self) -> Playback {
        self.player.tap(Command::Toggle)
    }

    pub fn pause(&self) -> Playback {
        self.player.tap(Command::Pause)
    }

    pub fn resume(&self) -> Playback {
        self.player.tap(Command::Resume)
    }

    pub fn next(&self) -> Playback {
        self.player.tap(Command::Next)
    }

    /// Starts the track over when it is more than a few seconds in, and steps back otherwise.
    pub fn previous(&self) -> Playback {
        self.player.tap(Command::Previous)
    }

    /// Steps back to the track before, as a swipe across the cover does.
    pub fn step_back(&self) -> Playback {
        self.player.tap(Command::StepBack)
    }

    pub fn seek(&self, position_ms: u64) {
        self.player
            .send(Command::Seek(Duration::from_millis(position_ms)));
    }

    pub fn set_shuffle(&self, on: bool) -> Playback {
        self.player.tap(Command::Shuffle(on))
    }

    pub fn set_repeat(&self, repeat: Repeat) -> Playback {
        self.player.tap(Command::Repeat(repeat))
    }

    /// Plays the song `uid` of the queue page now, whether it is still to come or already played.
    pub fn jump(&self, uid: String) -> Playback {
        self.player.tap(Command::Jump(uid))
    }

    pub fn remove_queued(&self, uid: String) {
        self.player.send(Command::Remove(uid));
    }

    /// Turns the similar tracks that follow the queue on or off.
    pub fn set_autoplay(&self, on: bool) -> Playback {
        self.player.tap(Command::Autoplay(on))
    }

    /// Moves the upcoming song at `from` to the gap before the one at `gap`, as a drag does.
    pub fn move_upcoming(&self, from: u32, gap: u32) {
        self.player.send(Command::Move(from as usize, gap as usize));
    }

    pub fn clear_upcoming(&self) {
        self.player.send(Command::ClearUpcoming);
    }

    /// Puts back the songs that the notice with this `undo` said were taken out of the queue.
    pub fn undo_queue(&self, undo: u64) {
        self.player.send(Command::PutBack(undo));
    }

    /// Says that the notice with this `undo` is gone, so the next song that is removed gets one of
    /// its own.
    pub fn settle_queue(&self, undo: u64) {
        self.player.send(Command::Settled(undo));
    }

    /// Stops the music in `minutes`.
    pub fn sleep_after(&self, minutes: u32) -> Playback {
        let after = Duration::from_secs(u64::from(minutes) * 60);
        self.player.tap(Command::Sleep(Some(Sleep::After(after))))
    }

    /// Stops the music once the playing track is over.
    pub fn sleep_at_end_of_track(&self) -> Playback {
        self.player.tap(Command::Sleep(Some(Sleep::EndOfTrack)))
    }

    pub fn cancel_sleep(&self) -> Playback {
        self.player.tap(Command::Sleep(None))
    }

    /// What plays now, as last reported.
    pub fn playback(&self) -> Playback {
        self.player.playback()
    }
}
