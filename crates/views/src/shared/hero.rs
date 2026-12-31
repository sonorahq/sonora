use std::rc::Rc;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, FontWeight, Global, Hsla,
    MouseButton, MouseDownEvent, Pixels, Rems, SharedString, TextShadow, Window, canvas, div, px,
    relative, rems,
};
use i18n::t;
use music::{Album, Track, TrackId};
use state::{Origin, Playback};
use ui::{
    ActiveTheme as _, Artwork, Badge, Button, Flight, LEADING, Label, MenuItem, Perch, Pin,
    Pinnable as _, Skeleton, Smooth as _, Springs, Sprung, TableState, Text, Theme, Tipped as _,
    mix, smoothstep, snapped,
};

use crate::chrome::{Chrome, Toolbar, ToolbarRoom};
use crate::shared::tracks::{TrackSource, TrackTable as _, track_playback};

/// How wide a hero's cover stands, as a share of the content area, between the two sizes the
/// metrics hold it to.
const COVER_SHARE: f32 = 0.24;
/// How wide the skeleton bars of a pending hero reach, for the title, the meta line and the
/// row of actions.
const TITLE_SKELETON: Pixels = px(240.);
const META_SKELETON: Pixels = px(180.);
const ACTION_SKELETON: Pixels = px(96.);
/// The space between the cover and the text beside it.
const COVER_GAP: Rems = rems(1.75);
/// The room under the cover of a hero that stands at rest.
const COVER_FOOT: Rems = rems(1.75);
/// The space between the lines of a hero's text at rest: the eyebrow, the title, the meta and
/// the actions.
const LINE_GAP: Rems = rems(0.375);
/// The text size of the line of facts under the title.
const META: Text = Text::Label;
/// The room the actions keep above them at rest, on top of the space between the lines.
const ACTIONS_LIFT: Rems = rems(1.);
/// How far above the cover's foot the actions stand at rest. Capsules standing right on the edge of
/// a square cover look as if they hung below it.
const ACTIONS_RAISE: Rems = rems(0.5);
/// How far the eyebrow drifts up as it fades out of a folding hero.
const EYEBROW_DRIFT: Pixels = px(6.);
/// The part of a hero's fold the eyebrow fades out over.
const EYEBROW_FADE: f32 = 0.35;
/// The part of a hero's fold the actions under its meta fade out over, drifting up as far as
/// `ACTIONS_DRIFT`. They are gone before those at the right edge come.
const ACTIONS_OUT: f32 = 0.42;
const ACTIONS_DRIFT: Pixels = px(6.);
/// How much of the room over the actions closes as they leave, which keeps them inside the hero
/// as it gets shorter.
const ACTIONS_CLOSE: f32 = 0.5;
/// Where in a hero's fold its actions start to come in at the right edge, the part of it they
/// take to fade in. The text makes way for them before `ACTIONS_IN`.
const ACTIONS_IN: f32 = 0.48;
const ACTIONS_IN_SPAN: f32 = 0.46;
/// How far into its fold a hero starts to trade its places at rest for those compact, see
/// [`Pose::traded`].
const TRADE: f32 = 0.45;
/// How much of a trade is over before the row of actions that comes starts to show.
const TRADE_LEAD: f32 = 0.2;
/// How close a trade has to come to its end to count as over.
const TRADE_REST: f32 = 0.002;
/// The part of a hero's fold the text shadows fade out over, as the hero leaves its banner.
const SHADOW_FADE: f32 = 0.6;
/// The blur of each shadow stacked under the hero's text over a banner. A tight one gives the
/// shadow a core and a wider one softens its edge.
const TEXT_SHADOW: [f32; 2] = [2., 8.];
/// How much of the page colour the hero's text shadows carry.
const TEXT_SHADOW_STRENGTH: f32 = 0.5;
/// The room the title's clip leaves around its line, so the widest shadow fades out before the
/// clip cuts it.
const SHADOW_ROOM: Pixels = px(TEXT_SHADOW[1] * 2.);
/// The room an open search field leaves the title of a compact header while it has enough itself.
const TITLE_ROOM: Pixels = px(120.);
/// How far a line of facts without room for its end fades out.
const META_FADE: Pixels = px(24.);
/// How wide the icon of a tool draws.
const TOOL_ICON: Pixels = px(16.);
/// The space between the buttons in a row of hero actions.
pub(crate) const ACTION_GAP: Rems = rems(0.5);
/// The name a clickable hero cover is seen under, for the cover viewer to fly from and back to.
pub(crate) const COVER_FLIGHT: &str = "hero-cover";

/// The side and corner radius a clickable hero cover is drawn with, which shrink as a page folds
/// its hero into a compact header.
#[derive(Clone, Copy)]
pub(crate) struct CoverShape {
    pub(crate) side: Pixels,
    pub(crate) radius: Pixels,
}

/// The shape the clickable hero cover drew with last, for the cover viewer's flight to take off
/// from and land on.
#[derive(Default)]
struct DrawnCover(Option<CoverShape>);

impl Global for DrawnCover {}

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

/// The line of facts under a hero title, joined by dots. Its text items reach screen readers
/// as labels, while an element item has to name itself.
#[derive(IntoElement, Default)]
pub(crate) struct HeroMetaStrip {
    items: Vec<MetaItem>,
    /// The room kept around a strip held to one line, see [`HeroMetaStrip::one_line`].
    one_line: Option<Pixels>,
    /// How far the lead has sunk into the colour of the facts after it, from 0 to 1. Those facts
    /// fade out along with it.
    sunk: f32,
}

/// Draws the fact a strip leads with in the colour the strip gives it.
type Lead = Box<dyn FnOnce(Hsla) -> AnyElement>;

/// One fact on a `HeroMetaStrip`.
enum MetaItem {
    Text(SharedString),
    Element(AnyElement),
    Lead(Lead),
}

impl HeroMetaStrip {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.items.push(MetaItem::Text(text.into()));
        self
    }

    /// Adds who made what the page shows, brighter than the other facts. `draw` is given its
    /// colour.
    pub(crate) fn lead<E: IntoElement>(mut self, draw: impl FnOnce(Hsla) -> E + 'static) -> Self {
        let draw: Lead = Box::new(move |color| draw(color).into_any_element());
        self.items.push(MetaItem::Lead(draw));
        self
    }

    /// Sinks the lead into the colour of the other facts by `sunk` and fades those facts out. A
    /// folded header stands the strip right under the title, where two bright names would compete
    /// and more than the lead is clutter. A strip without a lead keeps its facts.
    fn sunk(mut self, sunk: f32) -> Self {
        self.sunk = sunk;
        self
    }

    pub(crate) fn item(mut self, item: impl IntoElement) -> Self {
        self.items.push(MetaItem::Element(item.into_any_element()));
        self
    }

    /// Holds the strip to one line that fades out where there is no room for its end, so no fact
    /// drops out at once as the room changes. `room` is kept around it for a text shadow.
    pub(crate) fn one_line(mut self, room: Pixels) -> Self {
        self.one_line = Some(room);
        self
    }
}

