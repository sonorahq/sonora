use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as SyncMutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::sync::OnceCell;

use spotifyapis::auth::OAuth;

use spotifyapis::access_point::AudioKeys;

/// How long songs ask for their key before playing after Spotify refused one asked for behind a
/// head file, so the next refusal fails the load and the app can say so and retry.
const HEAD_PAUSE: Duration = Duration::from_secs(60);

/// An OAuth-authenticated Spotify account shared by API and playback consumers.
#[derive(Clone)]
pub struct Session(Arc<Inner>);

/// What the DJ sets loaded so far say about their tracks.
#[derive(Default)]
struct DjSets {
    openers: HashSet<String>,
    speech: HashMap<String, DjSpeech>,
    /// The spoken links said before each song of every set loaded, by the song's id.
    lead_ins: HashMap<String, Vec<music::Track>>,
}

/// One of the DJ's spoken links: its audio and how Spotify reports it.
#[derive(Clone)]
pub(crate) struct DjSpeech {
    pub(crate) media: Bytes,
    pub(crate) report: DjReport,
}

/// The reporting fields Spotify expects on a stream event for a spoken link.
#[derive(Clone, Default)]
pub(crate) struct DjReport {
    pub(crate) provider: String,
    pub(crate) decision_id: String,
    pub(crate) sequence_provider_id: String,
}

/// Account state, service discovery and the optional native audio connection.
struct Inner {
    api: Arc<spotifyapis::Session>,
    audio_keys: AudioKeys,
    device_id: String,
    session_id: String,
    connection_id: RwLock<Arc<str>>,
    display_name: OnceCell<String>,
    rootlist_revision: SyncMutex<Option<Bytes>>,
    /// When Spotify last refused a key asked for behind a head file.
    heads_refused: SyncMutex<Option<Instant>>,
    /// What the DJ sets loaded so far say about their tracks. A queue can still hold an older
    /// set, so a new one adds to it.
    dj: SyncMutex<DjSets>,
}

impl Session {
    pub(super) fn new(oauth: Arc<OAuth>, device_id: String) -> Self {
        let api = Arc::new(spotifyapis::Session::new(oauth));
        Self(Arc::new(Inner {
            audio_keys: AudioKeys::new(api.clone(), device_id.clone()),
            api,
            device_id,
            session_id: format!("{:032x}", fastrand::u128(..)),
            connection_id: RwLock::default(),
            display_name: OnceCell::new(),
            rootlist_revision: SyncMutex::default(),
            heads_refused: SyncMutex::default(),
            dj: SyncMutex::default(),
        }))
    }

    pub(super) fn audio_keys(&self) -> &AudioKeys {
        &self.0.audio_keys
    }

    /// Whether songs may start from their head file, which they do unless Spotify refused a key
    /// behind one within the last [`HEAD_PAUSE`].
    pub(super) fn heads_allowed(&self) -> bool {
        self.0
            .heads_refused
            .lock()
            .ok()
            .and_then(|refused| *refused)
            .is_none_or(|at| at.elapsed() > HEAD_PAUSE)
    }

    /// Records that Spotify refused a key asked for behind a head file.
    pub(super) fn refuse_heads(&self) {
        if let Ok(mut refused) = self.0.heads_refused.lock() {
            *refused = Some(Instant::now());
        }
    }

    /// Records the revision of the complete playlist library, if every page agreed on it.
    pub(super) fn remember_rootlist_revision(&self, revision: Option<Bytes>) {
        *self
            .0
            .rootlist_revision
            .lock()
            .expect("Spotify root-list lock poisoned") =
            revision.filter(|revision| !revision.is_empty());
    }

    pub(super) fn has_rootlist_revision(&self, revision: &[u8]) -> bool {
        self.0
            .rootlist_revision
            .lock()
            .expect("Spotify root-list lock poisoned")
            .as_deref()
            == Some(revision)
    }

    /// Keeps what a DJ set just loaded says: the tracks that open its sections, the media id of
    /// each spoken link by the id it plays under, and the links said before each of its songs.
    pub(super) fn remember_dj(
        &self,
        fresh: bool,
        openers: HashSet<String>,
        speech: HashMap<String, DjSpeech>,
        lead_ins: HashMap<String, Vec<music::Track>>,
    ) {
        let mut sets = self.dj();
        if fresh {
            sets.openers.clear();
        }
        sets.openers.extend(openers);
        sets.speech.extend(speech);
        sets.lead_ins.extend(lead_ins);
    }

    /// The spoken links a DJ set loaded says before the song `id`.
    pub(super) fn dj_lead_in(&self, id: &str) -> Vec<music::Track> {
        self.dj().lead_ins.get(id).cloned().unwrap_or_default()
    }

    /// Whether the track `id` opens a section of a DJ set.
    pub(super) fn opens_dj_section(&self, id: &str) -> bool {
        self.dj().openers.contains(id)
    }

    /// The media id of the DJ's spoken link `id`, or `None` for any other track.
    pub(super) fn dj_speech(&self, id: &str) -> Option<Bytes> {
        self.dj().speech.get(id).map(|speech| speech.media.clone())
    }

    /// How Spotify reports the stream of the DJ's spoken link `id`.
    pub(super) fn dj_report(&self, id: &str) -> Option<DjReport> {
        self.dj().speech.get(id).map(|speech| speech.report.clone())
    }

    fn dj(&self) -> std::sync::MutexGuard<'_, DjSets> {
        self.0.dj.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The canonical username returned by Spotify Accounts at sign-in.
    pub(super) fn username(&self) -> &str {
        self.api().username()
    }

    /// Reuses the account's sign-in name when rendering its playlist cards.
    pub(super) fn display_name(&self) -> Option<&str> {
        self.0.display_name.get().map(String::as_str)
    }

    pub(super) fn remember_display_name(&self, name: &str) {
        if name != self.username() && self.display_name().is_none() {
            let _ = self.0.display_name.set(name.to_owned());
        }
    }

    pub(super) fn device_id(&self) -> &str {
        &self.0.device_id
    }

    pub(super) fn session_id(&self) -> &str {
        &self.0.session_id
    }

    /// Takes a Dealer ID snapshot without holding its lock during a request.
    pub(super) fn connection_id(&self) -> Arc<str> {
        self.0
            .connection_id
            .read()
            .expect("Spotify Dealer identity lock poisoned")
            .clone()
    }

    pub(super) fn set_connection_id(&self, id: &str) {
        *self
            .0
            .connection_id
            .write()
            .expect("Spotify Dealer identity lock poisoned") = id.into();
    }

    pub(super) fn api(&self) -> &Arc<spotifyapis::Session> {
        &self.0.api
    }
}
