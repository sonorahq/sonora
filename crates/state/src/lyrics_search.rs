use std::collections::HashMap;
use std::future::Future;
use std::mem::DropGuard;
use std::ops::Range;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Context, Entity, Task};
use logic::lyrics::{match_recording, track_by_isrc};
use music::{Isrc, LyricMatch, LyricsSearchSource, Track};
use tokio::task::AbortHandle;

use crate::{AppSettings, Io, Library, LibraryPart, Session, SessionEvent, Shelf, Sonora, join};

/// Whether the search page takes a catalogue query or a submitted piece of a lyric.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SearchMode {
    #[default]
    Catalog,
    Lyrics,
}

/// The privacy or offline state that controls whether a phrase can be sent.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LyricsSearchAccess {
    Allowed,
    Disabled,
    Offline,
}

/// The response to the most recently submitted phrase.
pub enum LyricsSearchState {
    Idle,
    Loading,
    Results(Vec<LyricSearchRow>),
    Failed,
}

/// A recording and the part of its original excerpt verified against the submitted phrase.
pub struct LyricSearchRow {
    pub recording: LyricMatch,
    pub highlight: Option<Range<usize>>,
}

/// The outcome of trying to find a result in the listener's catalogue.
pub enum LyricResolution {
    Unresolved,
    Resolving,
    Available(Box<Track>),
    Unavailable,
    Failed,
}

/// Dropping the current job aborts the Tokio request as well as its GPUI continuation.
struct SearchTask {
    _abort: DropGuard<AbortHandle, fn(AbortHandle)>,
    _task: Task<()>,
}

/// Explicit lyric searches and the playback resolutions kept for the rows they returned.
pub struct LyricsSearch {
    source: Arc<dyn LyricsSearchSource>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    mode: SearchMode,
    access: LyricsSearchAccess,
    state: LyricsSearchState,
    resolutions: HashMap<Isrc, LyricResolution>,
    generation: u64,
    task: Option<SearchTask>,
}