impl RenderOnce for HeroMetaStrip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let mut strip = div()
            .flex()
            .items_center()
            .gap_1()
            .text_size(theme.text(META))
            .text_color(theme.muted_foreground)
            .map(|strip| match self.one_line {
                Some(_) => strip.flex_none(),
                None => strip.flex_wrap().min_w_0(),
            });

        let lead = mix(theme.foreground, theme.muted_foreground, self.sunk);
        let led = self
            .items
            .iter()
            .any(|item| matches!(item, MetaItem::Lead(_)));
        for (index, item) in self.items.into_iter().enumerate() {
            let fading = led && !matches!(item, MetaItem::Lead(_));
            if fading && self.sunk >= 1. {
                continue;
            }
            let item = match item {
                MetaItem::Lead(draw) => draw(lead),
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
                    .when(fading && self.sunk > 0., |this| {
                        this.opacity(1. - self.sunk)
                    })
                    .when(index > 0, |this| this.child("·"))
                    .child(item),
            );
        }

        let Some(room) = self.one_line else {
            return strip;
        };
        // The fade grows with what is cut off, so a strip that just runs out of room starts it
        // from nothing.
        let faded = window.use_keyed_state("hero-meta-fade", cx, |_, _| Pixels::ZERO);
        let fade = *faded.read(cx);
        let edge = canvas(|_, _, _| {}, |_, _, _, _| {}).absolute().inset_0();
        div()
            .relative()
            .flex()
            .size_full()
            .py(room)
            .pl(room)
            .overflow_hidden()
            .when(fade > Pixels::ZERO, |this| {
                this.fade_sides(Pixels::ZERO, fade)
            })
            .child(strip)
            .child(edge)
            .on_children_prepainted(move |bounds, _, cx| {
                let [strip, edge] = bounds.as_slice() else {
                    return;
                };
                let fade = (strip.right() - edge.right()).clamp(Pixels::ZERO, META_FADE);
                if *faded.read(cx) != fade {
                    faded.update(cx, |faded, cx| {
                        *faded = fade;
                        cx.notify();
                    });
                }
            })
    }
}

/// The tracks ready to play, or a collection to load when its button is pressed.
enum Listing {
    Owned(Rc<Vec<Track>>),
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
            Self::Owned(tracks) => tracks.to_vec(),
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
    /// Whether Play goes without its label.
    bare: bool,
    playback: Entity<Playback>,
}

impl HeroPlayButton {
    pub(crate) fn new(
        id: impl Into<ElementId>,
        tracks: Rc<Vec<Track>>,
        playback: Entity<Playback>,
    ) -> Self {
        Self {
            id: id.into(),
            listing: Listing::Owned(tracks),
            shuffled: false,
            bare: false,
            playback,
        }
    }

    /// Fetches the whole collection on press instead of playing only the page's loaded rows.
    pub(crate) fn load_origin(mut self, origin: Option<Origin>) -> Self {
        self.listing = Listing::Origin(origin);
        self
    }

    /// The Shuffle button beside Play: an icon-only grey button that turns shuffle on and
    /// starts the tracks from a random one, never mirroring the transport state.
    pub(crate) fn shuffle(
        id: impl Into<ElementId>,
        tracks: Rc<Vec<Track>>,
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
            bare: false,
            playback,
        }
    }

    /// Draws Play as an icon alone, for a row too narrow for its label.
    fn bare(mut self, bare: bool) -> Self {
        self.bare = bare;
        self
    }

    /// The labels the Play button switches between. They are kept short and its width fits the
    /// wider of them, so the buttons beside it stay put as playback starts and stops.
    fn labels() -> [SharedString; 2] {
        [t!("common-play"), t!("play-pause")]
    }

    /// How wide the button draws, the same whatever its label says.
    pub(crate) fn width(&self, window: &mut Window, cx: &App) -> Pixels {
        match self.shuffled || self.bare {
            true => cx.theme().metrics.control,
            false => Self::face(self.id.clone(), false, false).measure(window, cx),
        }
    }

    /// The Play button as it looks while its tracks play and while they do not. A `bare` one is an
    /// icon that says what it does in its tooltip.
    fn face(id: ElementId, playing: bool, bare: bool) -> Button {
        let [play, pause] = Self::labels();
        let reserve = [play.clone(), pause.clone()];
        let (label, icon) = match playing {
            true => (pause, "icons/pause-filled.svg"),
            false => (play, "icons/play-filled.svg"),
        };
        let button = Button::new(id).icon(icon).primary();
        match (bare, playing) {
            (true, true) => button.tooltip("play-pause"),
            (true, false) => button.tooltip("common-play"),
            (false, _) => button.label(label).reserve(reserve),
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
            .secondary()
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
                None => {
                    let (current, control) = track_playback(playback, cx);
                    current
                        .filter(|current| self.listing.holds(current, cx))
                        .and(control)
                }
            }
        };
        let disabled = !self.listing.can_start(cx);
        let listing = self.listing;
        let playback = self.playback;

        div().flex().child(
            Self::face(self.id, playing == Some(true), self.bare)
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
/// Draws what stands where a hero has no cover, as wide as the cover would be.
type StandIn = Box<dyn Fn(Pixels) -> AnyElement>;

#[derive(IntoElement)]
pub(crate) struct PageHero {
    id: ElementId,
    title: SharedString,
    cover: Option<String>,
    cover_preview: Option<String>,
    fallback: Option<SharedString>,
    stand_in: Option<StandIn>,
    /// A glyph laid over the cover, see [`PageHero::glyph`].
    glyph: Option<SharedString>,
    accent: bool,
    eyebrow: Option<SharedString>,
    meta: Option<HeroMetaStrip>,
    play: Option<HeroPlayButton>,
    /// The hero's buttons, in the order they stand under the meta at rest.
    actions: Vec<Action>,
    /// The controls of the list under the hero, see [`PageHero::tools`].
    tools: Option<Entity<Toolbar>>,
    circle: bool,
    explicit: bool,
    drag_start: Option<DragStart>,
    cover_click: Option<CoverClick>,
    cover_away: bool,
    pin: Option<Pin>,
    pending: bool,
    shadowed: bool,
    /// How far the hero has folded into a page's compact header when it is pinned over one, and
    /// the room it keeps above its cover at rest.
    fold: Option<(f32, Pixels)>,
}

/// The heights a hero pinned over a page folds between.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FoldHeights {
    /// How tall the hero stands at rest below its cover's top, the room under the cover
    /// included, which is the room the page keeps for it.
    pub(crate) rest: Pixels,
    /// The room the compact header keeps above and below what it holds.
    pub(crate) pad: Pixels,
    /// How tall the compact header stands.
    pub(crate) compact: Pixels,
}

/// Where a hero pinned over a page stands at rest, measured in the page's content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Resting {
    /// How far below the top of the page's content the hero's top stands.
    pub(crate) start: Pixels,
    /// How tall the hero stands, the room above its cover included.
    pub(crate) height: Pixels,
    /// The room the hero keeps above its cover.
    pub(crate) above: Pixels,
}

impl FoldHeights {
    /// Where the hero rests on a page that stands its cover `top` below the top of its content.
    /// It keeps the compact header's padding above the cover, or what room the page has there
    /// when that is less, so the cover rests on the pixel it would unpinned, its foot on the end
    /// of the room the page keeps, and its top never reaches the top of the sheet as it folds.
    pub(crate) fn resting(&self, top: Pixels) -> Resting {
        let above = self.pad.min(top.max(Pixels::ZERO));
        Resting {
            start: top - above,
            height: above + self.rest,
            above,
        }
    }
}

