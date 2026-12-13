use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FontWeight, MouseButton,
    MouseDownEvent, Pixels, Rems, SharedString, TextShadow, Window, div, px, relative, rems,
};
use i18n::t;
use music::{Album, Track, TrackId};
use state::{Origin, Playback};
use ui::{
    ActiveTheme as _, Artwork, Badge, Button, Flight, LEADING, Label, MenuItem, Perch, Pin,
    Pinnable as _, Skeleton, TableState, Tails as _, Text, Theme, Tipped as _,
};

use crate::shared::tracks::{TrackSource, TrackTable as _};

/// How wide the skeleton bars of a pending hero reach, for the title, the meta line and the
/// row of actions.
const TITLE_SKELETON: Pixels = px(240.);
const META_SKELETON: Pixels = px(180.);
const ACTION_SKELETON: Pixels = px(96.);
/// The space between the cover and the text beside it.
const COVER_GAP: Rems = rems(1.25);
/// Space below the artwork in the expanded hero.
const COVER_FOOT: Rems = rems(1.5);
/// Give the artwork and eyebrow a head start before moving the controls.
const SLIDE_START: f32 = 0.15;
/// Put the metadata beside the title once the header is close to its compact layout.
const INLINE_META_AT: f32 = 0.6;
/// The blur of each shadow stacked under the hero's text over a banner. A tight one gives the
/// shadow a core and a wider one softens its edge.
const TEXT_SHADOW: [f32; 2] = [2., 8.];
/// How much of the page colour the hero's text shadows carry.
const TEXT_SHADOW_STRENGTH: f32 = 0.5;
/// The room the title's clip leaves around its line, so the widest shadow fades out before the
/// clip cuts it.
const SHADOW_ROOM: Pixels = px(TEXT_SHADOW[1] * 2.);
/// The space between the buttons in a row of hero actions.
pub(crate) const ACTION_GAP: Rems = rems(0.5);
/// The name a clickable hero cover is seen under, for the cover viewer to fly from and back to.
pub(crate) const COVER_FLIGHT: &str = "hero-cover";

/// One copyright line, with a © in front unless the provider already led it with © or ℗.
pub(crate) fn copyright_notice(text: &str) -> SharedString {
    match text.starts_with(['©', '℗']) {
        true => SharedString::from(text.to_owned()),
        false => t!("song-copyright", notice = text),
    }
}

/// The notices an album page prints under its tracks: the provider's copyright lines, or the
/// label behind ℗ when the provider names only that. Empty when it names neither.
pub(crate) fn copyright_notices(album: &Album) -> Vec<SharedString> {
    let lines = album.copyright_lines();
    if !lines.is_empty() {
        return lines.into_iter().map(copyright_notice).collect();
    }
    match album.label_name() {
        None => Vec::new(),
        Some(label) => vec![t!("album-label", label = label)],
    }
}

pub(crate) fn release_date_label(value: music::ReleaseDate) -> SharedString {
    let (year, month, day) = value.parts();
    let year = format!("{year:04}");
    let month = match month {
        Some(1) => t!("month-1"),
        Some(2) => t!("month-2"),
        Some(3) => t!("month-3"),
        Some(4) => t!("month-4"),
        Some(5) => t!("month-5"),
        Some(6) => t!("month-6"),
        Some(7) => t!("month-7"),
        Some(8) => t!("month-8"),
        Some(9) => t!("month-9"),
        Some(10) => t!("month-10"),
        Some(11) => t!("month-11"),
        Some(12) => t!("month-12"),
        _ => return SharedString::from(year),
    };
    match day {
        Some(day) => t!(
            "date-full",
            month = &month,
            day = day.to_string(),
            year = year
        ),
        None => t!("date-month-year", month = &month, year = year),
    }
}

/// The line of facts under a hero title, joined by bullets. Its text items reach screen readers
/// as labels, while an element item has to name itself.
#[derive(IntoElement, Default)]
pub(crate) struct HeroMetaStrip {
    items: Vec<MetaItem>,
}

/// One fact on a `HeroMetaStrip`.
enum MetaItem {
    Text(SharedString),
    Element(AnyElement),
}

