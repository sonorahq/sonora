mod accent;
mod account;
mod ahead;
mod ai_filter;
mod artist;
mod artist_songs;
mod autostart;
mod challenge;
mod comments;
mod contributors;
mod control;
mod cover;
mod detail;
mod devices;
mod discord;
mod downloads;
mod drm;
mod equalizer;
mod folder;
mod friends;
mod gallery;
mod genre;
mod history;
mod home;
mod library;
mod links;
mod listening;
mod logging;
mod lyrics;
mod mosaic;
mod network;
mod on_air;
mod outputs;
mod panels;
mod people;
mod pins;
mod playback;
mod playback_status;
mod portraits;
mod potoken;
mod profile;
mod queue;
mod radio_stations;
mod recent;
mod releases;
mod remote;
mod reposts;
mod requirements;
mod scan;
mod scrobble;
mod search;
mod seeking;
mod session;
mod settings;
mod signal;
mod soloist;
mod song;
mod song_finder;
mod sponsorblock;
mod tags;
mod tally;
mod toast;
pub mod translate;
mod updates;
mod usage;
mod vault;
mod wake;
mod window_shape;

pub use self::account::{Account, AccountSync, FriendNews, SigningIn};
pub use ::account::{
    Echo, Friend, Glance, Heard as FriendSong, Person, Song as PlayedSong, song_ref,
};
pub use ahead::{Ahead, Spot};
pub use ai_filter::AiFilter;
pub use archive::equalizer::{DeviceRule, RuleDevice, Sound};
pub use archive::stations::{Keeper, Listed};
pub use artist::{ArtistDetail, ArtistDetailEvent};
pub use artist_songs::ArtistSongs;
pub use autostart::Autostart;
pub use comments::{Comments, CommentsState};
pub use contributors::{Contributor, Contributors};
pub use control::Control;
pub use cover::Cover;
pub use detail::{Detail, DetailEvent};
pub use devices::{DeviceNote, DevicePlace, DeviceRow, Devices, member_account};
pub use discord::song_page as discord_song_page;
pub use downloads::{Active, Downloads, DownloadsChanged, Pending, Remaining, downloaded};
pub use drm::{CdmState, Drm};
pub use equalizer::Equalizer;
pub use folder::FolderShuffle;
pub use friends::{Friends, FriendsState};
pub use gallery::{GALLERY, Gallery, Showing};
pub use genre::{BrowsePage, GenreDetails, Genres};
pub use history::{History, HistoryState};
pub use home::Home;
pub use library::{Addition, CoverEdit, Leaving, Library, LibraryEvent, cover_problem};
pub use links::{Links, Opened};
pub use listening::Listening;
pub use logging::log_file;
pub use logic::downloads::{Progress, Subject};
pub use logic::library::{LibraryPart, LibraryState, Problem, Ready, Shelf};
pub use logic::live::ListenMode;
pub use logic::lyrics::found::LyricsState;
pub use logic::lyrics::sources::{LYRICS_SOURCES, RomanizationScripts};
pub use logic::origin::{Origin, Whence};
pub use logic::outline::{Filed, Folder, Outline};
pub use logic::overload::OutputLevel;
pub use logic::pages::{Collection, Header, Peek, Reorder};
pub use logic::playback::{Sleep, VOLUME_STEP};
pub use logic::releases::{
    NewRelease, ReleaseGroup, ReleaseKind, ReleasePeriod, groups as release_groups,
};
pub use logic::search::{AlbumHit, ArtistHit, Hit, Kind, PlaylistHit, hit_name};
pub use logic::session::Failure;
pub use logic::signal::{Change, Equalizing, FLOAT_BITS, SignalPath};
pub use lyrics::Lyrics;
pub use music::connect::{Elsewhere, Repeat, Shuffle};
pub use network::{Network, Reconnected};
pub use outputs::Outputs;
pub use panels::{Item, Panels, Slot, Variant};
pub use people::People;
pub use pins::{PinSort, Pins, pinned_item, pinned_track, station_pin};
pub use playback::{PinOrigin, Playback, PlaybackState, PositionTick, ScrubTick, Unreachable};
pub use playback_status::PlaybackStatus;
pub use portraits::Portraits;
pub use profile::{Followed, Profile};
pub use queue::{
    Queue, QueueKind, QueuePlacement, QueuePosition, QueueSections, QueueSlot, QueueView,
    RemoteQueuePick, Resume, Stub,
};
pub use radio_stations::RadioStations;
pub use recent::Recent;
pub use releases::{Releases, ReleasesState};
pub use remote::{Remote, attach as attach_remote};
pub use reposts::Reposts;
pub use requirements::{Requirement, Requirements};
pub use rooms::room::{CODE_LENGTH as SESSION_CODE_LENGTH, Held, Room};
pub use rooms::wire::Member as RoomMember;
pub use scan::Scan;
pub use scrobble::{ScrobbleRow, ScrobbleState, Scrobbling};
pub use search::{Picked, Search};
pub use seeking::{Place, Scrub};
pub use session::{ProviderInfo, Session, SessionEvent, SessionState, Source};
pub use settings::{
    AccountIcon, AppSettings, ConnectName, DiscordBadge, DiscordDisplay, DiscordName, FilterValue,
    FullscreenControlsAutohide, PageWidth, PlayerBarIsland, PlayerBarLayout, Reloaded, SYSTEM_FONT,
    SeekBarStyle, SideTab, ThemeFamily, ThemeOffer, ThemeVariant, TranslationKeyState,
    VisualizerScreens, equalizer_profile_label, mini_player_placement, remember_mini_player,
    remember_window, window_placement,
};
pub use signal::{Following, Signal};
pub use soloist::{Soloist, SoloistProblem, SoloistState, SoloistStep, SoloistSwitched};
pub use song::{SongDetail, SongPageChanged};
pub use song_finder::{SongFinder, SongFound};
pub use sponsorblock::SponsorBlock;
pub use tags::{TagState, Tags};
pub use tally::Tally;
pub use toast::{Outcome, Target, Toast, ToastAction, Toasts};
pub use updates::{
    Channel, Release, UpdateState, Updates, commit, stages_updates, start_staged, updates_itself,
    version,
};
pub use usage::Usage;
pub use vault::CACHE_GB_RANGE;
pub use wake::Wake;
pub use window_shape::{apply_window_rounding, install_rounded_window_hook};

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use music::{LyricsProvider, MusicProvider};
use tokio::runtime::Runtime;
use tokio::task::JoinHandle;