impl PageHero {
    pub(crate) fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            cover: None,
            cover_preview: None,
            fallback: None,
            stand_in: None,
            glyph: None,
            accent: false,
            eyebrow: None,
            meta: None,
            play: None,
            actions: Vec::new(),
            tools: None,
            circle: false,
            explicit: false,
            drag_start: None,
            cover_click: None,
            cover_away: false,
            pin: None,
            pending: false,
            shadowed: false,
            fold: None,
        }
    }

    /// The width a hero `width` wide leaves beside its cover for the title and the actions.
    pub(crate) fn room(width: Pixels, window: &Window, cx: &App) -> Pixels {
        width - Self::cover_side(window, cx) - COVER_GAP.to_pixels(window.rem_size())
    }

    /// How wide the cover of a hero at rest stands on the page as wide as it is now. It gives way
    /// on a narrow page, so the title and the actions keep their room.
    pub(crate) fn cover_side(window: &Window, cx: &App) -> Pixels {
        let metrics = cx.theme().metrics;
        let side = Chrome::content(window, cx) * COVER_SHARE;
        snapped(side.clamp(metrics.hero_small, metrics.hero), window)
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

    /// The shape the clickable hero cover drew with last, or its largest one at rest before one
    /// has drawn.
    pub(crate) fn drawn_cover(cx: &App) -> CoverShape {
        let theme = cx.theme();
        cx.try_global::<DrawnCover>()
            .and_then(|drawn| drawn.0)
            .unwrap_or_else(|| CoverShape {
                side: theme.metrics.hero,
                radius: theme.cover_radius(theme.metrics.hero),
            })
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

    /// Draws `stand_in` in the place of a cover the hero has none of, instead of a glyph.
    pub(crate) fn stand_in(mut self, stand_in: impl Fn(Pixels) -> AnyElement + 'static) -> Self {
        self.stand_in = Some(Box::new(stand_in));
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

    pub(crate) fn meta(mut self, meta: HeroMetaStrip) -> Self {
        self.meta = Some(meta);
        self
    }

    /// Stands `play` first among the hero's actions. It drops its label where they would run into
    /// the list's tools.
    pub(crate) fn play(mut self, play: HeroPlayButton) -> Self {
        self.play = Some(play);
        self
    }

    /// Adds a button to the hero's actions, after those added before it. At rest they stand in
    /// that order under the meta. Folded into a page's compact header they stand in it to the left
    /// of the list's tools. Without tools they stand against the right edge in the reverse order,
    /// so the first of them, Play, ends the row there.
    pub(crate) fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(Action::lasting(action));
        self
    }

    /// Adds buttons that stand only while the hero is at rest, for those the overflow menu also
    /// offers. The compact header leaves them out, so the tools and Play keep their room.
    pub(crate) fn resting_actions<E: IntoElement>(
        mut self,
        actions: impl IntoIterator<Item = E>,
    ) -> Self {
        self.actions
            .extend(actions.into_iter().map(Action::resting));
        self
    }

    /// Stands the controls of the list under the hero at the right edge, level with its actions.
    /// They keep to that edge as the hero folds and only move up with it.
    pub(crate) fn tools(mut self, tools: Entity<Toolbar>) -> Self {
        self.tools = Some(tools);
        self
    }

    /// Adds each of `actions` the way `action` does, in order. An `Option` adds its button
    /// when it holds one.
    pub(crate) fn actions<E: IntoElement>(mut self, actions: impl IntoIterator<Item = E>) -> Self {
        self.actions
            .extend(actions.into_iter().map(Action::lasting));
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

    /// The heights the hero folds between when a page pins it over its top.
    pub(super) fn fold_heights(&self, window: &Window, cx: &App) -> FoldHeights {
        self.folding(window, cx).heights()
    }

    /// Draws the hero pinned over a page as its header, `progress` of the way from standing at
    /// rest at 0 to the compact header at 1, with `above` of room over its cover at rest, see
    /// [`FoldHeights::resting`]. Its cover keeps its top left corner where it stands all the
    /// way, while its actions leave from under the meta and then come in at the right edge.
    pub(super) fn folded(mut self, progress: f32, above: Pixels) -> Self {
        self.fold = Some((progress, above));
        self
    }

    fn folding(&self, window: &Window, cx: &App) -> Folding {
        let lines = Lines {
            eyebrow: self.eyebrow.is_some(),
            meta: self.meta.is_some() || self.pending,
            actions: self.play.is_some() || !self.actions.is_empty() || self.pending,
        };
        Folding::of(lines, Self::cover_side(window, cx), window, cx.theme())
    }
}

impl RenderOnce for PageHero {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = *cx.theme();
        let folding = self.folding(window, cx);
        let span =
            window.use_keyed_state((self.id.clone(), "hero-span"), cx, |_, _| Span::default());
        if let Some(play) = self.play.take() {
            let row =
                window.use_keyed_state((self.id.clone(), "hero-actions-width"), cx, |_, _| {
                    Spans::default()
                });
            let label = play.width(window, cx) - theme.metrics.control;
            let closed = self.tools.as_ref().map_or(Pixels::ZERO, |tools| {
                let closed = tools.read(cx).closed(window).unwrap_or_default();
                closed - tools_overhang(folding.control) + folding.aside
            });
            let below = row.read(cx).below;
            let bare = span.update(cx, |span, _| {
                if let (Some(rest), Some(below)) = (span.rest, below) {
                    let whole = match span.bare {
                        true => below + label,
                        false => below,
                    };
                    span.bare = whole + closed > rest;
                }
                span.bare
            });
            self.actions.insert(0, Action::lasting(play.bare(bare)));
        }
        let acts = folding.lines.actions;
        let resting = Self::cover_side(window, cx);
        let pose = self.fold.map(|(progress, above)| {
            let pose = folding.at(progress, above);
            let trade = window.use_keyed_state((self.id.clone(), "hero-trade"), cx, |_, _| {
                Sprung::at(pose.compact)
            });
            let level = trade.update(cx, |trade, cx| {
                trade.follow(pose.compact, Springs::TRADE, TRADE_REST, window, cx)
            });
            pose.traded(level)
        });

        let (art, radius, title_size, shade) = match pose {
            Some(pose) => (pose.cover, pose.radius, pose.title_size, pose.shade),
            None => (
                resting,
                theme.cover_radius(resting),
                theme.text(Text::Display),
                1.,
            ),
        };
        if self.cover_click.is_some() {
            cx.default_global::<DrawnCover>().0 = Some(CoverShape { side: art, radius });
        }
        let drag_start = self.drag_start.map(Rc::from);
        let starter = drag_start.clone();
        let cover_click: Option<Rc<CoverHandler>> = self.cover_click.map(Rc::from);
        let shadow = (self.shadowed && ui::effects() && shade > 0.).then(|| {
            TEXT_SHADOW.map(|blur| {
                TextShadow::new(theme.background.opacity(TEXT_SHADOW_STRENGTH * shade))
                    .blur(px(blur))
            })
        });

        let row = div()
            .id(self.id.clone())
            .flex()
            .flex_none()
            .map(|row| match pose {
                None => row.items_end().gap(COVER_GAP).pb(COVER_FOOT),
                Some(pose) => row
                    .items_start()
                    .h(pose.height)
                    .pt(pose.pad_top)
                    .pb(pose.pad_bottom)
                    .gap(pose.gap),
            });
        let column = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h(art)
            .justify_end()
            .when(acts, |column| column.pb(ACTIONS_RAISE))
            .gap(LINE_GAP)
            .line_height(relative(LEADING));
        let eyebrow = self.eyebrow.map(|eyebrow| {
            div()
                .when_some(shadow, |this, shadow| this.text_shadow(shadow))
                .child(Label::new(eyebrow).eyebrow().spoken("hero-eyebrow"))
        });

        if self.pending {
            let cover = Skeleton::new()
                .flex_none()
                .size(art)
                .smooth(radius)
                .when(self.circle, |skeleton| skeleton.rounded_full())
                .when_some(pose, |skeleton, pose| skeleton.mt(pose.cover_top));
            let title = Skeleton::new().w(TITLE_SKELETON).max_w_full().h(title_size);
            let meta = Skeleton::new().w(META_SKELETON).h(theme.metrics.pad);
            let actions = Skeleton::new().w(ACTION_SKELETON).h(theme.metrics.control);
            let placeholder = match pose {
                Some(pose) => Column {
                    eyebrow,
                    title: skeleton_line(title_size).max_w_full().child(title),
                    meta: Some(skeleton_line(theme.text(META)).child(meta)),
                    actions: Some(Actions::known(actions, ACTION_SKELETON)),
                    tools: None,
                    span,
                }
                .place(&pose, &folding, window, cx),
                None => column
                    .children(eyebrow)
                    .child(skeleton_line(title_size).child(title))
                    .child(skeleton_line(theme.text(META)).child(meta))
                    .child(div().pt(ACTIONS_LIFT).child(actions)),
            };
            return row.child(cover).child(placeholder);
        }

        row.when_some(self.pin, |hero, pin| hero.pin(pin))
            .child({
                let preview = self.cover_preview;
                let artwork = |url| {
                    Artwork::new(url)
                        .size(art)
                        .corner_radius(radius)
                        .animated(true)
                        .when(self.circle, Artwork::circle)
                        .when_some(self.fallback.clone(), Artwork::fallback)
                        .when(self.accent, Artwork::accent)
                        // A folding cover keeps the decode it stands at rest with.
                        .when(pose.is_some(), |artwork| artwork.sampled_at(resting))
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
                    None => match (self.cover, self.glyph, self.stand_in) {
                        (Some(cover), Some(glyph), _) => {
                            ui::marked(artwork(Some(cover)), art, radius, glyph, cx)
                        }
                        (None, _, Some(stand_in)) => stand_in(art),
                        (cover, ..) => artwork(cover).into_any_element(),
                    },
                };
                // A placeholder tile is see-through, so over a banner the page colour under it
                // keeps the banner from showing through.
                let artwork = div()
                    .map(|this| match self.circle {
                        true => this.rounded_full(),
                        false => this.smooth(radius),
                    })
                    .when(self.shadowed, |this| this.bg(theme.background))
                    .child(artwork);
                let cover = div()
                    .flex_none()
                    .when_some(pose, |this, pose| this.mt(pose.cover_top))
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .id((self.id.clone(), "title"))
                            .role(Role::Heading)
                            .aria_level(1)
                            .aria_label(self.title.clone())
                            .min_w_0()
                            .when_some(shadow, |this, shadow| this.text_shadow(shadow))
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
                let meta = |meta: HeroMetaStrip| {
                    div()
                        .when_some(shadow, |this, shadow| this.text_shadow(shadow))
                        .child(meta)
                };
                match pose {
                    Some(pose) => {
                        let actions = (!self.actions.is_empty()).then(|| {
                            Actions::measured(
                                self.actions,
                                (self.id.clone(), "hero-actions-width"),
                                window,
                                cx,
                            )
                        });
                        Column {
                            eyebrow,
                            title,
                            meta: self
                                .meta
                                .map(|strip| meta(strip.one_line(SHADOW_ROOM).sunk(pose.sunk))),
                            actions,
                            tools: self.tools.map(|tools| {
                                Tools::measured(
                                    tools,
                                    (self.id.clone(), "hero-tools-width"),
                                    window,
                                    cx,
                                )
                            }),
                            span,
                        }
                        .place(&pose, &folding, window, cx)
                    }
                    None => column
                        .children(eyebrow)
                        .child(title)
                        .children(self.meta.map(meta))
                        .when(!self.actions.is_empty() || self.tools.is_some(), |column| {
                            let actions = self.actions.into_iter().map(|action| action.element);
                            column.child(
                                div()
                                    .pt(ACTIONS_LIFT)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(action_row(actions))
                                    .children(self.tools),
                            )
                        }),
                }
            })
    }
}

/// Which lines a hero's text column stands besides its title.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lines {
    eyebrow: bool,
    meta: bool,
    actions: bool,
}