impl HeroMetaStrip {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.items.push(MetaItem::Text(text.into()));
        self
    }

    pub(crate) fn item(mut self, item: impl IntoElement) -> Self {
        self.items.push(MetaItem::Element(item.into_any_element()));
        self
    }
}

impl RenderOnce for HeroMetaStrip {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let mut strip = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap_1()
            .text_size(theme.text(Text::Small))
            .text_color(theme.muted_foreground);

        for (index, item) in self.items.into_iter().enumerate() {
            let item = match item {
                MetaItem::Text(text) => Label::new(text)
                    .spoken(("hero-meta", index))
                    .flex_none()
                    .into_any_element(),
                MetaItem::Element(item) => item,
            };
            strip = strip.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .when(index > 0, |this| this.child("•"))
                    .child(item),
            );
        }

        strip
    }
}

/// The tracks ready to play, or a collection to load when its button is pressed.
enum Listing {
    Owned(Vec<Track>),
    Listed(Entity<TableState<TrackSource>>),
    Origin(Option<Origin>),
}

impl Listing {
    fn can_start(&self, cx: &App) -> bool {
        match self {
            Self::Owned(tracks) => tracks.iter().any(|track| track.playable),
            Self::Listed(table) => table.first_playable(cx).is_some(),
            Self::Origin(origin) => origin.is_some(),
        }
    }

    fn holds(&self, id: &TrackId, cx: &App) -> bool {
        match self {
            Self::Owned(tracks) => tracks.iter().any(|track| track.id.as_ref() == Some(id)),
            Self::Listed(table) => table.holds(id, cx),
            Self::Origin(_) => false,
        }
    }

    fn whence(&self, cx: &App) -> Option<Origin> {
        match self {
            Self::Owned(_) => None,
            Self::Listed(table) => table.whence(cx),
            Self::Origin(origin) => origin.clone(),
        }
    }

    /// Loads a collection on demand or starts the tracks already held by the page.
    fn start(&self, playback: &mut Playback, shuffle: bool, cx: &mut Context<Playback>) {
        let tracks = match self {
            Self::Origin(origin) => {
                if let Some(origin) = origin.clone() {
                    match shuffle {
                        true => playback.shuffle_origin(origin, cx),
                        false => playback.play_origin(origin, cx),
                    }
                }
                return;
            }
            Self::Owned(tracks) => tracks.clone(),
            Self::Listed(table) => table.ordered(cx),
        };
        let from = self.whence(cx);
        match shuffle {
            true => playback.shuffle_any(tracks, from, cx),
            false => playback.start_any(tracks, from, cx),
        }
    }
}

/// A page's Play or Shuffle button, using loaded tracks or an origin fetched on demand.
#[derive(IntoElement)]
pub(crate) struct HeroPlayButton {
    id: ElementId,
    listing: Listing,
    shuffled: bool,
    playback: Entity<Playback>,
}