/// The shared runtime for network and blocking work in state.
#[derive(Clone)]
pub struct Io {
    runtime: Arc<Runtime>,
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    heap_trim: tokio::sync::watch::Sender<()>,
}

impl Global for Io {}

/// Worker threads for the tokio runtime. The work here is network calls and the json they
/// answer with, never a long computation, so the default of one worker per core buys nothing
/// and costs a stack and an allocator arena each.
const WORKERS: usize = 4;
/// The ceiling on blocking threads, which is where the sqlite reads, the artwork disk cache and
/// DNS lookups go. The artwork cache sits behind one lock, so threads past a handful only queue
/// on it while each holds a stack and an allocator arena. The default is 512.
const BLOCKING: usize = 8;
/// How long an idle blocking thread lingers before it exits. A burst of cover reads should not
/// leave its threads parked for the default ten seconds.
const LINGER: Duration = Duration::from_secs(2);
/// How long the work that frees much can go quiet before its pages are returned to the kernel.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const TRIM_QUIET: Duration = Duration::from_secs(2);

impl Io {
    pub fn new() -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKERS)
            .max_blocking_threads(BLOCKING)
            .thread_keep_alive(LINGER)
            .thread_name("sonora-io")
            .enable_all()
            .build()?;

        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        let heap_trim = {
            let (requests, receiver) = tokio::sync::watch::channel(());
            drop(runtime.spawn(trim_when_quiet(receiver)));
            requests
        };
        Ok(Self {
            runtime: Arc::new(runtime),
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            heap_trim,
        })
    }

    pub fn global(cx: &App) -> Self {
        cx.global::<Self>().clone()
    }

    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }

    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(future)
    }

    /// Loads on tokio and applies the result on the entity's thread. The caller retains the task.
    pub fn load<E: 'static, T: Send + 'static>(
        &self,
        work: impl Future<Output = Result<T>> + Send + 'static,
        apply: impl FnOnce(&mut E, Result<T>, &mut Context<E>) + 'static,
        cx: &mut Context<E>,
    ) -> Task<()> {
        let io = self.clone();
        cx.spawn(async move |this, cx| {
            let loaded = join(io.spawn(work)).await;
            this.update(cx, |this, cx| apply(this, loaded, cx)).ok();
        })
    }

    pub fn spawn_blocking<F, R>(&self, func: F) -> JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        self.runtime.spawn_blocking(func)
    }

    /// Schedules a single glibc heap trim for when requests stop arriving. Call it where much was
    /// just freed, such as after library work or on leaving a page.
    pub fn trim_heap_after_burst(&self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        self.heap_trim.send_replace(());
    }
}