/// The sizes a folding hero moves between: at 0 its look at rest, the text column standing on
/// the cover's foot with the actions last, and at 1 a compact header that stands its cover as a
/// table row does, the title and the meta stacked beside it and the actions at the right edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Folding {
    /// The cover's side at rest.
    cover: Pixels,
    /// How tall the cover and the text beside it stand at rest, the taller of the two.
    rest: Pixels,
    /// The room under the cover at rest.
    foot: Pixels,
    /// The space between the cover and the text at rest.
    gap: Pixels,
    /// The cover's side compact, a table row's cover.
    thumb: Pixels,
    /// The space between the cover and the text compact.
    thumb_gap: Pixels,
    /// The padding above and below the compact header's content.
    pad: Pixels,
    /// How tall the compact header's content stands, the tallest of its cover, actions and text.
    inner: Pixels,
    /// The cover's corner radius at rest and compact.
    radius: (Pixels, Pixels),
    /// The title's text size at rest and compact.
    title: (Pixels, Pixels),
    /// The height of the title's line at rest and compact.
    title_line: (Pixels, Pixels),
    /// How far the text at rest stands below where the lines stacked on the actions would put
    /// it, to land on the pixel a column of them lands on.
    settle: Pixels,
    /// The height of the meta line.
    small: Pixels,
    /// The height of the actions.
    control: Pixels,
    /// The space between the lines of the text at rest.
    spacing: Pixels,
    /// The extra room above the actions at rest.
    lift: Pixels,
    /// How far above the cover's foot the text and its actions stand at rest, nothing without
    /// actions.
    raise: Pixels,
    /// The space the text leaves before the actions where they stand beside it.
    aside: Pixels,
    lines: Lines,
    /// How many device pixels a logical one spans.
    scale: f32,
}

/// A folding hero at one point of its fold. Placements are measured from the top of the
/// `art` tall box the text and actions stand in.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    /// The whole hero's height, its padding included.
    height: Pixels,
    pad_top: Pixels,
    pad_bottom: Pixels,
    /// The height of the box the cover, text and actions stand in.
    art: Pixels,
    /// The cover's side, how far below the box's top it stands and its corner radius.
    cover: Pixels,
    cover_top: Pixels,
    radius: Pixels,
    /// The space between the cover and the text.
    gap: Pixels,
    title_size: Pixels,
    title_line: Pixels,
    title_top: Pixels,
    /// Whether the title is between its resting and compact sizes and has to draw unhinted.
    scaling: bool,
    meta_top: Pixels,
    /// How opaque the actions under the meta stand, and where. They stand nowhere at 0.
    below: f32,
    below_top: Pixels,
    /// How opaque the actions of the compact header stand, and where. They stand nowhere at 0.
    edge: f32,
    edge_top: Pixels,
    /// Where the list's tools stand on their way up from the line of the actions under the meta.
    tools_top: Pixels,
    /// Which row of actions the hero is far enough for, 0 for the one under the meta and 1 for
    /// the compact header's.
    compact: f32,
    /// How much of the room the actions at the right edge take the text gives up, from 0 while
    /// they stand nowhere to 1 before they start to show.
    beside: f32,
    /// How much wider the text column stands than at rest, as the cover and its gap shrink.
    grown: Pixels,
    /// How opaque the eyebrow stands, and how far above the box's foot. It drifts up as it fades.
    eyebrow: f32,
    eyebrow_foot: Pixels,
    /// How strong the text shadows still are.
    shade: f32,
    /// How far the lead of the meta line has sunk into the facts after it.
    sunk: f32,
}