impl LyricsSearch {
    pub(crate) fn new(
        source: Arc<dyn LyricsSearchSource>,
        session: Entity<Session>,
        settings: Entity<AppSettings>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| match event {
            SessionEvent::SignedIn | SessionEvent::SignedOut | SessionEvent::WentOffline => {
                this.clear(cx);
                cx.notify();
            }
            SessionEvent::LocalChanged => {
                if this
                    .resolutions
                    .values()
                    .any(|r| matches!(r, LyricResolution::Resolving))
                {
                    this.cancel();
                }
                this.resolutions.clear();
                cx.notify();
            }
            SessionEvent::Reconnected => {}
        })
        .detach();
        cx.observe(&settings, |this, _, cx| {
            if this.access != this.current_access(cx) {
                this.clear(cx);
                cx.notify();
            }
        })
        .detach();
        let access = search_access(settings.read(cx), session.read(cx));
        Self {
            source,
            session,
            settings,
            mode: SearchMode::default(),
            access,
            state: LyricsSearchState::Idle,
            resolutions: HashMap::new(),
            generation: 0,
            task: None,
        }
    }

    pub fn mode(&self) -> SearchMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: SearchMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.clear(cx);
            cx.notify();
        }
    }

    pub fn access(&self) -> LyricsSearchAccess {
        self.access
    }

    pub fn state(&self) -> &LyricsSearchState {
        &self.state
    }

    /// The source name used to find the required credit for the results.
    pub fn source_name(&self) -> &'static str {
        self.source.name()
    }

    pub fn resolution(&self, isrc: &Isrc) -> &LyricResolution {
        self.resolutions
            .get(isrc)
            .unwrap_or(&LyricResolution::Unresolved)
    }

    /// Sends a phrase only when the listener explicitly submits it and has opted in.
    pub fn submit(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.mode != SearchMode::Lyrics || self.current_access(cx) != LyricsSearchAccess::Allowed
        {
            return;
        }
        self.clear(cx);
        let query = text.trim().to_owned();
        if query.is_empty() {
            cx.notify();
            return;
        }

        self.state = LyricsSearchState::Loading;
        let source = self.source.clone();
        self.run(
            async move {
                let hits = source.search(&query).await?;
                Ok(hits
                    .into_iter()
                    .map(|recording| LyricSearchRow {
                        highlight: lyrics::excerpt_match(&recording.excerpt, &query),
                        recording,
                    })
                    .collect())
            },
            |this, result, _| {
                this.state = match result {
                    Ok(rows) => LyricsSearchState::Results(rows),
                    Err(_) => LyricsSearchState::Failed,
                };
            },
            cx,
        );
        cx.notify();
    }

    /// Plays the selected recording if it can be resolved. A later selection supersedes one
    /// still waiting on the catalogue.
    pub fn play(&mut self, isrc: &Isrc, cx: &mut Context<Self>) {
        if self.current_access(cx) != LyricsSearchAccess::Allowed
            || matches!(self.resolution(isrc), LyricResolution::Resolving)
        {
            return;
        }
        let LyricsSearchState::Results(rows) = &self.state else {
            return;
        };
        let Some(row) = rows.iter().find(|row| row.recording.isrc == *isrc) else {
            return;
        };
        let recording = row.recording.clone();
        self.cancel();

        let session = self.session.read(cx);
        let library = Sonora::global(cx).library.read(cx);
        let client = session.browsing_client();
        let local = session.local_client();
        let local_ready = library.stocked(Shelf::Local)
            && !library.loading(Shelf::Local, LibraryPart::Tracks)
            && !library.part_failed(Shelf::Local, LibraryPart::Tracks);
        let present = |track: &Track| present(track, library, local.is_some(), client.is_some());
        match self.resolution(isrc) {
            LyricResolution::Available(track) if present(track) => {
                Self::start(track, cx);
                cx.notify();
                return;
            }
            LyricResolution::Unavailable => {
                cx.notify();
                return;
            }
            _ => {}
        }

        let sonora = Sonora::global(cx);
        let tracks = sonora
            .playback
            .read(cx)
            .track()
            .into_iter()
            .chain(sonora.queue.read(cx).tracks())
            .chain(library.state(Shelf::Streaming).tracks())
            .chain(sonora.history.read(cx).tracks())
            .chain(library.state(Shelf::Local).tracks())
            .filter(|track| present(track));
        if let Some(track) = track_by_isrc(isrc, tracks).cloned() {
            self.resolved(isrc.clone(), Ok(Some(track)), cx);
            cx.notify();
            return;
        }

        self.resolutions
            .insert(isrc.clone(), LyricResolution::Resolving);
        let isrc = isrc.clone();
        self.run(
            async move {
                // While the local shelf is loading, its client already holds the full scan.
                if !local_ready
                    && let Some(local) = local
                    && let Ok(tracks) = local.all_tracks().await
                    && let Some(track) = track_by_isrc(&recording.isrc, &tracks)
                {
                    return Ok(Some(track.clone()));
                }
                let Some(client) = client else {
                    return Ok(None);
                };
                let query = format!("{} {}", recording.title, recording.artist);
                let tracks = client.search(&query).await?;
                Ok(match_recording(&recording, &tracks).cloned())
            },
            move |this, result, cx| this.resolved(isrc, result, cx),
            cx,
        );
        cx.notify();
    }

    fn current_access(&self, cx: &App) -> LyricsSearchAccess {
        search_access(self.settings.read(cx), self.session.read(cx))
    }

    fn clear(&mut self, cx: &App) {
        self.cancel();
        self.resolutions.clear();
        self.state = LyricsSearchState::Idle;
        self.access = self.current_access(cx);
    }

    /// Invalidates a reply even if the request finished just before it was aborted.
    fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.task = None;
        self.resolutions
            .retain(|_, state| !matches!(state, LyricResolution::Resolving));
    }

    fn run<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T>> + Send + 'static,
        apply: impl FnOnce(&mut Self, Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let request = Io::global(cx).spawn(work);
        let abort: DropGuard<_, fn(_)> =
            DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
        let task = cx.spawn(async move |this, cx| {
            let result = join(request).await;
            this.update(cx, |this, cx| {
                if this.generation == generation
                    && this.current_access(cx) == LyricsSearchAccess::Allowed
                {
                    this.task = None;
                    apply(this, result, cx);
                    cx.notify();
                }
            })
            .ok();
        });
        self.task = Some(SearchTask {
            _abort: abort,
            _task: task,
        });
    }

    fn resolved(&mut self, isrc: Isrc, found: Result<Option<Track>>, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let library = Sonora::global(cx).library.read(cx);
        let result = match found {
            Ok(Some(track))
                if present(
                    &track,
                    library,
                    session.local_client().is_some(),
                    session.browsing_client().is_some(),
                ) =>
            {
                Self::start(&track, cx);
                LyricResolution::Available(Box::new(track))
            }
            Ok(_) => LyricResolution::Unavailable,
            Err(_) => LyricResolution::Failed,
        };
        self.resolutions.insert(isrc, result);
    }

    fn start(track: &Track, cx: &mut Context<Self>) {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| {
            playback.start(vec![track.clone()], 0, None, cx)
        });
    }
}

fn search_access(settings: &AppSettings, session: &Session) -> LyricsSearchAccess {
    if settings.offline_mode() || session.local_only() {
        return LyricsSearchAccess::Offline;
    }
    match settings.lyrics_search_online() {
        true => LyricsSearchAccess::Allowed,
        false => LyricsSearchAccess::Disabled,
    }
}

/// Keeps cached tracks tied to a live shelf and ignores local files removed from the library.
fn present(track: &Track, library: &Library, local: bool, streaming: bool) -> bool {
    match &track.id {
        Some(id) if id.is_local() => local && !library.local_track_hidden(id),
        Some(_) => streaming,
        None => false,
    }
}
