use std::collections::HashMap;
use std::future::Future;
use std::mem::DropGuard;
use std::ops::Range;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Context, Entity, Task};
use logic::lyrics::{match_recording, merge_matches, track_by_isrc};
use music::features::PagedSearch;
use music::{LyricMatch, LyricsSearchSource, MatchKey, Throttled, Track, TrackId};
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsSearchAccess {
    Allowed,
    Disabled,
    Offline,
}

/// The request failure the search page can explain to the listener.
#[derive(Clone, Copy)]
pub enum LyricsSearchError {
    RateLimited,
    RequestFailed,
}

/// The response to the most recently submitted phrase.
pub enum LyricsSearchState {
    Idle,
    Loading,
    Results(Vec<LyricSearchRow>),
    Failed(LyricsSearchError),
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
    Failed(LyricsSearchError),
}

/// Dropping the current job aborts the Tokio request as well as its GPUI continuation.
struct SearchTask {
    _abort: DropGuard<AbortHandle, fn(AbortHandle)>,
    _task: Task<()>,
}

/// Explicit lyric searches and the playback resolutions kept for the rows they returned.
pub struct LyricsSearch {
    sources: Vec<Arc<dyn LyricsSearchSource>>,
    session: Entity<Session>,
    settings: Entity<AppSettings>,
    mode: SearchMode,
    access: LyricsSearchAccess,
    state: LyricsSearchState,
    resolutions: HashMap<MatchKey, LyricResolution>,
    generation: u64,
    task: Option<SearchTask>,
}