impl Pose {
    /// The places that stand on whole device pixels at either end of a fold.
    const PLACES: [fn(&mut Self) -> &mut Pixels; 7] = [
        |pose| &mut pose.cover_top,
        |pose| &mut pose.title_top,
        |pose| &mut pose.meta_top,
        |pose| &mut pose.below_top,
        |pose| &mut pose.edge_top,
        |pose| &mut pose.tools_top,
        |pose| &mut pose.eyebrow_foot,
    ];

    /// The pose with the trade between its two rows of actions `level` of the way to compact. The
    /// scroll takes a row away, but a wheel folds the hero within a few frames, too few for
    /// anything to come in smoothly. The row that comes therefore takes its own time.
    fn traded(self, level: f32) -> Self {
        let shown = |level: f32| smoothstep((level - TRADE_LEAD) / (1. - TRADE_LEAD));
        Self {
            below: self.below.min(shown(1. - level)),
            edge: self.edge.min(shown(level)),
            ..self
        }
    }
}

/// The parts of a folding hero's text column, which it places for a pose.
struct Column {
    eyebrow: Option<Div>,
    title: Div,
    meta: Option<Div>,
    actions: Option<Actions>,
    tools: Option<Tools>,
    /// How wide the column stands, which it reports once laid out.
    span: Entity<Span>,
}

/// One of a hero's buttons.
struct Action {
    element: AnyElement,
    /// Whether the compact header leaves the button out, see [`PageHero::resting_actions`].
    resting: bool,
}

impl Action {
    fn lasting(element: impl IntoElement) -> Self {
        Self {
            element: element.into_any_element(),
            resting: false,
        }
    }

    fn resting(element: impl IntoElement) -> Self {
        Self {
            resting: true,
            ..Self::lasting(element)
        }
    }
}

/// What a folding hero knows about its text column from the last frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Span {
    /// How wide the column stands, and how wide it would at rest.
    now: Option<Pixels>,
    rest: Option<Pixels>,
    /// Whether Play goes without its label.
    bare: bool,
}

/// How wide a row stands under the meta and at the right edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Spans {
    below: Option<Pixels>,
    edge: Option<Pixels>,
}

/// A folding hero's buttons, and how wide their row stands.
struct Actions {
    buttons: Vec<Action>,
    /// How wide the row stands at the right edge, unknown until a row has been laid out once.
    width: Option<Pixels>,
    /// How wide the row stands under the meta.
    below: Option<Pixels>,
    /// How much wider the row under the meta stands than the one at the edge.
    dropped: Pixels,
    /// Where the row reports its width once laid out, when it is not known up front.
    measured: Option<Entity<Spans>>,
}

/// The controls of the list under a folding hero, and how wide they stand.
struct Tools {
    toolbar: Entity<Toolbar>,
    width: Option<Pixels>,
    measured: Entity<Option<Pixels>>,
}

impl Folding {
    /// The fold of a hero that stands `lines` beside a cover `cover` across at rest.
    fn of(lines: Lines, cover: Pixels, window: &Window, theme: &Theme) -> Self {
        let metrics = theme.metrics;
        let rem = window.rem_size();
        let spacing = LINE_GAP.to_pixels(rem);
        let lift = ACTIONS_LIFT.to_pixels(rem);
        let raise = match lines.actions {
            true => ACTIONS_RAISE.to_pixels(rem),
            false => Pixels::ZERO,
        };
        let small = line(theme.text(META), window);
        let eyebrow = line(theme.text(Text::Small), window);
        let display = theme.text(Text::Display);
        let title = match lines.meta {
            // A title with a line under it takes a row title's size, so the two lines stand as
            // tall as the cover beside them.
            true => theme.text(Text::Heading),
            false => theme.text(Text::Large),
        };
        let title_line = (line(display, window), line(title, window));
        let stack = title_line.1
            + match lines.meta {
                true => small,
                false => Pixels::ZERO,
            };
        // At rest the text stands as a column of its own, one line after another.
        let column = [
            lines.eyebrow.then_some(eyebrow),
            Some(title_line.0),
            lines.meta.then_some(small),
            lines.actions.then_some(lift + metrics.control),
        ]
        .into_iter()
        .flatten()
        .fold(-spacing, |column, line| column + spacing + line);
        let mut folding = Self {
            cover,
            rest: snapped(cover.max(column + raise), window),
            foot: snapped(COVER_FOOT.to_pixels(rem), window),
            gap: window.pixel_snap(COVER_GAP.to_pixels(rem)),
            thumb: window.pixel_snap(metrics.table_thumb),
            thumb_gap: window.pixel_snap(metrics.pad * 1.5),
            pad: snapped(metrics.pad * 1.25, window),
            inner: snapped(metrics.table_thumb.max(metrics.control).max(stack), window),
            radius: (
                theme.cover_radius(cover),
                theme.cover_radius(metrics.table_thumb),
            ),
            title: (display, title),
            title_line,
            settle: Pixels::ZERO,
            small,
            control: metrics.control,
            spacing,
            lift,
            raise,
            aside: metrics.pad * 2.,
            lines,
            scale: window.scale_factor(),
        };
        // A column rounds the edges it stacks up to the nearest pixel, while a length set by hand
        // rounds a half toward zero, so the text takes the column's pixel before it is placed.
        let resting = folding.title_tops().0;
        folding.settle = snapped(resting, window) - resting;
        folding
    }

    fn heights(&self) -> FoldHeights {
        FoldHeights {
            rest: self.rest + self.foot,
            pad: self.pad,
            compact: self.inner + self.pad * 2.,
        }
    }

    /// The space between the title and the meta compact, where the two lines fill the height
    /// the cover stands.
    fn meta_gap(&self) -> Pixels {
        (self.inner - self.title_line.1 - self.small).max(Pixels::ZERO)
    }

    /// Where the title's line starts at rest and compact. At rest the actions stand just
    /// off the foot, the meta above them and the title above that; compact, the title and the meta stand
    /// in the middle beside the cover.
    fn title_tops(&self) -> (Pixels, Pixels) {
        let actions = match self.lines.actions {
            true => self.control + self.lift + self.spacing,
            false => Pixels::ZERO,
        };
        let (rest_meta, compact_meta) = match self.lines.meta {
            true => (self.small + self.spacing, self.meta_gap() + self.small),
            false => (Pixels::ZERO, Pixels::ZERO),
        };
        (
            self.rest - self.raise - actions - rest_meta - self.title_line.0 + self.settle,
            (self.inner - self.title_line.1 - compact_meta) / 2.,
        )
    }

    /// The hero `progress` of the way through its fold, keeping `above` of room over its cover
    /// at rest. The sizes that make its height move in step with the progress, which follows the
    /// scroll, so the hero's foot stays on the content below it; the type and the places it
    /// settles into ease in and out. The actions under the meta are gone before those at the
    /// right edge come, so only one row of them ever stands.
    ///
    /// Every part stands on whole device pixels at either end. gpui keeps a moving part as far off
    /// the grid as it was when it started and eases it on only once it stops, so one that started
    /// or ended between pixels would still creep after the page has landed.
    fn at(&self, progress: f32, above: Pixels) -> Pose {
        let [rest, compact] = [0., 1.].map(|end| self.between(end, above));
        let mut pose = self.between(progress, above);
        for place in Pose::PLACES {
            let [rest, compact] = [rest, compact].map(|mut end| {
                let at = *place(&mut end);
                self.whole(at) - at
            });
            *place(&mut pose) += lerp(rest, compact, progress.clamp(0., 1.));
        }
        pose
    }

    /// The whole device pixel gpui lays the length `at` out on, which takes a half toward zero.
    fn whole(&self, at: Pixels) -> Pixels {
        let device = at.as_f32() * self.scale;
        px((device.abs() - 0.5).ceil().copysign(device) / self.scale)
    }