pub(crate) async fn join<T>(handle: JoinHandle<Result<T>>) -> Result<T> {
    handle.await?
}

/// Waits for the requests to go quiet before taking the allocator lock on a blocking thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
async fn trim_when_quiet(mut requests: tokio::sync::watch::Receiver<()>) {
    while requests.changed().await.is_ok() {
        loop {
            match tokio::time::timeout(TRIM_QUIET, requests.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => return,
                Err(_) => break,
            }
        }
        tokio::task::spawn_blocking(trim_heap).await.ok();
    }
}

/// Returns free glibc heap pages to the kernel. Call it off the main thread, since it locks the
/// heap while it walks it.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn trim_heap() {
    unsafe {
        libc::malloc_trim(0);
    }
}

/// Flattens a failed call's reason and tells `Network` about it, so one screen's failure puts
/// the whole app offline rather than only its own page.
pub(crate) fn blamed(error: &anyhow::Error, cx: &mut gpui::App) -> String {
    let reason = format!("{error:#}");
    Network::failed(&reason, cx);
    reason
}

/// Tells `Network` about a failure a caller only logs. An outage is then noticed at the first
/// call that runs into it, rather than the first one that happens to put its reason on a page.
pub(crate) fn noted(error: &anyhow::Error, cx: &mut gpui::App) {
    Network::failed(&format!("{error:#}"), cx);
}

/// Reports a network call's outcome to `Network` and turns its failure into the reason a screen
/// stores. A success is what puts the app back online the moment one load gets through.
pub(crate) fn settled<T>(result: Result<T>, cx: &mut gpui::App) -> std::result::Result<T, String> {
    match result {
        Ok(value) => {
            Network::reached(cx);
            Ok(value)
        }
        Err(error) => Err(blamed(&error, cx)),
    }
}

pub struct Sonora {
    /// The listener's own account with Sonora, whichever provider is signed in.
    pub account: Entity<Account>,
    pub session: Entity<Session>,
    /// Reads the page of the link the pointer rests on before it is pressed.
    pub ahead: Entity<Ahead>,
    pub control: Entity<Control>,
    /// The comments on the song playing, for the right sidebar's Comments panel.
    pub comments: Entity<Comments>,
    pub cover: Entity<Cover>,
    pub devices: Entity<Devices>,
    pub downloads: Entity<Downloads>,
    pub drm: Entity<Drm>,
    pub soloist: Entity<Soloist>,
    pub equalizer: Entity<Equalizer>,
    pub library: Entity<Library>,
    pub links: Entity<Links>,
    pub listening: Entity<Listening>,
    /// The friends of the listener's Sonora account, for the right sidebar's Friends panel.
    pub friends: Entity<Friends>,
    pub song_finder: Entity<SongFinder>,
    pub history: Entity<History>,
    pub lyrics: Entity<Lyrics>,
    pub network: Entity<Network>,
    pub outputs: Entity<Outputs>,
    pub pins: Entity<Pins>,
    pub playback: Entity<Playback>,
    pub portraits: Entity<Portraits>,
    pub sponsorblock: Entity<SponsorBlock>,
    /// Takes songs marked as made by AI out of the queue. Nothing reads it; it is held so that
    /// it keeps watching the queue.
    pub ai_filter: Entity<AiFilter>,
    /// Mixes recommendations into the queue while smart shuffle is on. Nothing reads it; it is
    /// held so that it keeps watching the queue.
    /// The window that mints YouTube's proof-of-origin token. Nothing reads it; it is held so
    /// that it keeps ticking.
    pub potoken: Entity<potoken::PoToken>,
    /// The window where the listener passes a provider's anti-bot check. Nothing reads it; it is
    /// held so that it keeps watching.
    pub challenges: Entity<challenge::Challenges>,
    pub queue: Entity<Queue>,
    /// The internet radio stations of the Radio page.
    pub radio_stations: Entity<RadioStations>,
    /// The new releases of the followed artists.
    pub releases: Entity<Releases>,
    /// The tracks the listener reposted to their followers.
    pub reposts: Entity<Reposts>,
    pub requirements: Entity<Requirements>,
    pub scan: Entity<Scan>,
    pub scrobbling: Entity<Scrobbling>,
    pub settings: Entity<AppSettings>,
    pub signal: Entity<Signal>,
    pub updates: Entity<Updates>,
    pub usage: Entity<Usage>,
    pub wake: Entity<Wake>,
    pub autostart: Entity<Autostart>,
}