impl LyricsSearch {
    pub(crate) fn new(
        sources: Vec<Arc<dyn LyricsSearchSource>>,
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
                // a lookup started under the previous folders could start one of their files
                if this
                    .resolutions
                    .values()
                    .any(|resolution| matches!(resolution, LyricResolution::Resolving))
                {
                    this.cancel();
                }
                // the new files may hold what was unavailable, and the old ones may be gone
                this.resolutions.retain(|_, resolution| {
                    matches!(resolution, LyricResolution::Available(track)
                        if !track.id.as_ref().is_some_and(TrackId::is_local))
                });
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
        let prefs = settings.read(cx);
        let access = search_access(prefs.offline_mode(), prefs.lyrics_search_online());
        Self {
            sources,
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

    /// Returns the selected search mode.
    pub fn mode(&self) -> SearchMode {
        self.mode
    }

    /// Changes mode and clears the previous lyrics results.
    pub fn set_mode(&mut self, mode: SearchMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            self.clear(cx);
            cx.notify();
        }
    }

    /// Returns whether a submitted phrase may be sent.
    pub fn access(&self) -> LyricsSearchAccess {
        self.access
    }

    /// Returns the state of the most recently submitted lyrics search.
    pub fn state(&self) -> &LyricsSearchState {
        &self.state
    }

    /// Returns the playback resolution for this recording.
    pub fn resolution(&self, key: &MatchKey) -> &LyricResolution {
        self.resolutions
            .get(key)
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
        let sources = self.sources.clone();
        self.run(
            async move {
                let answers =
                    futures::future::join_all(sources.iter().map(|source| source.search(&query)))
                        .await;
                // one source failing still shows what the others found
                let mut found = Vec::new();
                let mut failure = None;
                for (source, answer) in sources.iter().zip(answers) {
                    match answer {
                        Ok(hits) => found.push(hits),
                        Err(err) => {
                            log::warn!("lyrics search: {} failed: {err:#}", source.name());
                            failure.get_or_insert(err);
                        }
                    }
                }
                // a failure says more than another source finding nothing
                if found.iter().all(Vec::is_empty)
                    && let Some(err) = failure
                {
                    return Err(err);
                }
                Ok(merge_matches(&query, found)
                    .into_iter()
                    .map(|(recording, highlight)| LyricSearchRow {
                        recording,
                        highlight,
                    })
                    .collect())
            },
            |this, result, _| {
                this.state = match result {
                    Ok(rows) => LyricsSearchState::Results(rows),
                    Err(error) => LyricsSearchState::Failed(error),
                };
            },
            cx,
        );
        cx.notify();
    }

    /// Plays the selected recording if it can be resolved. A later selection supersedes one
    /// still waiting on the catalogue.
    pub fn play(&mut self, key: &MatchKey, cx: &mut Context<Self>) {
        if self.current_access(cx) != LyricsSearchAccess::Allowed
            || matches!(self.resolution(key), LyricResolution::Resolving)
        {
            return;
        }
        let LyricsSearchState::Results(rows) = &self.state else {
            return;
        };
        let Some(row) = rows.iter().find(|row| row.recording.key == *key) else {
            return;
        };
        let recording = row.recording.clone();
        self.cancel();

        let session = self.session.read(cx);
        let library = Sonora::global(cx).library.read(cx);
        let client = session.browsing_client();
        let local = session.local_client();
        let paged = session
            .features_of(Shelf::Streaming)
            .get::<dyn PagedSearch>();
        let local_only = session.primary_shelf() == Shelf::Local;
        let streaming = !local_only && client.is_some();
        let local_ready = library.stocked(Shelf::Local)
            && !library.loading(Shelf::Local, LibraryPart::Tracks)
            && !library.part_failed(Shelf::Local, LibraryPart::Tracks);
        let hidden = library.hidden_local_tracks().clone();
        let present = |track: &Track| present(track, library, local.is_some(), streaming);
        match self.resolution(key) {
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
        let known = recording
            .isrc
            .as_ref()
            .and_then(|isrc| track_by_isrc(isrc, tracks).cloned());
        if let Some(track) = known {
            self.resolved(recording.key.clone(), Ok(Some(track)), cx);
            cx.notify();
            return;
        }

        self.resolutions
            .insert(key.clone(), LyricResolution::Resolving);
        let key = key.clone();
        self.run(
            async move {
                // Deleted files stay in the scan until it runs again, and one of them must not
                // win over a copy that is still there.
                let deleted =
                    move |track: &Track| track.id.as_ref().is_some_and(|id| hidden.contains(id));
                // Local search wants the whole text inside one field, so "title artist" finds
                // nothing there: a local-only run compares every scanned file instead.
                if local_only {
                    let Some(local) = local else {
                        return Ok(None);
                    };
                    let mut tracks = local.all_tracks().await?;
                    tracks.retain(|track| !deleted(track));
                    return Ok(match_recording(&recording, &tracks).cloned());
                }
                // While the local shelf is loading, its client already holds the full scan.
                if !local_ready
                    && let Some(isrc) = &recording.isrc
                    && let Some(local) = local
                    && let Ok(tracks) = local
                        .all_tracks()
                        .await
                        .inspect_err(|err| log::warn!("lyrics search: {err:#}"))
                    && let Some(track) =
                        track_by_isrc(isrc, tracks.iter().filter(|track| !deleted(track)))
                {
                    return Ok(Some(track.clone()));
                }
                let Some(client) = client else {
                    return Ok(None);
                };
                let query = format!("{} {}", recording.title, recording.artist);
                let tracks = client.search(&query).await?;
                if let Some(track) = match_recording(&recording, &tracks) {
                    return Ok(Some(track.clone()));
                }
                // some catalogues, Jellyfin's among them, match the text against titles alone,
                // so title and artist together find nothing there
                if let Some(search) = paged {
                    let mut tracks = Vec::new();
                    let mut pages = search.search_tracks(&recording.title).await?;
                    while let Some(page) = pages.recv().await {
                        tracks.extend(page?.items);
                    }
                    return Ok(match_recording(&recording, &tracks).cloned());
                }
                let tracks = client.search(&recording.title).await?;
                Ok(match_recording(&recording, &tracks).cloned())
            },
            move |this, result, cx| this.resolved(key, result, cx),
            cx,
        );
        cx.notify();
    }

    fn current_access(&self, cx: &App) -> LyricsSearchAccess {
        let settings = self.settings.read(cx);
        search_access(settings.offline_mode(), settings.lyrics_search_online())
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
        apply: impl FnOnce(&mut Self, Result<T, LyricsSearchError>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        let request = Io::global(cx).spawn(work);
        let abort: DropGuard<_, fn(_)> =
            DropGuard::new(request.abort_handle(), |handle: AbortHandle| handle.abort());
        let task = cx.spawn(async move |this, cx| {
            let result = join(request).await.map_err(search_failed);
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

    fn resolved(
        &mut self,
        key: MatchKey,
        found: Result<Option<Track>, LyricsSearchError>,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let library = Sonora::global(cx).library.read(cx);
        let result = match found {
            Ok(Some(track))
                if present(
                    &track,
                    library,
                    session.local_client().is_some(),
                    session.primary_shelf() == Shelf::Streaming
                        && session.browsing_client().is_some(),
                ) =>
            {
                Self::start(&track, cx);
                LyricResolution::Available(Box::new(track))
            }
            Ok(_) => LyricResolution::Unavailable,
            Err(error) => LyricResolution::Failed(error),
        };
        self.resolutions.insert(key, result);
    }

    fn start(track: &Track, cx: &mut Context<Self>) {
        let playback = Sonora::global(cx).playback.clone();
        playback.update(cx, |playback, cx| {
            playback.start(vec![track.clone()], 0, None, cx)
        });
    }
}

/// Internet access for lyrics depends on the network and privacy settings.
fn search_access(offline_mode: bool, enabled: bool) -> LyricsSearchAccess {
    match (offline_mode, enabled) {
        (true, _) => LyricsSearchAccess::Offline,
        (false, true) => LyricsSearchAccess::Allowed,
        (false, false) => LyricsSearchAccess::Disabled,
    }
}

/// Keeps transport details in the log and exposes a localizable failure to the view.
fn search_failed(err: anyhow::Error) -> LyricsSearchError {
    log::warn!("lyrics search: {err:#}");
    if err.is::<Throttled>()
        || err.chain().any(|cause| {
            cause
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(reqwest::StatusCode::TOO_MANY_REQUESTS)
        })
    {
        LyricsSearchError::RateLimited
    } else {
        LyricsSearchError::RequestFailed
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_search_access_is_independent_of_the_catalogue() {
        assert_eq!(search_access(true, true), LyricsSearchAccess::Offline);
        // A run using only the local library can still be online.
        assert_eq!(search_access(false, true), LyricsSearchAccess::Allowed);
        assert_eq!(search_access(false, false), LyricsSearchAccess::Disabled);
    }
}