    /// The hero `progress` of the way through its fold, before [`Self::at`] stands its ends on
    /// whole pixels.
    fn between(&self, progress: f32, above: Pixels) -> Pose {
        let linear = progress.clamp(0., 1.);
        let eased = smoothstep(linear);
        let art = lerp(self.rest, self.inner, linear);
        let cover = lerp(self.cover, self.thumb, linear);
        let gap = lerp(self.gap, self.thumb_gap, linear);
        let pad_top = lerp(above, self.pad, linear);
        let pad_bottom = lerp(self.foot, self.pad, linear);
        let title_size = lerp(self.title.0, self.title.1, eased);
        let title_line = lerp(self.title_line.0, self.title_line.1, eased);
        let (resting, middle) = self.title_tops();
        let title_top = lerp(resting, middle, eased);
        let meta_top = title_top + title_line + lerp(self.spacing, self.meta_gap(), eased);
        let text_bottom = match self.lines.meta {
            true => meta_top + self.small,
            false => title_top + title_line,
        };
        let leaving = smoothstep(linear / ACTIONS_OUT);
        let coming = smoothstep((linear - ACTIONS_IN) / ACTIONS_IN_SPAN);
        let fade = smoothstep(linear / EYEBROW_FADE);
        // The actions stand off the foot at rest, where the text's settle does not reach.
        let below_top = text_bottom - self.settle * (1. - eased)
            + self.spacing
            + self.lift * (1. - ACTIONS_CLOSE * leaving)
            - ACTIONS_DRIFT * leaving;
        let edge_top = (art - self.control) / 2.;
        // The tools ease from the place of the actions at rest straight to the one compact, since
        // a path that followed the actions on their way out would bend halfway up.
        let tools_low = resting + self.title_line.0 - self.settle
            + match self.lines.meta {
                true => self.spacing + self.small,
                false => Pixels::ZERO,
            }
            + self.spacing
            + self.lift;
        let tools_high = (self.inner - self.control) / 2.;
        Pose {
            height: pad_top + art + pad_bottom,
            pad_top,
            pad_bottom,
            art,
            cover,
            cover_top: lerp(
                self.rest - self.cover,
                (self.inner - self.thumb) / 2.,
                linear,
            ),
            radius: lerp(self.radius.0, self.radius.1, linear),
            gap,
            title_size,
            title_line,
            title_top,
            scaling: linear > 0. && linear < 1. && self.title.0 != self.title.1,
            meta_top,
            below: 1. - leaving,
            below_top,
            edge: coming,
            edge_top,
            tools_top: lerp(tools_low, tools_high, eased),
            compact: f32::from(linear > TRADE),
            beside: smoothstep(linear / ACTIONS_IN),
            grown: (self.cover - cover) + (self.gap - gap),
            eyebrow: 1. - fade,
            eyebrow_foot: art - title_top + self.spacing + EYEBROW_DRIFT * fade,
            shade: 1. - smoothstep(linear / SHADOW_FADE),
            sunk: smoothstep(linear),
        }
    }
}

impl Column {
    /// Stands the parts where `pose` puts them, the text at the left, which keeps clear of the
    /// actions wherever they stand at the right edge.
    fn place(self, pose: &Pose, folding: &Folding, window: &Window, cx: &App) -> Div {
        let edge = self
            .actions
            .as_ref()
            .map_or(Pixels::ZERO, |actions| actions.width.unwrap_or_default());
        let overhang = tools_overhang(folding.control);
        // The tools as they stand now, an open search field included, and without it.
        let (tools, closed) = match &self.tools {
            Some(tools) => {
                let now = tools.width.unwrap_or_default();
                let closed = tools.toolbar.read(cx).closed(window).unwrap_or(now);
                match closed > Pixels::ZERO {
                    true => (now - overhang, closed - overhang + folding.aside / 2.),
                    false => (Pixels::ZERO, Pixels::ZERO),
                }
            }
            None => (Pixels::ZERO, Pixels::ZERO),
        };
        // The actions keep their place in the compact header while the search field covers it.
        let edge_right = folding.whole(closed);
        let taken = match self.actions.is_some() {
            true => tools.max(edge_right + edge),
            false => tools,
        };
        let beside = match taken > Pixels::ZERO {
            true => (taken + folding.aside) * pose.beside,
            false => Pixels::ZERO,
        };
        let (mut pose, reversed) = (*pose, self.tools.is_none());
        if let Some(tools) = &self.tools {
            let toolbar = tools.toolbar.read(cx);
            if let Some(span) = self.span.read(cx).now {
                let whole = span + overhang;
                let below = self.actions.as_ref().and_then(|actions| actions.below);
                toolbar.fit_in(ToolbarRoom {
                    beside: match (below, pose.below > 0.) {
                        (Some(below), true) => whole - below - folding.aside,
                        (Some(_), false) => Pixels::ZERO,
                        (None, _) => whole,
                    },
                    whole,
                    spare: TITLE_ROOM * pose.beside,
                });
            }
            pose.below *= toolbar.beside();
            pose.edge *= toolbar.clearance();
        }
        let (span, grown) = (self.span, pose.grown);
        // gpui snaps a text element's line height to whole device pixels, which shifts its
        // baseline by half the rounding error. Counter that shift while the title scales.
        let title_shift = match pose.scaling {
            true => (pose.title_line - line(pose.title_size, window)) / 2.,
            false => Pixels::ZERO,
        };
        let room = folding.whole(SHADOW_ROOM);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h(pose.art)
            .line_height(relative(LEADING))
            // The eyebrow keeps its place while it is out of sight, since one that came back
            // halfway through a fold would start between pixels.
            .children(self.eyebrow.map(|eyebrow| {
                eyebrow
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(pose.eyebrow_foot)
                    .opacity(pose.eyebrow)
                    .when(pose.eyebrow <= 0., |this| this.invisible())
            }))
            // Opting out on an inset wrapper whose own origin stays on the grid keeps the title's
            // fractional top and unhinted outlines off the grid for the whole fold.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .when(pose.scaling, |this| this.pixel_snap(false))
                    .child(
                        self.title
                            .absolute()
                            .top(pose.title_top + title_shift)
                            .left_0()
                            .right(beside),
                    ),
            )
            .children(self.meta.map(|meta| {
                div()
                    .absolute()
                    .top(pose.meta_top - room)
                    .left(-room)
                    .right(beside)
                    .h(folding.small + room * 2.)
                    .child(meta.size_full())
            }))
            .children(
                self.actions
                    .map(|actions| actions.place(&pose, edge_right, reversed)),
            )
            // The last tool's icon, rather than the room around it, ends on the list's edge.
            .children(self.tools.map(|tools| {
                tools
                    .place(folding.control)
                    .top(pose.tools_top)
                    .right(-overhang)
            }))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let (now, rest) = (bounds.size.width, bounds.size.width - grown);
                        let kept = *span.read(cx);
                        let laid = Span {
                            now: Some(now),
                            rest: Some(rest.round()),
                            ..kept
                        };
                        if kept != laid {
                            span.update(cx, |span, cx| {
                                *span = laid;
                                cx.notify();
                            });
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }
}

impl Tools {
    /// Tools whose width is kept under `key`, so the text makes way for them.
    fn measured(
        toolbar: Entity<Toolbar>,
        key: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let measured = window.use_keyed_state(key, cx, |_, _| None);
        Self {
            toolbar,
            width: *measured.read(cx),
            measured,
        }
    }