impl Global for Sonora {}

impl Sonora {
    pub fn global(cx: &App) -> &Self {
        cx.global()
    }
}

pub fn init(
    cx: &mut App,
    io: Io,
    database: storage::Database,
    providers: Vec<Arc<dyn MusicProvider>>,
    local_provider: Arc<dyn MusicProvider>,
    lyrics_providers: Vec<Arc<dyn LyricsProvider>>,
) {
    cx.set_global(io.clone());
    let settings = cx.new(|cx| {
        let mut settings = AppSettings::load(database.clone());
        settings.watch_files(cx);
        accent::watch(cx);
        settings.load_translation_keys(cx);
        settings.report_broken(cx);
        settings.save_state_on_quit(cx);
        settings
    });
    let session =
        cx.new(|cx| Session::new(providers, local_provider, settings.clone(), io.clone(), cx));
    let network = cx.new(|cx| Network::new(session.clone(), settings.clone(), io.clone(), cx));
    // A run that started without a network never signed out, so the account it kept is tried
    // again the moment there is one.
    session.update(cx, |_, cx| {
        cx.subscribe(&network, |this, _, _: &Reconnected, cx| {
            this.restore_if_offline(cx)
        })
        .detach();
    });
    // A toast can carry an Undo that acts on the account it was shown for, so no such toast
    // outlives it. A plain one stays, since the sign-out can be what it explains.
    cx.subscribe(&session, |_, event, cx| {
        if let SessionEvent::SignedOut = event {
            Toasts::clear_account(cx);
        }
    })
    .detach();
    let cache = storage::Cache::standard();
    let library = cx.new(|cx| Library::new(session.clone(), io.clone(), cache, cx));
    let queue = cx.new(|cx| Queue::new(session.clone(), settings.clone(), cx));
    // Playback starts no engine until a provider is up, so the saved device is handed over
    // before any stream opens.
    let equalizer = cx.new(|cx| Equalizer::new(settings.clone(), cx));
    let playback = cx.new(|cx| {
        Playback::new(
            session.clone(),
            queue.clone(),
            settings.clone(),
            &equalizer,
            cx,
        )
    });
    let outputs = cx.new(|cx| Outputs::new(settings.clone(), playback.clone(), cx));
    let sponsorblock = cx.new(|cx| {
        sponsorblock::SponsorBlock::new(
            playback.clone(),
            session.clone(),
            settings.clone(),
            &network,
            cx,
        )
    });
    let ai_filter = cx.new(|cx| {
        AiFilter::new(
            playback.clone(),
            queue.clone(),
            session.clone(),
            settings.clone(),
            &network,
            cx,
        )
    });
    let downloads = cx.new(|cx| {
        Downloads::new(
            session.clone(),
            playback.clone(),
            &library,
            &network,
            database.clone(),
            io.clone(),
            cx,
        )
    });
    equalizer.update(cx, |equalizer, cx| {
        equalizer.follow(&playback, &outputs, cx)
    });
    let history = cx.new(|cx| {
        History::new(
            session.clone(),
            playback.clone(),
            database.clone(),
            io.clone(),
            cx,
        )
    });
    let releases = cx.new(|cx| Releases::new(session.clone(), &library, io.clone(), cx));
    let scan = cx.new(|cx| Scan::new(session.clone(), cx));
    let scrobbling = cx.new(|cx| {
        Scrobbling::new(
            playback.clone(),
            session.clone(),
            settings.clone(),
            &library,
            &network,
            database.clone(),
            cx,
        )
    });
    history.update(cx, |history, cx| history.follow(&scrobbling, cx));
    let account = cx.new(|cx| {
        Account::new(
            history.clone(),
            playback.clone(),
            queue.clone(),
            library.clone(),
            &scrobbling,
            &network,
            cx,
        )
    });
    account.update(cx, |account, cx| account.follow_settings(&settings, cx));
    let lyrics = cx.new(|cx| {
        Lyrics::new(
            playback.clone(),
            queue.clone(),
            session.clone(),
            settings.clone(),
            account.clone(),
            lyrics_providers,
            cx,
        )
    });
    let cover = cx.new(|cx| Cover::new(session.clone(), playback.clone(), io.clone(), cx));
    let portraits = cx.new(|cx| Portraits::new(session.clone(), io.clone(), cx));
    let reposts = cx.new(|cx| Reposts::new(session.clone(), io.clone(), cx));
    let comments = cx.new(|cx| {
        Comments::new(
            playback.clone(),
            session.clone(),
            reposts.clone(),
            io.clone(),
            cx,
        )
    });
    let drm = cx.new(|cx| Drm::new(session.clone(), io.clone(), cx));
    let soloist = cx.new(|cx| Soloist::new(session.clone(), io.clone(), cx));
    let updates = cx.new(|cx| Updates::new(settings.clone(), io.clone(), cx));
    let requirements = cx.new(|cx| {
        Requirements::new(
            settings.clone(),
            session.clone(),
            outputs.clone(),
            io.clone(),
            cx,
        )
    });
    let radio_stations =
        cx.new(|cx| RadioStations::new(session.clone(), database.clone(), io.clone(), cx));
    let usage = cx.new(|cx| Usage::new(session.clone(), database, io.clone(), cx));
    let pins = cx.new(|cx| Pins::new(settings.clone(), library.clone(), session.clone(), cx));
    let potoken = potoken::attach(cx);
    let challenges = challenge::attach(cx);
    let signal = cx.new(|cx| Signal::new(playback.clone(), outputs.clone(), equalizer.clone(), cx));
    let wake = cx.new(|cx| Wake::new(settings.clone(), playback.clone(), io.clone(), cx));
    let autostart = cx.new(|cx| Autostart::new(settings.clone(), io.clone(), cx));
    let devices = cx.new(|cx| {
        Devices::new(
            playback.clone(),
            queue.clone(),
            library.clone(),
            settings.clone(),
            session.clone(),
            account.clone(),
            cx,
        )
    });
    playback.update(cx, |playback, cx| playback.follow(&devices, &network, cx));
    let listening = cx.new(|cx| {
        Listening::new(
            playback.clone(),
            queue.clone(),
            session.clone(),
            account.clone(),
            devices.clone(),
            settings.clone(),
            cx,
        )
    });
    let song_finder = cx.new(|cx| SongFinder::new(session.clone(), io.clone(), cx));
    let friends = cx.new(|cx| {
        Friends::new(
            account.clone(),
            listening.clone(),
            song_finder.clone(),
            &network,
            io.clone(),
            cx,
        )
    });
    // Soloist is the account's device on this computer while it plays, so the app only observes
    // the others then, and the track moves to whichever engine plays now.
    cx.subscribe(&soloist, {
        let playback = playback.clone();
        let devices = devices.clone();
        move |_, _: &SoloistSwitched, cx| {
            devices.update(cx, |devices, cx| devices.apply(cx));
            playback.update(cx, |playback, cx| playback.switch_engine(cx));
        }
    })
    .detach();
    let links = cx.new(|cx| Links::new(session.clone(), devices.clone(), settings.clone(), cx));
    let ahead = cx.new(|cx| Ahead::new(session.clone(), library.clone(), cx));
    let control = cx.new(|cx| Control::new(session.clone(), playback.clone(), library.clone(), cx));
    discord::attach(
        playback.clone(),
        settings.clone(),
        session.clone(),
        cover.clone(),
        portraits.clone(),
        devices.clone(),
        cx,
    );

    cx.set_global(Sonora {
        account,
        ahead,
        sponsorblock,
        ai_filter,
        session,
        control,
        comments,
        reposts,
        cover,
        devices,
        downloads,
        drm,
        soloist,
        equalizer,
        friends,
        song_finder,
        library,
        links,
        listening,
        history,
        lyrics,
        network,
        outputs,
        pins,
        playback,
        portraits,
        potoken,
        challenges,
        queue,
        radio_stations,
        releases,
        requirements,
        scan,
        scrobbling,
        settings,
        signal,
        updates,
        usage,
        wake,
        autostart,
    });
    ui::ClipboardCopy::observe(
        |cx| {
            let links = Sonora::global(cx).links.clone();
            links.update(cx, |links, _| links.supersede_copy());
        },
        cx,
    );
}
