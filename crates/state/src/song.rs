use std::collections::HashMap;
use std::sync::Arc;

use gpui::{App, Context, Entity, EventEmitter, Task};
use music::{AlbumDetail, ArtistProfile, Track, TrackId};
use tokio::task::AbortHandle;

use crate::catalog::SongPage;
use crate::{Io, LyricsState, Session, SessionEvent, Shelf, Sonora, join};

/// Signals a change to the song page itself.
pub struct SongPageChanged;

pub struct SongDetail {
    id: Option<TrackId>,
    page: Option<Arc<SongPage>>,
    loading: bool,
    error: Option<String>,
    session: Entity<Session>,
    io: Io,
    task: Option<Task<()>>,
    request: Option<AbortHandle>,
    lyrics_task: Option<Task<()>>,
}

impl EventEmitter<SongPageChanged> for SongDetail {}

impl SongDetail {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn => {
                if let Some(id) = this.id.clone().filter(|id| !id.is_local()) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
            SessionEvent::SignedOut => {
                this.clear();
                Self::page_changed(cx);
            }
            SessionEvent::Reconnected | SessionEvent::WentOffline => {}
            SessionEvent::LocalChanged => {
                if let Some(id) = this.id.clone().filter(TrackId::is_local) {
                    this.clear();
                    this.open(&id, cx);
                }
            }
        })
        .detach();
        Self {
            id: None,
            page: None,
            loading: false,
            error: None,
            session,
            io,
            task: None,
            request: None,
            lyrics_task: None,
        }
    }

    pub fn id(&self) -> Option<&TrackId> {
        self.id.as_ref()
    }

    pub fn track(&self) -> Option<&Track> {
        self.page.as_ref().map(|page| &page.track)
    }
    /// Everyone the provider credits on the open song. Empty while it loads and when the
    /// provider credits nobody beyond the track's artists.
    pub fn credits(&self) -> &[music::Credit] {
        self.page
            .as_ref()
            .map(|page| page.credits.as_slice())
            .unwrap_or_default()
    }
    pub fn album(&self) -> Option<&AlbumDetail> {
        self.page.as_ref()?.album.as_deref()
    }
    pub fn artist(&self) -> Option<&ArtistProfile> {
        self.page.as_ref()?.artist.as_deref()
    }
    pub fn portraits(&self) -> &HashMap<String, String> {
        self.page
            .as_ref()
            .map(|page| &page.portraits)
            .unwrap_or_else(|| empty_portraits())
    }
    pub fn playcount(&self) -> Option<u64> {
        self.page.as_ref().and_then(|page| page.playcount)
    }
    pub fn is_loading(&self) -> bool {
        self.loading
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn lyrics_loading(&self) -> bool {
        self.lyrics_task.is_some()
    }

    /// Finds the open song's lyrics on demand. Leaving or clearing the page cancels the request.
    pub fn load_lyrics(
        &mut self,
        done: impl FnOnce(Result<music::Lyrics, LyricsState>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let sonora = Sonora::global(cx);
        if self.lyrics_loading() || !sonora.settings.read(cx).lyrics_enabled() {
            return;
        }
        let (Some(id), Some(track)) = (self.id(), self.track()) else {
            return;
        };
        let lookup = sonora.lyrics.read(cx).for_song(id, track, cx);
        self.lyrics_task = Some(cx.spawn(async move |this, cx| {
            let result = lookup.await;
            this.update(cx, |this, cx| {
                this.lyrics_task = None;
                if Sonora::global(cx).settings.read(cx).lyrics_enabled() {
                    done(result, cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn cancel_lyrics(&mut self, cx: &mut Context<Self>) {
        if self.lyrics_task.take().is_some() {
            cx.notify();
        }
    }

    pub fn open(&mut self, id: &TrackId, cx: &mut Context<Self>) {
        if self.id.as_ref() == Some(id) && (self.loading || self.page.is_some()) {
            return;
        }
        self.clear();
        self.id = Some(id.clone());
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of_track(id)) else {
            Self::page_changed(cx);
            return;
        };
        if let Some(page) = catalog.peek_song(&id.to_string()) {
            self.page = Some(page);
            Self::page_changed(cx);
            return;
        }
        self.load(id.clone(), false, cx);
    }

    /// Drops the page and fetches it again from the provider, past the catalog cache, so it
    /// shows its loading state until the new one lands.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else {
            return;
        };
        self.clear();
        self.id = Some(id.clone());
        self.load(id, true, cx);
    }

    /// Fetches the song page. A `fresh` load drops the cached page first, so the provider is
    /// asked again.
    fn load(&mut self, id: TrackId, fresh: bool, cx: &mut Context<Self>) {
        let Some(catalog) = self.session.read(cx).catalog(Shelf::of_track(&id)) else {
            Self::page_changed(cx);
            return;
        };

        self.loading = true;
        Self::page_changed(cx);
        let request = self.io.spawn({
            let id = id.clone();
            async move {
                if fresh {
                    catalog.invalidate_song(&id.to_string()).await;
                }
                catalog.song(&id.to_string()).await
            }
        });
        self.request = Some(request.abort_handle());
        self.task = Some(cx.spawn(async move |this, cx| {
            let loaded = join(request).await;
            this.update(cx, |this, cx| {
                if this.id.as_ref() != Some(&id) {
                    return;
                }
                this.loading = false;
                this.request = None;
                match crate::settled(loaded, cx) {
                    Ok(page) => this.page = Some(page),
                    Err(reason) => this.error = Some(reason),
                }
                Self::page_changed(cx);
            })
            .ok();
        }));
    }

    fn page_changed(cx: &mut Context<Self>) {
        cx.emit(SongPageChanged);
        cx.notify();
    }

    fn clear(&mut self) {
        self.task = None;
        self.lyrics_task = None;
        if let Some(request) = self.request.take() {
            request.abort();
        }
        self.id = None;
        self.page = None;
        self.loading = false;
        self.error = None;
    }
}

fn empty_portraits() -> &'static HashMap<String, String> {
    static EMPTY: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    EMPTY.get_or_init(HashMap::new)
}
