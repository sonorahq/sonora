use gpui::{Context, Entity, Task};
use music::Chapter;
use music::features::{Chapters as ChapterSource, ShowPages};

use crate::playback::PlaybackEvent;
use crate::{Io, Playback, Session, SessionEvent, Shelf, join};

/// How far the skip buttons of an episode jump.
pub const EPISODE_JUMP: std::time::Duration = std::time::Duration::from_secs(15);
/// How many times a lookup of the chapters that failed is asked again for the same track.
const RETRIES: usize = 3;
/// How long a failed lookup waits before it is asked again.
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(15);

/// Follows the playing track and holds the chapters its provider marks in it, so the chapters
/// panel can list them and jump between them.
pub struct Chapters {
    playback: Entity<Playback>,
    session: Entity<Session>,
    /// The provider id the chapters belong to, set as soon as a lookup starts.
    track: Option<String>,
    chapters: Vec<Chapter>,
    /// The publisher's description of the playing episode.
    description: Option<String>,
    lookup: Option<Task<()>>,
    /// The track whose chapters failed to load, and how many times in a row they have.
    failures: Option<(String, usize)>,
    /// The wait before a failed lookup is asked again.
    retry: Option<Task<()>>,
}

impl Chapters {
    pub fn new(
        playback: Entity<Playback>,
        session: Entity<Session>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&playback, |this, _, cx| this.follow(cx))
            .detach();
        // a steered device moving to another episode reports through the position ticks
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| this.follow(cx)).detach();
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut) {
                this.clear();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&playback, |this, _, event, cx| {
            if matches!(event, PlaybackEvent::EndedPlayback) {
                this.clear();
                cx.notify();
            }
        })
        .detach();
        Self {
            playback,
            session,
            track: None,
            chapters: Vec::new(),
            description: None,
            lookup: None,
            failures: None,
            retry: None,
        }
    }

    /// The chapters of the playing track, empty while none are known.
    pub fn chapters(&self) -> &[Chapter] {
        &self.chapters
    }

    /// The publisher's description of the playing episode, once read.
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The chapter playback is in, by index.
    pub fn current(&self, cx: &gpui::App) -> Option<usize> {
        let at = self.playback.read(cx).shown_time(cx).0;
        self.chapters
            .iter()
            .rposition(|chapter| chapter.start <= at)
    }

    /// Where the chapters meet, as fractions of an episode `total` long, for a seek bar.
    pub fn marks(&self, total: std::time::Duration) -> Vec<f32> {
        if total.is_zero() {
            return Vec::new();
        }
        // the episode's start is no meeting of chapters, whichever chapter stands first
        self.chapters
            .iter()
            .filter(|chapter| !chapter.start.is_zero())
            .map(|chapter| (chapter.start.as_secs_f64() / total.as_secs_f64()) as f32)
            .collect()
    }

    /// The title of the chapter `at` falls in.
    pub fn title_at(&self, at: std::time::Duration) -> Option<&str> {
        self.chapters
            .iter()
            .rfind(|chapter| chapter.start <= at)
            .map(|chapter| chapter.title.as_str())
    }

    /// Plays from the start of chapter `index`.
    pub fn jump(&self, index: usize, cx: &mut Context<Self>) {
        let Some(chapter) = self.chapters.get(index) else {
            return;
        };
        let start = chapter.start;
        self.playback
            .update(cx, |playback, cx| playback.seek(start, cx));
    }

    fn clear(&mut self) {
        self.track = None;
        self.chapters.clear();
        self.description = None;
        self.lookup = None;
        self.failures = None;
        self.retry = None;
    }

    /// Asks again for the chapters of `id` after a while, a few times at most, as a failure
    /// may only be the network. A lookup that answered, even with none, is never asked again.
    fn retry_later(&mut self, id: String, cx: &mut Context<Self>) {
        let tries = match &self.failures {
            Some((failed, tries)) if *failed == id => tries + 1,
            _ => 1,
        };
        self.failures = Some((id.clone(), tries));
        if tries >= RETRIES {
            return;
        }
        self.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(RETRY_AFTER).await;
            this.update(cx, |this, cx| {
                if this.track.as_deref() == Some(id.as_str()) {
                    this.lookup_current(true, cx);
                }
            })
            .ok();
        }));
    }

    /// Starts a lookup when the playing track changes to one whose provider marks chapters, or to
    /// an episode whose provider describes it. Either lookup stands without the other.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.lookup_current(false, cx);
    }

    /// Retry only the failed chapter read while the same episode stays selected.
    fn lookup_current(&mut self, retry: bool, cx: &mut Context<Self>) {
        let shown = self.playback.read(cx).shown_track(cx);
        let wanted = shown.as_ref().and_then(|track| {
            let id = track.id.as_ref()?;
            let features = self.session.read(cx).features_of(Shelf::of_track(id));
            let source = features.get::<dyn ChapterSource>();
            let pages = features
                .get::<dyn ShowPages>()
                .filter(|_| track.is_episode());
            if source.is_none() && pages.is_none() {
                return None;
            }
            Some((track.provider_id()?.to_owned(), (source, pages)))
        });
        let id = wanted.as_ref().map(|(id, _)| id.clone());
        if id != self.track {
            self.clear();
            self.track = id;
            cx.notify();
        } else if !retry {
            return;
        }
        let Some((id, (source, pages))) = wanted else {
            return;
        };
        let pages = pages.filter(|_| self.description.is_none());
        let io = Io::global(cx);
        self.lookup = Some(cx.spawn(async move |this, cx| {
            let requested = id.clone();
            let found = join(io.spawn(async move {
                let description = match pages {
                    Some(pages) => {
                        pages
                            .episode_description(&requested)
                            .await
                            .unwrap_or_else(|error| {
                                log::warn!("chapters: cannot read the description: {error:#}");
                                None
                            })
                    }
                    None => None,
                };
                // the description stands on its own when the chapters cannot be read
                let chapters = match source {
                    Some(source) => source.chapters(&requested).await,
                    None => Ok(Vec::new()),
                };
                anyhow::Ok((chapters, description))
            }))
            .await;
            this.update(cx, |this, cx| {
                if this.track.as_deref() != Some(id.as_str()) {
                    return;
                }
                match found {
                    Ok((chapters, description)) => {
                        if description.is_some() {
                            this.description = description;
                        }
                        match chapters {
                            Ok(chapters) => {
                                this.chapters = chapters;
                                this.failures = None;
                            }
                            Err(error) => {
                                log::warn!("chapters: {error:#}");
                                this.retry_later(id, cx);
                            }
                        }
                    }
                    Err(error) => log::warn!("chapters: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
    }
}