impl HeroPlayButton {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        tracks: Vec<Track>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            id: id.into(),
            listing: Listing::Owned(tracks),
            shuffled: false,
            playback,
        }
    }

    /// Fetches the whole collection on press instead of playing only the page's loaded rows.
    pub(crate) fn load_origin(mut self, origin: Option<Origin>) -> Self {
        self.listing = Listing::Origin(origin);
        self
    }

    /// The Shuffle button beside Play: an icon-only outline button that turns shuffle on and
    /// starts the tracks from a random one, never mirroring the transport state.
    pub(crate) fn shuffle(
        id: impl Into<ElementId>,
        tracks: Vec<Track>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            shuffled: true,
            ..Self::new(id, tracks, playback)
        }
    }

    /// `shuffle` over a table's rows, in their displayed order.
    pub(crate) fn shuffle_listed(
        id: impl Into<ElementId>,
        table: &Entity<TableState<TrackSource>>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            shuffled: true,
            ..Self::listed(id, table, playback)
        }
    }

    pub(crate) fn listed(
        id: impl Into<ElementId>,
        table: &Entity<TableState<TrackSource>>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            id: id.into(),
            listing: Listing::Listed(table.clone()),
            shuffled: false,
            playback,
        }
    }

    /// The labels the Play button switches between. They are kept short and its width fits the
    /// wider of them, so the buttons beside it stay put as playback starts and stops.
    fn labels() -> [SharedString; 2] {
        [t!("common-play"), t!("play-pause")]
    }

    /// How wide the button draws, the same whatever its label says.
    pub(crate) fn width(&self, window: &Window) -> Pixels {
        match self.shuffled {
            true => Button::width(std::iter::empty::<SharedString>(), window),
            false => Button::width(Self::labels(), window),
        }
    }

    /// The shuffle as a menu item, for a hero whose Shuffle button folded into its overflow
    /// menu.
    pub(crate) fn shuffle_item(self, cx: &App) -> MenuItem {
        let disabled = !self.listing.can_start(cx);
        let listing = self.listing;
        let playback = self.playback;

        MenuItem::new("hero-shuffle", t!("player-shuffle"))
            .icon("icons/shuffle.svg")
            .when(disabled, MenuItem::disabled)
            .on_click(move |_, _, cx| {
                playback.update(cx, |playback, cx| listing.start(playback, true, cx));
            })
    }

    fn shuffle_button(self, cx: &App) -> Button {
        let disabled = !self.listing.can_start(cx);
        let listing = self.listing;
        let playback = self.playback;

        Button::new(self.id)
            .icon("icons/shuffle.svg")
            .tooltip("player-shuffle")
            .outline()
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                playback.update(cx, |playback, cx| listing.start(playback, true, cx));
            })
    }
}

impl RenderOnce for HeroPlayButton {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.shuffled {
            return div().flex().child(self.shuffle_button(cx));
        }
        let playing = {
            let playback = self.playback.read(cx);
            match self.listing.whence(cx) {
                Some(origin) => playback.playing_from(&origin, cx),
                None => playback
                    .track()
                    .and_then(|track| track.id.as_ref())
                    .filter(|current| self.listing.holds(current, cx))
                    .and_then(|_| playback.control()),
            }
        };
        let [play, pause] = Self::labels();
        let reserve = [play.clone(), pause.clone()];
        let (label, icon) = match playing {
            Some(true) => (pause, "icons/pause-filled.svg"),
            Some(false) | None => (play, "icons/play-filled.svg"),
        };
        let disabled = !self.listing.can_start(cx);
        let listing = self.listing;
        let playback = self.playback;

        div().flex().child(
            Button::new(self.id)
                .label(label)
                .reserve(reserve)
                .icon(icon)
                .primary()
                .disabled(disabled)
                .on_click(move |_, _, cx| {
                    playback.update(cx, |playback, cx| match playing {
                        Some(_) => playback.toggle_play(cx),
                        None => listing.start(playback, false, cx),
                    });
                }),
        )
    }
}

type DragStart = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type CoverHandler = dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static;
type CoverClick = Box<CoverHandler>;

#[derive(IntoElement)]
pub(crate) struct PageHero {
    id: ElementId,
    title: SharedString,
    cover: Option<String>,
    cover_preview: Option<String>,
    fallback: Option<SharedString>,
    /// A glyph laid over the cover, see [`PageHero::glyph`].
    glyph: Option<SharedString>,
    accent: bool,
    eyebrow: Option<SharedString>,
    meta: Option<AnyElement>,
    actions: Option<AnyElement>,
    circle: bool,
    explicit: bool,
    drag_start: Option<DragStart>,
    cover_click: Option<CoverClick>,
    cover_away: bool,
    pin: Option<Pin>,
    pending: bool,
    shadowed: bool,
    collapse: Option<(f32, Pixels)>,
}

