use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{App, Context, Entity, SharedString, Task};
use music::features::{CoverChange, TagEditing};
use music::{ScanDepth, Track, TrackId, TrackTags};

use crate::{
    AppSettings, CoverEdit, Io, Library, LyricsState, Outcome, Session, Shelf, Sonora, Target,
    Toasts, join,
};

pub enum TagState {
    Loading,
    Ready(Box<TrackTags>),
    Failed(String),
}

pub struct Tags {
    session: Entity<Session>,
    library: Entity<Library>,
    settings: Entity<AppSettings>,
    io: Io,
    track: Option<Track>,
    state: TagState,
    cover: Option<String>,
    saving: bool,
    task: Option<Task<()>>,
    fetching_lyrics: Option<Task<()>>,
}

impl Tags {
    pub fn new(
        session: Entity<Session>,
        library: Entity<Library>,
        settings: Entity<AppSettings>,
        io: Io,
        _cx: &mut Context<Self>,
    ) -> Self {
        Self {
            session,
            library,
            settings,
            io,
            track: None,
            state: TagState::Loading,
            cover: None,
            saving: false,
            task: None,
            fetching_lyrics: None,
        }
    }

    pub fn track(&self) -> Option<&Track> {
        self.track.as_ref()
    }

    pub fn state(&self) -> &TagState {
        &self.state
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn lyrics_loading(&self) -> bool {
        self.fetching_lyrics.is_some()
    }

    /// The picture embedded in the open track's file, or `None` when it has none of its own.
    pub fn cover(&self) -> Option<&str> {
        self.cover.as_deref()
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.fetching_lyrics = None;
        self.track = None;
        self.cover = None;
        self.saving = false;
        cx.notify();
    }

    pub fn open(&mut self, track: Track, cx: &mut Context<Self>) {
        let Some(id) = track.id.clone() else {
            return;
        };
        let Some(editor) = self.editor(&id, cx) else {
            return;
        };

        self.track = Some(track);
        self.state = TagState::Loading;
        self.cover = None;
        self.saving = false;
        self.fetching_lyrics = None;
        cx.notify();

        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let read = join(io.spawn(async move {
                let editor = editor?;
                let id = id.to_string();
                let tags = editor.track_tags(&id).await?;
                let cover = editor.track_cover(&id).await.unwrap_or_else(|error| {
                    log::warn!("tags: cannot read the cover: {error:#}");
                    None
                });
                Ok((tags, cover))
            }))
            .await;

            this.update(cx, |this, cx| {
                this.state = match read {
                    Ok((tags, cover)) => {
                        this.cover = cover;
                        TagState::Ready(Box::new(tags))
                    }
                    Err(error) => {
                        log::warn!("tags: cannot read the tags: {error:#}");
                        TagState::Failed(format!("{error:#}"))
                    }
                };
                cx.notify();
            })
            .ok();
        }));
    }

    /// Looks up the track's lyrics and hands them to `done`.
    pub fn fetch_lyrics(
        &mut self,
        done: impl FnOnce(Result<music::Lyrics, LyricsState>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.fetching_lyrics.is_some() {
            return;
        }
        let Some(track) = self.track.clone() else {
            return;
        };
        let Some(id) = track.id.clone() else {
            return;
        };
        let lookup = Sonora::global(cx).lyrics.read(cx).for_song(&id, &track, cx);
        self.fetching_lyrics = Some(cx.spawn(async move |this, cx| {
            let result = lookup.await;
            this.update(cx, |this, cx| {
                this.fetching_lyrics = None;
                done(result, cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn save(&mut self, tags: TrackTags, cover: CoverEdit, cx: &mut Context<Self>) {
        let Some(id) = self.track.as_ref().and_then(|track| track.id.clone()) else {
            return;
        };
        let Some(editor) = self.editor(&id, cx) else {
            return;
        };
        if self.saving {
            return;
        }

        self.saving = true;
        cx.notify();

        let io = self.io.clone();
        let name = tags.title.clone();
        let target = Some(Target::Song(SharedString::from(id.to_string())));
        let has_local_folder = !self.session.read(cx).local_paths().is_empty();
        let provider = self.session.read(cx).local_provider();
        let path = id.local().map(|path| path.to_path_buf());
        let keep_dates = self.settings.read(cx).keep_tag_dates();
        let library = self.library.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let written = join(io.spawn(async move {
                let editor = editor?;
                let cover = match cover {
                    CoverEdit::Keep => CoverChange::Keep,
                    CoverEdit::Replace(path) => {
                        let image = tokio::fs::read(&path)
                            .await
                            .with_context(|| format!("cannot read {}", path.display()))?;
                        CoverChange::Replace(image)
                    }
                    CoverEdit::Remove => CoverChange::Remove,
                };
                editor
                    .set_track_tags(&id.to_string(), tags, cover, keep_dates)
                    .await?;
                // The file is read back so the queue and the player swap in its new tags at
                // once instead of waiting for the rescan, which never comes for a file outside
                // the library.
                let fresh = match path {
                    Some(path) => {
                        tokio::task::spawn_blocking(move || provider.track_from_path(&path))
                            .await
                            .ok()
                            .flatten()
                    }
                    None => None,
                };
                Ok(fresh)
            }))
            .await;

            this.update(cx, |this, cx| {
                this.saving = false;
                match written {
                    Ok(fresh) => {
                        if let Some(fresh) = fresh {
                            this.session
                                .update(cx, |session, cx| session.note_local_track(fresh, cx));
                        }
                        this.track = None;
                        if has_local_folder {
                            library.update(cx, |library, cx| {
                                library.rescan_local(ScanDepth::Quick, cx)
                            });
                        }
                        Toasts::linked(Outcome::Done, "toast-tags-saved", name, target, cx);
                    }
                    Err(error) => {
                        log::warn!("tags: cannot save the tags: {error:#}");
                        Toasts::show(Outcome::Failed, "toast-tags-failed", cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The tag editor of the provider holding `id`. `None` means that shelf has no provider,
    /// and an error that its provider cannot edit tags.
    fn editor(&self, id: &TrackId, cx: &App) -> Option<Result<Arc<dyn TagEditing>>> {
        let session = self.session.read(cx);
        let shelf = Shelf::of_track(id);
        session.client_of(shelf)?;
        Some(
            session
                .features_of(shelf)
                .get::<dyn TagEditing>()
                .context("this provider cannot edit tags"),
        )
    }
}
