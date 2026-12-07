mod media;
mod voiced;

pub(super) use media::offline;

use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;

use music::connect::{Collection, Start};
use music::{Encoding, Offer, PlaybackConfig, PlaybackEvents, PlaybackFactory, Player, Quality};

use super::connect;
use super::session::Session;
use voiced::Voiced;

/// Initial interval for adaptive Spotify download pacing.
pub(crate) const DOWNLOAD_GAP: Duration = Duration::from_secs(2);
/// Spotify's Vorbis levels, best first.
pub(crate) const QUALITIES: &[Offer] = &[VORBIS_HIGH, VORBIS_NORMAL, VORBIS_LOW];

pub(super) const VORBIS_LOW: Offer = vorbis(Quality::Low, 96);
pub(super) const VORBIS_NORMAL: Offer = vorbis(Quality::Normal, 160);
pub(super) const VORBIS_HIGH: Offer = vorbis(Quality::High, 320);

const fn vorbis(quality: Quality, kbps: u32) -> Offer {
    Offer {
        quality,
        encoding: Encoding::Vorbis { kbps },
        up_to: false,
    }
}

/// Chooses Sonora audio playback or the paired Soloist player.
pub struct Factory {
    session: Session,
    /// The runtime Connect commands to Soloist run on, which outlives every Soloist thread.
    runtime: Option<tokio::runtime::Handle>,
}

impl Factory {
    /// Builds the factory. Called on the I/O runtime, which Connect starts for Soloist reuse.
    pub fn new(session: Session) -> Self {
        Self {
            session,
            runtime: tokio::runtime::Handle::try_current().ok(),
        }
    }

    fn soloist(&self) -> bool {
        soloist::ready_for(self.session.username())
    }

    fn audio(&self, shelf: Option<music::vault::Shelf>) -> media::Audio {
        media::Audio {
            shelf,
            session: Some(self.session.clone()),
        }
    }
}

impl PlaybackFactory for Factory {
    fn start(&self, config: PlaybackConfig) -> (Box<dyn Player>, Box<dyn PlaybackEvents>) {
        if self.soloist() {
            let bridge = Arc::new(Bridge {
                session: self.session.clone(),
                runtime: self.runtime.clone(),
            });
            let songs = soloist::start(self.session.username(), &config, bridge);
            // the DJ's voice is no song Soloist can take, so Sonora's engine speaks it
            let voice = engine::start(self.audio(None), config);
            return Voiced::pair(songs, voice, self.session.clone());
        }
        let shelf = config.vault.as_ref().map(|vault| vault.shelf("spotify"));
        engine::start(self.audio(shelf), config)
    }

    fn qualities(&self) -> Option<&'static [Offer]> {
        self.soloist().then_some(soloist::QUALITIES)
    }

    fn downloads(&self) -> bool {
        !self.soloist()
    }
}

/// Starts Soloist inside an album or playlist through this account's Connect session.
struct Bridge {
    session: Session,
    runtime: Option<tokio::runtime::Handle>,
}

impl Bridge {
    /// Runs a Connect request on the I/O runtime the session's connections live on.
    fn spawn(
        &self,
        request: impl Future<Output = anyhow::Result<()>> + Send + 'static,
    ) -> BoxFuture<'static, anyhow::Result<()>> {
        match &self.runtime {
            Some(runtime) => {
                let task = runtime.spawn(request);
                Box::pin(async move { task.await? })
            }
            None => Box::pin(request),
        }
    }
}

impl soloist::Bridge for Bridge {
    fn start(&self, device: String, start: Start) -> BoxFuture<'static, anyhow::Result<()>> {
        let session = self.session.clone();
        self.spawn(async move { connect::start_on(&session, &device, &start).await })
    }

    fn requeue(
        &self,
        device: String,
        previous: Vec<soloist::Queued>,
        next: Vec<soloist::Queued>,
    ) -> BoxFuture<'static, anyhow::Result<()>> {
        let session = self.session.clone();
        let wire = |entries: Vec<soloist::Queued>| -> Vec<_> {
            entries
                .into_iter()
                .map(|entry| (entry.uri, entry.uid, entry.by_hand))
                .collect()
        };
        let (previous, next) = (wire(previous), wire(next));
        self.spawn(async move { connect::requeue_on(&session, &device, &previous, &next).await })
    }

    fn collection(&self, uri: &str) -> Option<Collection> {
        connect::collection(uri)
    }
}