impl PageHero {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            cover: None,
            cover_preview: None,
            fallback: None,
            glyph: None,
            accent: false,
            eyebrow: None,
            meta: None,
            actions: None,
            circle: false,
            explicit: false,
            drag_start: None,
            cover_click: None,
            cover_away: false,
            pin: None,
            pending: false,
            shadowed: false,
            collapse: None,
        }
    }

    /// The width a hero `width` wide leaves beside its cover for the title and the actions.
    pub(crate) fn room(width: Pixels, window: &Window, cx: &App) -> Pixels {
        width - cx.theme().metrics.cover - COVER_GAP.to_pixels(window.rem_size())
    }

    pub(crate) fn pin(mut self, pin: Option<Pin>) -> Self {
        self.pin = pin;
        self
    }

    pub(crate) fn drag_start(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.drag_start = Some(Box::new(handler));
        self
    }

    pub(crate) fn cover(mut self, cover: Option<String>) -> Self {
        self.cover = cover;
        self
    }

    /// Makes the cover a button that opens it, named and announced as View cover.
    pub(crate) fn on_cover_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.cover_click = Some(Box::new(handler));
        self
    }

    /// Leaves the clickable cover undrawn while the cover viewer shows it, so the viewer's copy
    /// reads as this one lifted off the page and set back down.
    /// Keeps the available cover visible until the replacement has decoded.
    pub(crate) fn cover_preview(mut self, preview: Option<String>) -> Self {
        self.cover_preview = preview.filter(|url| Some(url) != self.cover.as_ref());
        self
    }

    pub(crate) fn cover_away(mut self, away: bool) -> Self {
        self.cover_away = away;
        self
    }

    /// The corner radius of the hero cover, which a cover flying to or from it eases towards.
    pub(crate) fn cover_radius(theme: &Theme) -> Pixels {
        theme.radius * 1.5
    }

    /// Marks the cover with `icon` under a veil while it shows a picture, as a folder's does
    /// over the cover of a playlist inside it.
    pub(crate) fn glyph(mut self, icon: impl Into<SharedString>) -> Self {
        self.glyph = Some(icon.into());
        self
    }

    pub(crate) fn fallback(mut self, icon: impl Into<SharedString>) -> Self {
        self.fallback = Some(icon.into());
        self
    }

    pub(crate) fn accent(mut self) -> Self {
        self.accent = true;
        self
    }

    pub(crate) fn eyebrow(mut self, eyebrow: impl Into<SharedString>) -> Self {
        self.eyebrow = Some(eyebrow.into());
        self
    }

    pub(crate) fn meta(mut self, meta: impl IntoElement) -> Self {
        self.meta = Some(meta.into_any_element());
        self
    }

    pub(crate) fn actions(mut self, actions: impl IntoElement) -> Self {
        self.actions = Some(actions.into_any_element());
        self
    }

    pub(crate) fn circle(mut self) -> Self {
        self.circle = true;
        self
    }

    pub(crate) fn explicit(mut self, explicit: bool) -> Self {
        self.explicit = explicit;
        self
    }

    /// Lays a shadow in the page colour under the eyebrow, the title and the meta, so they stay
    /// legible over a banner behind the hero. Without blurs the text goes without.
    pub(crate) fn shadowed(mut self) -> Self {
        self.shadowed = true;
        self
    }

    /// Draws the cover, title, meta line and actions as skeletons while the page has nothing
    /// to fill them with yet. The eyebrow stays, since it names the kind of page.
    pub(crate) fn pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }

    pub(super) fn expanded_height(window: &Window, cx: &App) -> Pixels {
        cx.theme().metrics.cover + COVER_FOOT.to_pixels(window.rem_size())
    }

    pub(super) fn compact_height(cx: &App) -> Pixels {
        let theme = cx.theme();
        let title = theme.text(Text::Large) * LEADING;
        title.max(theme.metrics.control) + theme.metrics.pad * 2.
    }

    /// Draws this hero in the single header that travels with the page and compacts at the top.
    pub(super) fn collapsing(mut self, progress: f32, height: Pixels) -> Self {
        self.collapse = Some((progress, height));
        self
    }
}

impl RenderOnce for PageHero {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();