    /// The tools in a row `height` tall, which reports its width.
    fn place(self, height: Pixels) -> Div {
        let measured = self.measured;
        div()
            .absolute()
            .h(height)
            .flex()
            .items_center()
            .child(self.toolbar)
            .on_children_prepainted(move |bounds, _, cx| {
                let laid = bounds.first().map(|bounds| bounds.size.width);
                if laid.is_some() && *measured.read(cx) != laid {
                    measured.update(cx, |width, cx| {
                        *width = laid;
                        cx.notify();
                    });
                }
            })
    }
}

impl Actions {
    /// Buttons whose row reports its width to the state kept under `key`, so the text makes way
    /// for it by as much from the next frame on.
    fn measured(
        buttons: Vec<Action>,
        key: impl Into<ElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let measured = window.use_keyed_state(key, cx, |_, _| Spans::default());
        let spans = *measured.read(cx);
        // Every button that stays behind is an icon on its own, as wide as it is tall.
        let resting = buttons.iter().filter(|action| action.resting).count() as f32;
        let step = cx.theme().metrics.control + ACTION_GAP.to_pixels(window.rem_size());
        let dropped = step * resting;
        Self {
            buttons,
            width: spans
                .below
                .map(|width| (width - dropped).max(Pixels::ZERO))
                .or(spans.edge),
            below: spans.below,
            dropped,
            measured: Some(measured),
        }
    }

    /// One element `width` wide standing in for the buttons, as a skeleton does.
    fn known(element: impl IntoElement, width: Pixels) -> Self {
        Self {
            buttons: vec![Action::lasting(element)],
            width: Some(width),
            below: Some(width),
            dropped: Pixels::ZERO,
            measured: None,
        }
    }

    /// Stands the row where `pose` puts it: under the meta in its own order near rest, or
    /// centred in the compact header near compact, `right` off its right edge. In between it stands
    /// unseen under the meta, since a row that came back halfway through a fold would start
    /// between pixels. A row the text has not made way for yet, since it was never measured,
    /// stands unseen for the frame it takes. A `reversed` row ends in its first button there.
    fn place(self, pose: &Pose, right: Pixels, reversed: bool) -> Div {
        let edge = pose.edge > 0.;
        let dropped = self.dropped;
        let (row, alpha) = match edge {
            false => (
                div()
                    .absolute()
                    .left_0()
                    .top(pose.below_top)
                    .child(action_row(
                        self.buttons.into_iter().map(|action| action.element),
                    )),
                pose.below,
            ),
            true => (
                div().absolute().right(right).top(pose.edge_top).child({
                    let mut buttons: Vec<_> = self
                        .buttons
                        .into_iter()
                        .filter(|action| !action.resting)
                        .map(|action| action.element)
                        .collect();
                    if reversed {
                        buttons.reverse();
                    }
                    action_row(buttons)
                }),
                match self.width {
                    Some(_) => pose.edge,
                    None => 0.,
                },
            ),
        };
        let row = row
            .when(alpha < 1., |row| row.opacity(alpha))
            .when(alpha <= 0., |row| row.invisible());
        match self.measured {
            Some(measured) => row.on_children_prepainted(move |bounds, _, cx| {
                let Some(bounds) = bounds.first() else {
                    return;
                };
                let laid = bounds.size.width;
                // The row not on show follows the one that is, since they hold the same buttons
                // but for those that stay behind.
                let spans = match edge {
                    true => Spans {
                        below: Some(laid + dropped),
                        edge: Some(laid),
                    },
                    false => Spans {
                        below: Some(laid),
                        edge: Some((laid - dropped).max(Pixels::ZERO)),
                    },
                };
                if *measured.read(cx) != spans {
                    measured.update(cx, |kept, cx| {
                        *kept = spans;
                        cx.notify();
                    });
                }
            }),
            None => row,
        }
    }
}

/// A hero's buttons side by side, in the order given.
fn action_row(buttons: impl IntoIterator<Item = AnyElement>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(ACTION_GAP)
        .children(buttons)
}

/// How far a row of tools `control` tall reaches past the edge its last icon ends on.
pub(crate) fn tools_overhang(control: Pixels) -> Pixels {
    (control - TOOL_ICON) / 2.
}

/// The height of one line of text at `size`, on the device pixel the text system lays it out
/// on, so a folding hero at rest stands its lines where a column of them would.
fn line(size: Pixels, window: &Window) -> Pixels {
    window.pixel_snap(size * LEADING)
}

fn lerp(from: Pixels, to: Pixels, progress: f32) -> Pixels {
    from + (to - from) * progress
}

