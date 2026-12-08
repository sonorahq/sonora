//! The previews of the pages where seeing a setting beats reading it. Each page with one has a
//! file here holding the preview's own state and what draws it, framed by `framed`.
//! The tab lays it across its column, under the page's title and above its first group.

use music::ItemId;
use std::cell::{Cell, RefCell};
use std::hash::{BuildHasher as _, RandomState};
use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, EdgesRefinement, Entity, Pixels, SharedString, Task, Window, div,
};
use i18n::t;
use state::Sonora;
use ui::ActiveTheme as _;

use super::SettingsView;
use crate::shared::ambient::Ambient;

pub(super) mod discord;
pub(super) mod lyric_card;
pub(super) mod lyrics;
pub(super) mod now_playing;
pub(super) mod sound;

/// How long the placeholder track runs.
const PLACEHOLDER_LENGTH: Duration = Duration::from_secs(214);
/// How far past a frame its corner ring reaches, as a share of the radius. It has to pass
/// the square root of two less one for the ring to cover the corners.
const CORNER_REACH: f32 = 0.5;
/// How much of a preview shows while the feature it pictures is turned off.
const DIMMED: f32 = 0.4;

/// The state every preview keeps between frames, one field per preview, each owned by its file,
/// and what they share. The Now playing and Lyrics previews are views of their own, so one that
/// moves draws itself and leaves the page's groups as they were.
pub(super) struct Previews {
    pub(super) now_playing: Entity<now_playing::NowPlayingPreview>,
    pub(super) lyric_card: Entity<lyric_card::LyricCardPreview>,
    pub(super) lyrics: Entity<lyrics::LyricsPreview>,
    pub(super) sound: sound::SoundPreview,
    pub(super) discord: discord::DiscordPreview,
    stage: Rc<Stage>,
}

/// What the previews share: the track they show and the ambient field behind it.
pub(super) struct Stage {
    /// The ambient field the Now playing and Lyrics previews paint behind themselves, following
    /// the cover of the track they show.
    ambient: Entity<Ambient>,
    /// A random number drawn each time settings open, which picks the track from history.
    seed: Cell<u64>,
    /// The track from history the previews show while nothing plays, kept from the moment it
    /// is picked until settings open again.
    picked: RefCell<Option<Sample>>,
}

/// The track a preview shows, as much of it as the previews draw.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Sample {
    pub(super) id: Option<music::TrackId>,
    pub(super) title: SharedString,
    pub(super) artist: SharedString,
    pub(super) album_artist: SharedString,
    /// The first credited artist that has an artist page, whose picture the Discord badge can
    /// show.
    pub(super) artist_id: Option<ItemId>,
    pub(super) album: SharedString,
    pub(super) album_id: Option<ItemId>,
    pub(super) cover: Option<String>,
    pub(super) duration: Duration,
}

/// A redraw asked for after a wait, at most one at a time, for a preview that moves slower than
/// the display refreshes.
#[derive(Default)]
pub(super) struct Tick {
    pending: Rc<Cell<bool>>,
    task: RefCell<Option<Task<()>>>,
}

impl Previews {
    pub(super) fn new(cx: &mut Context<SettingsView>) -> Self {
        // history may still be loading when settings first draw, and a pick waits for it
        let history = Sonora::global(cx).history.clone();
        cx.observe(&history, |this, _, cx| {
            if this.previews.stage.picked.borrow().is_none() {
                cx.notify();
            }
        })
        .detach();

        let stage = Rc::new(Stage {
            ambient: cx.new(Ambient::framed),
            seed: Cell::new(random()),
            picked: RefCell::new(None),
        });
        Self {
            now_playing: cx.new(|cx| now_playing::NowPlayingPreview::new(stage.clone(), cx)),
            lyric_card: cx.new(|cx| lyric_card::LyricCardPreview::new(stage.clone(), cx)),
            lyrics: cx.new(|cx| lyrics::LyricsPreview::new(stage.clone(), cx)),
            sound: sound::SoundPreview::new(cx),
            discord: discord::DiscordPreview::new(cx),
            stage,
        }
    }

    /// Settings opened: the next track from history is a new pick.
    pub(super) fn opened(&self) {
        self.stage.seed.set(random());
        self.stage.picked.replace(None);
        self.discord.opened();
    }

    /// Settings closed: whatever a preview keeps running only for itself stops.
    pub(super) fn closed(&mut self, cx: &mut App) {
        self.sound.hide();
        self.lyric_card.update(cx, |preview, _| preview.clear());
    }

    /// The tab on show changed, so the previews of the others stop what they keep running.
    pub(super) fn shown(&mut self, tab: router::SettingsTab) {
        if tab != router::SettingsTab::Playback {
            self.sound.hide();
        }
    }

    /// The track picked from history this time settings opened, or a placeholder while history
    /// is empty.
    pub(super) fn picked(&self, cx: &App) -> Sample {
        self.stage.picked(cx)
    }
}

