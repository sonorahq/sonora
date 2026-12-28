use std::sync::{Arc, Mutex as SyncMutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use tokio::sync::{
    OnceCell,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    watch,
};

use music::connect::Command;

use spotiffi::auth::OAuth;

use spotiffi::access_point::AudioKeys;

/// How long songs ask for their key before playing after Spotify refused one asked for behind a
/// head file, so the next refusal fails the load and the app can say so and retry.
const HEAD_PAUSE: Duration = Duration::from_secs(60);

/// An OAuth-authenticated Spotify account shared by API and playback consumers.
#[derive(Clone)]
pub struct Session(Arc<Inner>);

/// Account state, service discovery and the optional native audio connection.
struct Inner {
    api: Arc<spotiffi::Session>,
    audio_keys: AudioKeys,
    device_id: String,
    session_id: String,
    connection_id: RwLock<Arc<str>>,
    display_name: OnceCell<String>,
    rootlist_revision: SyncMutex<Option<Bytes>>,
    /// When Spotify last refused a key asked for behind a head file.
    heads_refused: SyncMutex<Option<Instant>>,
    /// Whether the account is in a Jam, as Spotify last said. A lost Dealer connection leaves it
    /// as it was, since Soloist plays the Jam on through one.
    jam: watch::Sender<bool>,
    /// Where the running Soloist takes the controls of a Jam it plays.
    jam_controls: SyncMutex<Option<UnboundedSender<Command>>>,
}

impl Session {
    pub(super) fn new(oauth: Arc<OAuth>, device_id: String) -> Self {
        let api = Arc::new(spotiffi::Session::new(oauth));
        Self(Arc::new(Inner {
            audio_keys: AudioKeys::new(api.clone(), device_id.clone()),
            api,
            device_id,
            session_id: format!("{:032x}", fastrand::u128(..)),
            connection_id: RwLock::default(),
            display_name: OnceCell::new(),
            rootlist_revision: SyncMutex::default(),
            heads_refused: SyncMutex::default(),
            jam: watch::Sender::new(false),
            jam_controls: SyncMutex::default(),
        }))
    }

    /// Whether the account is in a Jam, as Spotify last said.
    pub(super) fn in_jam(&self) -> bool {
        *self.0.jam.borrow()
    }

    pub(super) fn set_in_jam(&self, joined: bool) {
        self.0.jam.send_replace(joined);
    }

    /// Follows [`Self::in_jam`] as Jams begin and end.
    pub(super) fn follow_jam(&self) -> watch::Receiver<bool> {
        self.0.jam.subscribe()
    }

    /// Takes over the controls of a Jam from any Soloist that had them before.
    pub(super) fn take_jam_controls(&self) -> UnboundedReceiver<Command> {
        let (controls, taken) = unbounded_channel();
        *self
            .0
            .jam_controls
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(controls);
        taken
    }

    /// Hands a control to the Soloist that plays the Jam here.
    pub(super) fn control_jam(&self, command: Command) {
        let controls = self
            .0
            .jam_controls
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if controls
            .as_ref()
            .is_none_or(|controls| controls.send(command).is_err())
        {
            log::warn!("connect: no soloist takes the jam's controls");
        }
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

    pub(super) fn api(&self) -> &Arc<spotiffi::Session> {
        &self.0.api
    }
}