/// A row as tall as one line of text at `size`, so the skeleton bar inside it takes the room of
/// the text it stands in for and the hero keeps its layout once the page loads.
fn skeleton_line(size: Pixels) -> Div {
    div().flex().items_center().h(size * LEADING)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::stage::Fold;
    use ui::Rounding;

    /// A hero's fold at the default text size, with an eyebrow and actions, with or without a
    /// meta line.
    fn folding(meta: bool) -> Folding {
        Folding {
            cover: px(192.),
            rest: px(192.),
            foot: px(24.),
            gap: px(28.),
            thumb: px(36.),
            thumb_gap: px(12.),
            pad: px(10.),
            inner: px(36.),
            radius: (px(18.), px(8.)),
            title: (
                px(30.),
                match meta {
                    true => px(16.),
                    false => px(19.),
                },
            ),
            // the lines snapped to the pixel the text system lays them out on
            title_line: (
                px(37.),
                match meta {
                    true => px(20.),
                    false => px(24.),
                },
            ),
            settle: px(0.),
            small: px(16.),
            control: px(32.),
            spacing: px(6.),
            lift: px(16.),
            raise: px(8.),
            aside: px(16.),
            lines: Lines {
                eyebrow: true,
                meta,
                actions: true,
            },
            scale: 1.,
        }
    }

    fn steps() -> impl Iterator<Item = f32> {
        (0..=1000).map(|step| step as f32 / 1000.)
    }

    fn near(a: Pixels, b: Pixels) -> bool {
        (a - b).abs() < px(0.001)
    }

    #[test]
    fn the_folding_height_follows_the_progress_in_step() {
        for meta in [true, false] {
            let folding = folding(meta);
            let heights = folding.heights();
            assert_eq!((heights.rest, heights.compact), (px(216.), px(56.)));
            let resting = heights.resting(px(24.));
            assert_eq!((resting.start, resting.height), (px(14.), px(226.)));
            let shrink = resting.height - heights.compact;
            for progress in steps() {
                let pose = folding.at(progress, resting.above);
                assert!(near(pose.height, resting.height - shrink * progress));
                assert!(pose.cover_top + pose.cover <= pose.art + px(0.001));
            }
        }
    }

    #[test]
    fn at_rest_the_hero_stands_as_a_column_of_its_own() {
        // the eyebrow, the title, the meta and the actions, one under another just off the foot
        let meta = folding(true);
        let rest = meta.at(0., meta.pad);
        assert_eq!(
            (rest.art, rest.cover, rest.cover_top, rest.pad_top),
            (px(192.), px(192.), px(0.), px(10.))
        );
        assert_eq!(rest.below_top + meta.control + meta.raise, rest.art);
        assert!(near(rest.meta_top + meta.small + px(22.), rest.below_top));
        assert!(near(
            rest.title_top + rest.title_line + px(6.),
            rest.meta_top
        ));
        assert_eq!((rest.below, rest.edge, rest.beside), (1., 0., 0.));
        assert_eq!((rest.eyebrow, rest.shade, rest.grown), (1., 1., px(0.)));
        // the list's tools stand on the line of the actions
        assert_eq!((rest.tools_top, rest.compact), (rest.below_top, 0.));

        // without a meta the title stands right above the actions, as it always did
        let bare = folding(false).at(0., px(10.));
        assert!(near(
            bare.title_top + bare.title_line + px(22.),
            bare.below_top
        ));

        // a text column taller than the cover stands it on the same foot
        let tall = Folding {
            rest: px(202.),
            ..folding(true)
        };
        let rest = tall.at(0., px(10.));
        assert_eq!(rest.cover_top + rest.cover, rest.art);
        assert_eq!(rest.below_top + tall.control + tall.raise, rest.art);
    }

    #[test]
    fn compact_the_hero_stands_as_a_row() {
        let meta = folding(true);
        let folded = meta.at(1., meta.pad);
        assert_eq!((folded.art, folded.cover), (px(36.), px(36.)));
        assert_eq!(
            (folded.pad_top, folded.cover_top, folded.pad_bottom),
            (px(10.), px(0.), px(10.))
        );
        // the title and the meta fill the cover's height, as a row's two lines do
        assert_eq!(folded.title_top, px(0.));
        assert!(near(folded.meta_top + meta.small, folded.art));
        // the actions stand in the middle against the right edge, the text clear of them
        assert_eq!(folded.edge_top, px(2.));
        assert_eq!((folded.below, folded.edge, folded.beside), (0., 1., 1.));
        assert_eq!((folded.tools_top, folded.compact), (folded.edge_top, 1.));
        assert_eq!((folded.eyebrow, folded.shade), (0., 0.));
        assert_eq!(folded.grown, px(172.));

        let bare = folding(false).at(1., px(10.));
        assert!(near(bare.title_top * 2. + bare.title_line, bare.art));
    }

    #[test]
    fn only_one_row_of_actions_ever_stands() {
        for meta in [true, false] {
            let folding = folding(meta);
            for progress in steps() {
                let pose = folding.at(progress, folding.pad);
                assert!(!(pose.below > 0. && pose.edge > 0.), "{progress}");
                assert_eq!(pose.below > 0., progress < ACTIONS_OUT, "{progress}");
                assert_eq!(pose.edge > 0., progress > ACTIONS_IN, "{progress}");
                // the text has made way before any button at the right edge shows
                if pose.edge > 0. {
                    assert_eq!(pose.beside, 1., "{progress}");
                }
            }
            // reduced motion only ever stands the hero at either end, each with its row whole
            assert_eq!(folding.at(0., folding.pad).below, 1.);
            assert_eq!(folding.at(1., folding.pad).edge, 1.);
        }
    }

    #[test]
    fn a_trade_never_shows_a_row_the_scroll_took_away() {
        let folding = folding(true);
        for progress in steps() {
            let pose = folding.at(progress, folding.pad);
            for level in steps().step_by(50) {
                let traded = pose.traded(level);
                assert!(traded.below <= pose.below && traded.edge <= pose.edge);
            }
        }
        // a trade that is over leaves either end as it stands
        for end in [0., 1.] {
            let pose = folding.at(end, folding.pad);
            assert_eq!(pose.traded(end), pose);
        }
    }

    #[test]
    fn the_actions_under_the_meta_stay_inside_the_hero_as_they_leave() {
        for meta in [true, false] {
            let folding = folding(meta);
            for progress in steps() {
                let pose = folding.at(progress, folding.pad);
                if pose.below == 0. {
                    continue;
                }
                let text = match meta {
                    true => pose.meta_top + folding.small,
                    false => pose.title_top + pose.title_line,
                };
                assert!(pose.below_top >= text, "{progress}");
                assert!(
                    pose.below_top + folding.control <= pose.art + pose.pad_bottom,
                    "{progress}"
                );
            }
        }
    }

    #[test]
    fn the_pinned_cover_rests_in_place_and_never_meets_the_top() {
        let folding = folding(true);
        let heights = folding.heights();
        // a page's top padding alone, under a banner's rise, and a page with less room than
        // the compact header's padding
        for top in [px(24.), px(80.), px(4.)] {
            let resting = heights.resting(top);
            // the hero's foot is where the room the page keeps for it ends
            assert_eq!(resting.start + resting.height, top + heights.rest);
            for step in 0..=1200 {
                let scroll = px(step as f32 / 4.);
                let fold = Fold::at(
                    scroll,
                    resting.start,
                    resting.height,
                    heights.compact,
                    false,
                );
                let pose = folding.at(fold.progress, resting.above);
                assert!(near(pose.height, fold.height));
                let cover = fold.top + pose.pad_top + pose.cover_top;
                if step == 0 {
                    assert_eq!(cover, top);
                }
                assert!(cover >= resting.above - px(0.001), "{scroll:?}");
                if fold.progress > 0. && top >= heights.pad {
                    // folding, the cover's top stays the compact header's padding down
                    assert!(near(cover, heights.pad), "{scroll:?}");
                }
            }
        }
    }

    #[test]
    fn a_square_cover_never_rounds_into_a_circle() {
        for rounding in Rounding::ALL {
            let mut theme = Theme::dark();
            theme.radius = rounding.radius();
            let folding = Folding {
                radius: (theme.cover_radius(px(192.)), theme.cover_radius(px(36.))),
                ..folding(true)
            };
            // well short of the half side that rounds a square into a circle
            for progress in steps() {
                let pose = folding.at(progress, folding.pad);
                assert!(pose.radius < pose.cover / 4., "{rounding:?} {progress}");
            }
        }
    }

    #[test]
    fn nothing_jumps_as_the_hero_folds() {
        for meta in [true, false] {
            let folding = folding(meta);
            let mut last = folding.at(0., folding.pad);
            for progress in steps().skip(1) {
                let pose = folding.at(progress, folding.pad);
                for (now, then) in [
                    (pose.title_top, last.title_top),
                    (pose.meta_top, last.meta_top),
                    (pose.below_top, last.below_top),
                    (pose.edge_top, last.edge_top),
                    (pose.tools_top, last.tools_top),
                    (pose.title_size, last.title_size),
                    (pose.radius, last.radius),
                    (pose.eyebrow_foot, last.eyebrow_foot),
                ] {
                    assert!((now - then).abs() < px(0.5), "{progress}");
                }
                for (now, then) in [
                    (pose.below, last.below),
                    (pose.edge, last.edge),
                    (pose.beside, last.beside),
                    (pose.eyebrow, last.eyebrow),
                    (pose.shade, last.shade),
                ] {
                    assert!((now - then).abs() < 0.05, "{progress}");
                }
                last = pose;
            }
        }
    }

    #[test]
    fn every_part_stands_on_whole_pixels_at_either_end() {
        let folding = Folding {
            scale: 1.25,
            ..folding(true)
        };
        for progress in [0., 1.] {
            let raw = folding.between(progress, folding.pad);
            let pose = folding.at(progress, folding.pad);
            for (index, place) in Pose::PLACES.into_iter().enumerate() {
                let (raw, at) = (*place(&mut raw.clone()), *place(&mut pose.clone()));
                let device = at.as_f32() * 1.25;
                assert!((device - device.round()).abs() < 0.001, "{index} {at:?}");
                assert!((at - raw).abs() <= px(0.401), "{index} {at:?} {raw:?}");
            }
        }
    }

    #[test]
    fn the_title_scales_unhinted_only_while_folding() {
        let folding = folding(true);
        assert!(!folding.at(0., folding.pad).scaling);
        assert!(!folding.at(1., folding.pad).scaling);
        for progress in steps().skip(1).take(999) {
            assert!(folding.at(progress, folding.pad).scaling, "{progress}");
        }
    }
}