impl Stage {
    /// The track playing, or while nothing is loaded the one picked from history this time
    /// settings opened, or a placeholder while history is empty.
    pub(super) fn playing_or_picked(&self, cx: &App) -> Sample {
        match Sonora::global(cx).playback.read(cx).track() {
            Some(track) => Sample::of(track),
            None => self.picked(cx),
        }
    }

    /// The track picked from history this time settings opened, or a placeholder while history
    /// is empty. A pick is kept, so it never changes under the user while settings stay open.
    pub(super) fn picked(&self, cx: &App) -> Sample {
        if let Some(picked) = self.picked.borrow().as_ref() {
            return picked.clone();
        }
        let history = Sonora::global(cx).history.read(cx);
        let tracks = history.tracks();
        let Some(track) =
            (!tracks.is_empty()).then(|| &tracks[(self.seed.get() % tracks.len() as u64) as usize])
        else {
            return Sample::placeholder();
        };
        let picked = Sample::of(track);
        self.picked.replace(Some(picked.clone()));
        picked
    }

    /// The ambient field following `cover`, for a preview to place.
    pub(super) fn ambient(&self, cover: Option<String>, cx: &mut App) -> Entity<Ambient> {
        self.ambient
            .update(cx, |ambient, cx| ambient.follow(cover, cx));
        self.ambient.clone()
    }
}

impl Sample {
    fn of(track: &music::Track) -> Self {
        Self {
            id: track.id.clone(),
            title: track.name.clone().into(),
            artist: track.artists.clone().into(),
            album_artist: track.album_artist.clone().into(),
            artist_id: track
                .artist_refs
                .iter()
                .filter(|artist| !artist.channel)
                .find_map(|artist| artist.id.clone()),
            album: track.album.clone().into(),
            album_id: track.album_id.clone(),
            cover: track.cover.as_deref().map(str::to_owned),
            duration: track.duration,
        }
    }

    /// A neutral track for a preview while history holds none.
    fn placeholder() -> Self {
        Self {
            id: None,
            title: t!("settings-preview-title"),
            artist: t!("settings-preview-artist"),
            album_artist: t!("settings-preview-artist"),
            artist_id: None,
            album: t!("settings-preview-album"),
            album_id: None,
            cover: None,
            duration: PLACEHOLDER_LENGTH,
        }
    }

    /// The largest cover the app knows for the track, the one it was listed with otherwise.
    pub(super) fn large_cover(&self, cx: &App) -> Option<String> {
        self.album_id
            .as_ref()
            .and_then(|album| Sonora::global(cx).cover.read(cx).large_for(album))
            .map(str::to_owned)
            .or_else(|| self.cover.clone())
    }
}

impl Tick {
    /// Redraws the settings view `wait` from now, or later while the window is in the
    /// background and battery saving caps its frames. A redraw already on its way stands.
    pub(super) fn after(&self, wait: Duration, window: &Window, cx: &mut Context<SettingsView>) {
        if self.pending.get() {
            return;
        }
        let saved = match window.is_window_active() {
            true => None,
            false => Sonora::global(cx).settings.read(cx).battery_saver(),
        };
        let wait = wait.max(saved.unwrap_or_default());
        self.pending.set(true);
        let pending = self.pending.clone();
        self.task.replace(Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            pending.set(false);
            this.update(cx, |_, cx| cx.notify()).ok();
        })));
    }
}

/// Frames a preview in the theme's radius with the border around it. GPUI clips only to a
/// rectangle, so a ring in the page colour, reaching a little past the frame, hides whatever
/// `content` paints into the corners outside the rounding. The ring paints over the frame's
/// neighbours by `CORNER_REACH` of the radius, which only ever lands on empty page.
#[derive(IntoElement)]
pub(super) struct PreviewFrame {
    content: AnyElement,
}

impl PreviewFrame {
    pub(super) fn new(content: impl IntoElement) -> Self {
        Self {
            content: content.into_any_element(),
        }
    }
}

impl RenderOnce for PreviewFrame {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let content = self.content;
        let theme = cx.theme();
        // a ring whose inner edge is the frame's rounded outline covers each corner once its outer
        // corner, rounded by the radius plus the reach, starts past the frame's own corner
        let reach = theme.radius * CORNER_REACH;
        let mut ring = div()
            .absolute()
            .top(-reach)
            .left(-reach)
            .right(-reach)
            .bottom(-reach)
            .rounded(theme.radius + reach)
            .border_color(theme.background);
        ring.style().border_widths = EdgesRefinement {
            top: Some(reach.into()),
            right: Some(reach.into()),
            bottom: Some(reach.into()),
            left: Some(reach.into()),
        };

        div()
            .relative()
            .w_full()
            .child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .rounded(theme.radius)
                    .child(content),
            )
            .when(reach > Pixels::ZERO, |this| this.child(ring))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border),
            )
    }
}

/// A fresh random number from the standard library's own seeding.
fn random() -> u64 {
    RandomState::new().hash_one(std::time::Instant::now())
}
