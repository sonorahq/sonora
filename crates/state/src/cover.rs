use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Entity, Task};
use music::{CoverSize, ItemId, MusicApi};

use crate::{Io, Network, Playback, Session, SessionEvent, Shelf, join};

/// How many albums' artwork is remembered. Past this an album's art is only loaded again when
/// one of its tracks plays.
const KEPT_ALBUMS: usize = 256;
/// How many times an album's optional art is asked for again after a failed load.
const RETRIES: u8 = 2;
/// How long to wait before asking again for art that failed.
const RETRY: Duration = Duration::from_secs(5);

/// The artwork of one album: the large cover, and the full-resolution one when the provider
/// serves something bigger.
#[derive(Clone)]
struct Art {
    large: String,
    full: Option<String>,
}

/// The large and full-resolution artwork of the shown track, for the surfaces that draw it
/// bigger than a list thumbnail. It follows the track's own art whenever the provider can size
/// it up, so tracks of one album that carry their own art each show it.
pub struct Cover {
    session: Entity<Session>,
    playback: Entity<Playback>,
    album: Option<ItemId>,
    thumbnail: Option<Arc<str>>,
    large: Option<String>,
    full: Option<String>,
    cache: HashMap<ItemId, Art>,
    /// How many times the optional art of an album failed to load, so retries stay bounded.
    attempts: HashMap<ItemId, u8>,
    io: Io,
    task: Option<Task<()>>,
}