        let (progress, height) = self.collapse.unwrap_or_default();
        let expanded = 1. - progress;
        let art = theme.metrics.cover * expanded + theme.metrics.control * progress;
        let radius = Self::cover_radius(&theme) * expanded + theme.radius * progress;
        let title_size = theme.text(Text::Display) * expanded + theme.text(Text::Large) * progress;
        let drag_start = self.drag_start.map(Rc::from);
        let starter = drag_start.clone();
        let cover_click: Option<Rc<CoverHandler>> = self.cover_click.map(Rc::from);
        let shadow = (self.shadowed && ui::effects()).then(|| {
            TEXT_SHADOW.map(|blur| {
                TextShadow::new(theme.background.opacity(TEXT_SHADOW_STRENGTH * expanded))
                    .blur(px(blur))
            })
        });

        let row = div()
            .id(self.id.clone())
            .flex()
            .flex_none()
            .items_end()
            .gap(COVER_GAP)
            .pb(COVER_FOOT)
            .when_some(self.collapse, |row, _| {
                let pad = theme.metrics.pad * progress;
                row.h(height)
                    .items_center()
                    .gap(COVER_GAP.to_pixels(window.rem_size()) * expanded + pad)
                    .pt(pad)
                    .pb(COVER_FOOT.to_pixels(window.rem_size()) * expanded + pad)
                    .px(pad)
            });
        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h(art)
            .justify_end()
            .gap_2()
            .line_height(relative(LEADING));
        let eyebrow = self.eyebrow.map(|eyebrow| {
            div()
                .when_some(shadow, |this, shadow| this.text_shadow(shadow))
                .child(Label::new(eyebrow).eyebrow().spoken("hero-eyebrow"))
        });

        if self.pending {
            let title = Skeleton::new().w(TITLE_SKELETON).max_w_full().h(title_size);
            let placeholder = match progress > 0. {
                true => column
                    .h(art)
                    .justify_center()
                    .overflow_hidden()
                    .child(title),
                false => column
                    .children(eyebrow)
                    .child(skeleton_line(title_size).child(title))
                    .child(
                        skeleton_line(theme.text(Text::Small))
                            .child(Skeleton::new().w(META_SKELETON).h(theme.metrics.pad)),
                    )
                    .child(
                        div()
                            .pt_1()
                            .child(Skeleton::new().w(ACTION_SKELETON).h(theme.metrics.control)),
                    ),
            };
            return row
                .child(
                    Skeleton::new()
                        .flex_none()
                        .size(art)
                        .rounded(theme.radius * 1.5)
                        .when(self.circle, |skeleton| skeleton.rounded_full()),
                )
                .child(placeholder);
        }

