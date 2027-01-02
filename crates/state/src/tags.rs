use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{App, Context, Entity, SharedString, Task};
use music::features::{CoverChange, TagEditing};
use music::{ScanDepth, Track, TrackId, TrackTags};

use crate::{AppSettings, Io, Library, Outcome, Session, Shelf, Target, Toasts, join};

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
    saving: bool,
    task: Option<Task<()>>,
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
            saving: false,
            task: None,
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

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.task = None;
        self.track = None;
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
        self.saving = false;
        cx.notify();

        let io = self.io.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let read =
                join(io.spawn(async move { editor?.track_tags(&id.to_string()).await })).await;

            this.update(cx, |this, cx| {
                this.state = match read {
                    Ok(tags) => TagState::Ready(Box::new(tags)),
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

    pub fn save(&mut self, tags: TrackTags, cx: &mut Context<Self>) {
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
        let keep_dates = self.settings.read(cx).keep_tag_dates();
        let library = self.library.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let written = join(io.spawn(async move {
                editor?
                    .set_track_tags(&id.to_string(), tags, CoverChange::Keep, keep_dates)
                    .await
            }))
            .await;

            this.update(cx, |this, cx| {
                this.saving = false;
                match written {
                    Ok(()) => {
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