impl Cover {
    pub fn new(
        session: Entity<Session>,
        playback: Entity<Playback>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedOut => this.forget(cx),
            SessionEvent::Reconnected => this.reconnect(cx),
            SessionEvent::SignedIn | SessionEvent::WentOffline | SessionEvent::LocalChanged => {}
        })
        .detach();

        Self {
            session,
            playback,
            album: None,
            thumbnail: None,
            large: None,
            full: None,
            cache: HashMap::new(),
            attempts: HashMap::new(),
            io,
            task: None,
        }
    }

    pub fn large(&self) -> Option<&str> {
        self.large.as_deref()
    }

    /// Returns the large artwork only when it belongs to `album`.
    pub fn large_for(&self, album: &ItemId) -> Option<&str> {
        self.large
            .as_deref()
            .filter(|_| self.album.as_ref() == Some(album))
    }

    /// The full-resolution artwork for a cover that fills the screen, only when it belongs to
    /// `album` and the provider serves something bigger than the large one.
    pub fn full_for(&self, album: &ItemId) -> Option<&str> {
        self.full
            .as_deref()
            .filter(|_| self.album.as_ref() == Some(album))
    }

    /// The album's own large artwork, once it has loaded, for a drawn cover that may animate
    /// where the track's own cover is a still. None until it lands or for another album.
    pub fn album_large_for(&self, album: &ItemId) -> Option<&str> {
        (self.album.as_ref() == Some(album))
            .then(|| self.cache.get(album))
            .flatten()
            .map(|art| art.large.as_str())
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.album = None;
        self.thumbnail = None;
        self.large = None;
        self.full = None;
        self.cache.clear();
        self.attempts.clear();
        cx.notify();
    }

    /// Follows the shown track. Both covers come straight from the track's thumbnail when the
    /// provider can size it up, and the album's art is loaded only when it cannot. A provider
    /// that can name a cover's original also has its album's art loaded, even when the track's
    /// thumbnail sizes up, since only the album's own art may animate. A load already running
    /// for the same album is kept rather than started again.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let (album, thumbnail) = match self.playback.read(cx).shown_track(cx) {
            Some(track) => (track.album_id, track.cover),
            None => (None, None),
        };
        if album == self.album && thumbnail == self.thumbnail {
            return;
        }
        let client = album.as_ref().and_then(|id| self.client(id, cx));
        let derive = |size| client.as_ref()?.cover_at(thumbnail.as_deref()?, size);
        let (large, full) = (derive(CoverSize::Large), derive(CoverSize::Full));
        let album_art = client.as_ref().is_some_and(|client| {
            thumbnail
                .as_deref()
                .and_then(|cover| client.cover_original(cover))
                .is_some()
        });
        self.thumbnail = thumbnail;
        if album != self.album {
            self.task = None;
            self.album = album.clone();
            if let Some(id) = &album {
                self.attempts.remove(id);
            }
        }

        let cached = album.as_ref().and_then(|id| self.cache.get(id)).cloned();
        self.large = large.or_else(|| cached.as_ref().map(|art| art.large.clone()));
        self.full = full.or_else(|| cached.and_then(|art| art.full));
        cx.notify();

        let Some(id) = album else {
            return;
        };
        let missing = album_art && !self.cache.contains_key(&id);
        if (self.large.is_some() && !missing) || self.task.is_some() {
            return;
        }
        self.load(id, cx);
    }

    fn load(&mut self, id: ItemId, cx: &mut Context<Self>) {
        let Some(client) = self.client(&id, cx) else {
            return;
        };

        let io = self.io.clone();
        let wanted = id.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let found = join(io.spawn(async move {
                let large = client.album(wanted.as_str()).await?.album.cover_large;
                let full = large
                    .as_deref()
                    .and_then(|cover| client.cover_at(cover, CoverSize::Full));
                anyhow::Ok(large.map(|large| Art { large, full }))
            }))
            .await;

            this.update(cx, |this, cx| {
                this.task = None;
                match found {
                    Ok(art) => {
                        this.attempts.remove(&id);
                        Network::reached(cx);
                        let Some(art) = art else {
                            return;
                        };
                        if this.cache.len() >= KEPT_ALBUMS && !this.cache.contains_key(&id) {
                            let evicted = this.cache.keys().next().cloned();
                            if let Some(evicted) = evicted {
                                this.cache.remove(&evicted);
                            }
                        }
                        this.cache.insert(id.clone(), art.clone());
                        if this.album.as_ref() == Some(&id) {
                            if this.large.is_none() {
                                this.large = Some(art.large);
                                let kept = this.full.take();
                                this.full = art.full.or(kept);
                            }
                            // The album's own art is the animated fallback even when the
                            // track's cover sized up, so redraw to pick it up.
                            cx.notify();
                        }
                    }
                    Err(error) => {
                        // Optional art, so a failure is not evidence the whole app is offline.
                        log::warn!("cover: cannot load {id}: {error:#}");
                        let tried = this.attempts.entry(id.clone()).or_insert(0);
                        *tried = tried.saturating_add(1);
                        if *tried <= RETRIES {
                            this.task = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(RETRY).await;
                                this.update(cx, |this, cx| this.retry(&id, cx)).ok();
                            }));
                        }
                    }
                }
            })
            .ok();
        }));
    }

    /// Tries the shown album's missing art again, once one of the bounded retries is due.
    fn retry(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        self.task = None;
        if self.album.as_ref() != Some(id) || self.cache.contains_key(id) {
            return;
        }
        let Some(thumbnail) = self.thumbnail.as_deref() else {
            return;
        };
        let Some(client) = self.client(id, cx) else {
            return;
        };
        let needed = self.large.is_none() || client.cover_original(thumbnail).is_some();
        if !needed {
            return;
        }
        self.load(id.clone(), cx);
    }

    /// Gives the shown album's missing art a fresh try when the network comes back, cancelling
    /// a retry that was waiting for its timer.
    fn reconnect(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.album.clone() else {
            return;
        };
        if self.cache.contains_key(&id) {
            return;
        }
        self.attempts.remove(&id);
        self.task = None;
        self.retry(&id, cx);
    }

    /// The client that serves album `id`: the local library for a music folder album, the
    /// signed-in provider otherwise.
    fn client(&self, id: &ItemId, cx: &Context<Self>) -> Option<Arc<dyn MusicApi>> {
        self.session.read(cx).client_of(Shelf::of(id))
    }
}