        row.when_some(self.pin, |hero, pin| hero.pin(pin))
            .child({
                let preview = self.cover_preview;
                let artwork = |url| {
                    Artwork::new(url)
                        .size(art)
                        .corner_radius(radius)
                        .when(self.circle, Artwork::circle)
                        .when_some(self.fallback.clone(), Artwork::fallback)
                        .when(self.accent, Artwork::accent)
                };
                let artwork = match preview {
                    Some(preview) => div()
                        .relative()
                        .child(artwork(Some(preview)))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .child(artwork(self.cover).overlay()),
                        )
                        .into_any_element(),
                    None => match (self.glyph, self.cover.is_some()) {
                        (Some(glyph), true) => {
                            ui::marked(artwork(self.cover), art, radius, glyph, cx)
                        }
                        _ => artwork(self.cover).into_any_element(),
                    },
                };
                // A placeholder tile is see-through, so over a banner the page colour under it
                // keeps the banner from showing through.
                let artwork = div()
                    .map(|this| match self.circle {
                        true => this.rounded_full(),
                        false => this.rounded(radius),
                    })
                    .when(self.shadowed, |this| this.bg(theme.background))
                    .child(artwork);
                let cover =
                    div()
                        .flex_none()
                        .when_some(starter, |this, drag_start: Rc<DragStart>| {
                            this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                drag_start(event, window, cx)
                            })
                        });
                match cover_click {
                    // The cover viewer flies its copy out of this one and back into it.
                    Some(on_cover) => cover
                        .id((self.id.clone(), "cover"))
                        .role(Role::Button)
                        .aria_label(t!("cover-view"))
                        .tip_label(t!("cover-view"), Perch::Above)
                        .cursor_pointer()
                        .on_click(move |event, window, cx| on_cover(event, window, cx))
                        .child(
                            Flight::new(
                                (self.id.clone(), "cover-flight"),
                                div()
                                    .when(self.cover_away, |this| this.invisible())
                                    .child(artwork),
                            )
                            .follows(false)
                            .seen_as(COVER_FLIGHT),
                        )
                        .into_any_element(),
                    None => cover.child(artwork).into_any_element(),
                }
            })
            .child({
                let title = div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .min_w_0()
                    .text_size(title_size)
                    .font_weight(FontWeight::BOLD)
                    .child(
                        div()
                            .id((self.id.clone(), "title"))
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(self.title.clone())
                            .min_w_0()
                            .truncate()
                            .tails()
                            .when_some(shadow, |this, shadow| {
                                // The title clips its line, so it takes room for the
                                // shadow inside the clip and hands it back as margin.
                                this.text_shadow(shadow)
                                    .pt(SHADOW_ROOM)
                                    .mt(-SHADOW_ROOM)
                                    .px(SHADOW_ROOM)
                                    .mx(-SHADOW_ROOM)
                            })
                            .when_some(drag_start, |this, drag_start: Rc<DragStart>| {
                                this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                                    drag_start(event, window, cx)
                                })
                            })
                            .child(ui::ClippedText::new("text", self.title)),
                    )
                    .when(self.explicit, |this| {
                        this.child(
                            div()
                                .id((self.id.clone(), "explicit"))
                                .role(Role::Image)
                                .aria_label(t!("song-explicit"))
                                .flex_none()
                                .child(Badge::explicit()),
                        )
                    });
                let meta = self.meta.map(|items| {
                    div()
                        .when_some(shadow, |this, shadow| this.text_shadow(shadow))
                        .child(items)
                });
                match self.collapse {
                    Some(_) => HeroParts {
                        eyebrow,
                        title,
                        meta,
                        actions: self.actions,
                    }
                    .collapse(
                        self.id,
                        art,
                        title_size * LEADING,
                        progress,
                        window,
                        cx,
                    ),
                    None => column
                        .children(eyebrow)
                        .child(title)
                        .children(meta)
                        .children(self.actions.map(|actions| div().pt_1().child(actions))),
                }
            })
    }
}

/// The same header elements, laid out in both the expanded and compact positions.
struct HeroParts {
    eyebrow: Option<Div>,
    title: Div,
    meta: Option<Div>,
    actions: Option<AnyElement>,
}

impl HeroParts {
    fn collapse(
        self,
        id: ElementId,
        height: Pixels,
        title_line: Pixels,
        progress: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let theme = cx.theme();
        let gap = theme.metrics.pad;
        let small_line = theme.text(Text::Small) * LEADING;
        let action_line = theme.metrics.control;
        let width = window.use_keyed_state((id, "hero-actions-width"), cx, |_, _| Pixels::ZERO);
        let action_width = self.actions.as_ref().map(|_| *width.read(cx));
        let (slide, align) = hero_phases(progress);
        let action_top = height - action_line;
        let below_title = match self.actions.is_some() {
            true => action_top - gap,
            false => height,
        };
        let meta_top = below_title - small_line;
        let title_top = self.meta.as_ref().map_or(below_title, |_| meta_top - gap) - title_line;
        let centered = |line: Pixels| ((height - line) / 2.).max(Pixels::ZERO);
        let follows = |top: Pixels, line: Pixels| {
            (top * (1. - align) + centered(line) * align).max(Pixels::ZERO)
        };
        let title_y = follows(title_top, title_line);
        let action_y = follows(action_top, action_line);
        let fade = 1. - smoothstep(progress * 4.);
        let line = |y: Pixels, line_height: Pixels| {
            let (fraction, inset) = action_width.map_or((0., Pixels::ZERO), |width| {
                let separation = (action_y - y - line_height).max(y - action_y - action_line);
                action_inset(width, slide, separation, gap)
            });
            div()
                .absolute()
                .top(y)
                .left_0()
                .right(relative(fraction))
                .mr(inset)
                .line_height(relative(LEADING))
        };

        let actions = self.actions.map(|actions| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(action_y)
                .flex()
                .child(div().flex_basis(Pixels::ZERO).flex_grow(slide))
                .child(div().flex_none().child(actions).on_children_prepainted(
                    move |bounds, _, cx| {
                        let Some(bounds) = bounds.first() else {
                            return;
                        };
                        let measured = bounds.size.width;
                        if *width.read(cx) != measured {
                            width.update(cx, |width, cx| {
                                *width = measured;
                                cx.notify();
                            });
                        }
                    },
                ))
                .child(div().flex_basis(Pixels::ZERO).flex_grow(1. - slide))
        });
        let column = div().relative().flex_1().min_w_0().h(height);
        // Anchor the stack above the controls so wrapped metadata grows upward.
        if progress == 0. {
            let stack = div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(height - below_title)
                .flex()
                .flex_col()
                .gap(gap)
                .line_height(relative(LEADING))
                .children(self.eyebrow)
                .child(self.title)
                .children(self.meta);
            return column.child(stack).children(actions);
        }

        let meta = self
            .meta
            .map(|meta| meta.flex_1().min_w_0().max_h(small_line).overflow_hidden());
        let title = line(title_y, title_line);
        let (title, subtitle) = match meta {
            Some(meta) if progress >= INLINE_META_AT => (
                title
                    .flex()
                    .items_center()
                    .gap(gap)
                    .child(self.title.flex_none().max_w(relative(0.5)))
                    .child(meta),
                None,
            ),
            meta => (
                title.child(self.title),
                meta.map(|meta| {
                    line(title_y + title_line + gap, small_line)
                        .flex()
                        .child(meta)
                }),
            ),
        };

        column
            .children(self.eyebrow.filter(|_| fade > 0.).map(|eyebrow| {
                line(title_top - gap - small_line, small_line)
                    .opacity(fade)
                    .child(eyebrow)
            }))
            .child(title)
            .children(subtitle)
            .children(actions)
    }
}

/// Reserves space to the right of a text line as the moving controls approach its height.
/// When the rows cross, the text ends one gap before the actual leading edge of the controls.
fn action_inset(width: Pixels, slide: f32, separation: Pixels, gap: Pixels) -> (f32, Pixels) {
    let approaching = smoothstep(1. - separation / gap);
    let fraction = (1. - slide) * approaching;
    (fraction, (width + gap) * slide + gap * fraction)
}

/// Bring the rows level while sliding them into their columns.
fn hero_phases(progress: f32) -> (f32, f32) {
    (
        smoothstep((progress - SLIDE_START) / 0.65),
        smoothstep((progress - SLIDE_START) / (1. - SLIDE_START)),
    )
}

fn smoothstep(progress: f32) -> f32 {
    let progress = progress.clamp(0., 1.);
    progress * progress * (3. - 2. * progress)
}

/// A row as tall as one line of text at `size`, so the skeleton bar inside it takes the room of
/// the text it stands in for and the hero keeps its layout once the page loads.
fn skeleton_line(size: Pixels) -> Div {
    div().flex().items_center().h(size * LEADING)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_controls_leave_a_gap_after_the_text() {
        let row = px(800.);
        let controls = px(190.);
        let gap = px(8.);
        let (fraction, inset) = action_inset(controls, 0.5, -px(4.), gap);
        let text_end = row * (1. - fraction) - inset;
        assert_eq!((row - controls) * 0.5 - text_end, gap);
        assert_eq!(action_inset(controls, 0.5, gap, gap), (0., px(99.)));
    }

    #[test]
    fn controls_slide_continuously_through_the_metadata_switch() {
        assert_eq!(hero_phases(0.), (0., 0.));
        assert_eq!(hero_phases(1.), (1., 1.));
        for seam in [SLIDE_START, INLINE_META_AT, 0.8] {
            let (before_slide, before_align) = hero_phases(seam - 0.001);
            let (after_slide, after_align) = hero_phases(seam + 0.001);
            assert!((after_slide - before_slide).abs() < 0.01);
            assert!((after_align - before_align).abs() < 0.01);
        }
    }
}
