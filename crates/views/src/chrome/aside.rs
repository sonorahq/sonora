use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::Rc;
use std::{ops::Range, path::PathBuf};

use gpui::prelude::*;

use gpui::accesskit::{Role, Toggled};
use gpui::{
    Animation, AnimationExt as _, App, Bounds, BoxShadow, Context, Div, DragMoveEvent, Entity,
    ExternalPaths, FontWeight, MouseDownEvent, MouseUpEvent, Pixels, Point, Render, ScrollHandle,
    SharedString, Size, SpringConfig, SpringState, StyledText, Task, TextShadow,
    UniformListScrollHandle, Window, canvas, div, ease_in_out, px, relative, size, uniform_list,
};
use i18n::t;
use music::{Contributor, RadioSeed, Shape, Track, Voice};
use router::{Destination, LibraryTab, Link as _};
use state::{
    AppSettings, ListenMode, Lyrics, LyricsState, Network, Playback, PlaybackState, Queue,
    QueuePosition, QueueSections as Sections, QueueSlot as Slot, QueueView, RomanizationScripts,
    Shelf, SideTab, Sonora, Whence,
};
use ui::{
    ActiveTheme as _, Avatar, Button, Card, DraggedPin, Edge, Glowing as _, Initials, Motion,
    Motioned as _, PREFETCH_REACH, Perch, Pin, Pinnable as _, Popup, Scrollbar, Scroller, Spot,
    Springs, Tails as _, Text, Tipped as _, Vacancy, drop_gap, drop_marker, ease_out_cubic,
    ease_out_expo, eyebrow, faint, mix, prefetch, snapped, vacant,
};
use unicode_bidi::{BidiClass, Direction};

use crate::chrome::{Chrome, PlayerBar, section_label};
use crate::shared::menus::ItemMenu;
use crate::shared::pins::Pinned as _;
use crate::shared::{effects, quiet};

const QUEUE: &str = "queue";
/// How many text heights across the picture of whoever queued a song is.
const ADDER_FACE: f32 = 1.4;
const BULLET: SharedString = SharedString::new_static("·");
const FADE: f32 = 96.;
const REST: f32 = FADE * 0.75;
/// Blank rows after the last queued song, on top of the ones that clear the player bar.
const TAIL_ROWS: usize = 1;
const BLUR: f32 = 0.13;
const BACKGROUND_SINGING_BLUR: Pixels = px(0.75);
const VEIL: f32 = 0.3;
const HAZE: f32 = 0.45;
const VERSE_FADE: f32 = 1.25;
const PAST: f32 = 0.4;
const AHEAD: f32 = 0.6;
/// How wide the soft edge of the karaoke fill is, relative to the verse size.
const REVEAL: f32 = 1.2;
const ACTIVE_VERSE_GROWTH: Pixels = px(2.);
const FULLSCREEN_VERSE_GROWTH: Pixels = px(3.);
/// Space between phrases, relative to the resting verse size.
const VERSE_GAP: f32 = 0.6;
/// Vertical room around each phrase, relative to its resting text size.
const VERSE_PADDING: f32 = 0.15;
/// Side room around each phrase, relative to its resting text size. It is wider than
/// `VERSE_PADDING` because the line height and the space above capitals already pad the text
/// vertically, so the two read as equal.
const VERSE_SIDE_PADDING: f32 = 0.45;
/// How much larger than the lane text unsynced lyrics are set, while staying below a synced verse.
const PLAIN_LYRICS_GROWTH: f32 = 1.15;
// The largest window fullscreen lyrics keep their own size in. A larger one grows them by its
// share of this one, so a verse keeps its size relative to the window.
const LYRICS_FRAME: Size<Pixels> = size(px(1152.), px(648.));
// the most a large window grows fullscreen lyrics by
const LYRICS_FRAME_MOST: f32 = 2.;
const PIN: f32 = 0.3;
// how far a row falls behind, in verse sizes
const LAG: f32 = 24.;
// never past this share
const LAG_SHARE: f32 = 0.28;
// movement the last row skips
const LAG_TRAIL: f32 = 0.9;
// The first row's physical spring. Rows farther along the viewport keep the same damping ratio but
// use a lower natural frequency, producing the cascading iMessage-like settle.
const LAG_STAGGER: f32 = 0.35;
const LAG_LEAST: Pixels = px(0.05);
const LAG_STALL: f32 = 0.064;
/// Below this a blur is not worth a layer of its own. The smallest `HAZE_STEP` falls under it,
/// since a quarter of a pixel cannot be seen and every distinct blur costs a whole layer.
const HAZE_LEAST: Pixels = px(0.3);
/// The step a row's blur is rounded to. Neighbouring rows that land on the same step share one
/// offscreen layer in the renderer, where each distinct blur costs a layer of its own.
const HAZE_STEP: Pixels = px(0.25);
/// How far past the top and bottom of the lyrics view, as a share of its height, settled rows
/// are still laid out. Rows further out are spacers, and the margin keeps a row at an edge from
/// flipping between the two, which shapes its text again, as the sheet scrolls.
const SPARE_MARGIN: f32 = 0.25;
// How far a verse sinks while it is held.
const PRESSED: f32 = 0.955;
/// How blurred, relative to the verse size, a line that a better sheet rewrites comes in, clearing
/// as it fades in. Lines the better sheet reads the same keep still, so one that only adds word
/// timings changes nothing but the highlight.
const RESOLVE_BLUR: f32 = 0.2;
const SETTLE: std::time::Duration = std::time::Duration::from_secs(4);
/// How long the sheet may go undrawn before the song counts as having moved on without it. A
/// sheet that comes back later than this, to a verse more than one row from the one it left,
/// is put there at once rather than scrolled across everything it missed.
const AWAY: std::time::Duration = std::time::Duration::from_secs(1);
/// How far the place a put verse belongs may drift, in pixels, before the sheet is put again.
const PUT_REST: f32 = 0.5;
/// How long before the song ends a plain sheet scrolling along with it reaches its end.
const PLAIN_TAIL: std::time::Duration = std::time::Duration::from_secs(10);
/// How far a scrolling plain sheet may move between frames, in pixels, and still count as its
/// own step rather than the reader's scroll.
const PLAIN_REST: f32 = 0.5;
/// The longest step, in pixels, a plain sheet following the song takes at once. A longer one,
/// after a seek or a return to the song, glides there.
const PLAIN_STEP: f32 = 2.;
const INSTRUMENTAL_BREAK: std::time::Duration = std::time::Duration::from_secs(5);
/// How far apart two takes of a song's lyrics may end an instrumental break for it to count as the
/// same break, so lyrics that arrive while it plays keep its dots on screen.
const BREAK_SAME: std::time::Duration = std::time::Duration::from_secs(1);
/// How wide a dot of an instrumental break is, and how far apart two dots stand, against the
/// verse's text.
const DOT: f32 = 0.36;
const DOT_GAP: f32 = 0.32;
/// How far in from the text's edge the dots start, relative to the verse size. A letter is drawn a
/// little in from where it starts, so a dot set at that start would stand out past the text.
const DOT_INSET: f32 = 0.05;
/// The spring the room for the dots opens on as a break starts, quick to set out so the dots have
/// somewhere to stand almost at once. It closes on the same spring, let go `DOTS_CLOSING` before
/// the next line and hurried so it is shut as that line starts.
const DOTS_OPENING: SpringConfig = ui::spring(0.45, 0.);
const DOTS_CLOSING: std::time::Duration = std::time::Duration::from_millis(360);
/// How the dots come in, counted from when the room starts to open. The first springs up from
/// nothing at the text's edge after `DOT_APPEAR`, setting out at `DOT_GROWTH_SPEED` sizes a second
/// so it grows past its size before settling, and after `DOTS_SPIT` it spits the other two out of
/// its underside. Each shows over `DOT_SHOW` seconds and comes in `DOTS_BLURRED` of its width
/// blurred, clearing as it lands.
const DOT_APPEAR: std::time::Duration = std::time::Duration::from_millis(80);
const DOTS_SPIT: std::time::Duration = std::time::Duration::from_millis(130);
const DOT_GROWTH: SpringConfig = ui::spring(0.38, 0.5);
const DOT_GROWTH_SPEED: f32 = 6.;
const DOT_SHOW: f32 = 0.04;
const DOTS_BLURRED: f32 = 0.3;
/// How long, in seconds, the first dot takes to clear of its blur.
const DOT_CLEARING: f32 = 0.3;
/// The two spat dots set out `SPAT_FROM` below the row, relative to the verse size, moving along
/// at `SPAT_SPEED` steps a second and up at `SPAT_TOSS` verse sizes a second, while they grow from
/// `SPAT_SMALL` of their size over `SPAT_GROWTH` seconds. They stand up to `SPAT_STRETCH` wider
/// while fast. The first dot is pushed down at `SPIT_KICK` verse sizes a second as it lets them go.
const SPAT_FROM: f32 = -0.14;
const SPAT_SPEED: f32 = 9.;
const SPAT_TOSS: f32 = 3.;
const SPAT_SMALL: f32 = 0.25;
const SPAT_GROWTH: f32 = 0.35;
const SPAT_STRETCH: f32 = 0.07;
const SPIT_KICK: f32 = 1.2;
/// The chain of springs the dots hang on as they come in. Each settles over `CHAIN_SPAN` seconds
/// with `CHAIN_BOUNCE`, the first's `CHAIN_FIRST` as long, and every link down the chain takes
/// `CHAIN_SLOWER` longer, so each follows a moment after the one before. They all bounce alike,
/// so the last comes out as softly as the second rather than cracking like the end of a whip. The
/// chain is worked out `CHAIN_STEP` seconds at a time.
const CHAIN_SPAN: f32 = 0.44;
const CHAIN_BOUNCE: f32 = 0.25;
const CHAIN_FIRST: f32 = 0.8;
const CHAIN_SLOWER: f32 = 0.075;
const CHAIN_STEP: f32 = 1. / 600.;
/// How long after the break starts the sung colour sets out across the dots, once they are in.
const DOTS_HOLD: std::time::Duration = std::time::Duration::from_millis(500);
/// How long a breath of the dots lasts at most, fitted so whole breaths fill the break, and how
/// much larger they are at its peak, little enough that the row seems to breathe rather than pulse.
const BREATH_SPAN: std::time::Duration = std::time::Duration::from_millis(4000);
const BREATH: f32 = 0.06;
/// How high the dot being sung stands above the others, relative to the verse size.
const DOT_LIFT: f32 = 0.1;
/// How the dots leave: in one gesture over `DOTS_LEAVE`, ending `DOTS_GONE` before the next line
/// so it rises into an empty room, they go back into the first the way they came out of it.
const DOTS_LEAVE: std::time::Duration = std::time::Duration::from_millis(400);
const DOTS_GONE: std::time::Duration = std::time::Duration::from_millis(260);
/// As they start to leave all three crouch, sinking at `LEAVE_CROUCH` verse sizes a second, and
/// draw in, shrinking at `LEAVE_INHALE` sizes a second, while the far two lean back at
/// `LEAVE_LEAN` steps a second, the third `LEAVE_LEAN_FAR` again as hard. `LEAVE_HOP` seconds in
/// all three hop at `LEAVE_HOP_SPEED` verse sizes a second, each dot down the row
/// `LEAVE_HOP_GROWTH` harder than the first.
const LEAVE_CROUCH: f32 = 0.8;
const LEAVE_INHALE: f32 = 2.;
const LEAVE_LEAN: f32 = 4.;
const LEAVE_LEAN_FAR: f32 = 0.5;
const LEAVE_HOP: f32 = 0.04;
const LEAVE_HOP_SPEED: f32 = 3.2;
const LEAVE_HOP_GROWTH: f32 = 0.3;
/// Once they hop, the chain pulls each of the far two into the dot before it, along and up and
/// down alike, aiming `LEAVE_SINK` verse sizes under it so it goes back in from below and never
/// more than `LEAVE_PAST` steps past it. That pull settles over `LEAVE_PULL` seconds with
/// `LEAVE_PULL_BOUNCE`. Until they hop each is held at its height on a spring settling over
/// `LEAVE_HANG` seconds with `LEAVE_HANG_BOUNCE`, which also brings the first back down. Every
/// link down the chain takes `LEAVE_PULL_SLOWER` or `LEAVE_HANG_SLOWER` longer and bounces
/// `LEAVE_LOOSER` more.
const LEAVE_SINK: f32 = 0.1;
const LEAVE_PAST: f32 = 0.05;
const LEAVE_PULL: f32 = 0.3;
const LEAVE_PULL_BOUNCE: f32 = 0.2;
const LEAVE_PULL_SLOWER: f32 = 0.12;
const LEAVE_HANG: f32 = 0.4;
const LEAVE_HANG_BOUNCE: f32 = 0.3;
const LEAVE_HANG_SLOWER: f32 = 0.1;
const LEAVE_LOOSER: f32 = 0.06;
/// As they go each swells like a held breath, toward `LEAVE_SWELL` of its size and
/// `LEAVE_SWELL_STEP` more for each dot down the row, on a spring settling over `LEAVE_SIZE`
/// seconds with `LEAVE_SIZE_BOUNCE`. A far dot within `LEAVE_SWALLOW_ALONG` steps and
/// `LEAVE_SWALLOW` dot widths of the dot before it is swallowed: the first is kicked larger at
/// `LEAVE_GULP` sizes a second and swells `LEAVE_FULLER` further for each dot it holds. A far dot
/// shrinks to `LEAVE_SMALL` of its size as it closes in, blurring by up to `DOTS_BLURRED`.
const LEAVE_SWELL: f32 = 1.12;
const LEAVE_SWELL_STEP: f32 = 0.06;
const LEAVE_SIZE: f32 = 0.3;
const LEAVE_SIZE_BOUNCE: f32 = 0.55;
const LEAVE_SWALLOW_ALONG: f32 = 0.2;
const LEAVE_SWALLOW: f32 = 0.7;
const LEAVE_GULP: f32 = 5.;
const LEAVE_FULLER: f32 = 0.08;
const LEAVE_SMALL: f32 = 0.35;
/// `LEAVE_BURST` seconds before the dots are gone the first bursts: it is kicked larger at
/// `LEAVE_BURST_KICK` sizes a second and pulled to nothing on a spring settling over
/// `LEAVE_BURSTING` seconds, blurring by up to `LEAVE_BURST_BLUR` of its width and fading below
/// `LEAVE_FADE` of its size, and it is gone below `LEAVE_LAST`.
const LEAVE_BURST: f32 = 0.13;
const LEAVE_BURST_KICK: f32 = 3.;
const LEAVE_BURSTING: f32 = 0.18;
const LEAVE_BURST_BLUR: f32 = 0.35;
const LEAVE_FADE: f32 = 0.25;
const LEAVE_LAST: f32 = 0.02;
/// While they crouch the dots stand `LEAVE_SQUAT` wider than tall. Once they hop they stand up to
/// `LEAVE_TALL` taller when moving `LEAVE_RISING` verse sizes a second up or down, and a far dot
/// up to `LEAVE_STRETCH` wider when moving `LEAVE_FAST` steps a second along.
const LEAVE_SQUAT: f32 = 0.12;
const LEAVE_TALL: f32 = 0.22;
const LEAVE_RISING: f32 = 7.;
const LEAVE_STRETCH: f32 = 0.3;
const LEAVE_FAST: f32 = 20.;
// karaoke sweep ceiling
const KARAOKE_HZ: u32 = 45;
const KARAOKE_FRAME: std::time::Duration =
    std::time::Duration::from_nanos(1_000_000_000 / KARAOKE_HZ as u64);
const LANDING: f32 = 0.2;
/// How far a sung letter of a karaoke verse stands above its line, relative to the verse size.
const LETTER_RISE: f32 = 0.07;
/// The shortest time, in seconds, a word takes to rise. A word starts its rise the moment the
/// sweep reaches it, and a syllable held longer than this stretches its rise to match.
const RISE_LEAST: f32 = 1.1;
/// The finest step a rising word moves by, in device pixels, the eighth of a pixel its glyphs
/// are drawn at.
const RISE_STEP: f32 = 0.125;
/// A syllable held this long, in seconds, starts to glow, and one held `GLOW_LONG` glows fully.
/// The strength grows evenly in between.
const GLOW_SHORT: f32 = 0.6;
const GLOW_LONG: f32 = 1.2;
/// How strong the glow of a syllable held `GLOW_LONG` is.
const GLOW: f32 = 0.25;
/// How soft that glow is, relative to the verse size.
const GLOW_BLUR: f32 = 0.14;
/// The softest the glow gets however small the verse is, so the side panel's smaller text still
/// shows a halo past the edges of its letters.
const GLOW_BLUR_LEAST: Pixels = px(4.);
/// A syllable held this long, in seconds, brightens over the first half of its hold up to
/// `GLOW_MOST`.
const GLOW_LONGEST: f32 = 2.2;
const GLOW_MOST: f32 = 0.35;
/// How see-through a glowing letter turns at `GLOW_MOST`, so its glow shows through it the way
/// it does in Apple Music while its outline stays sharp.
const GLOW_SEE: f32 = 0.12;
/// The finest step, in pixels, the font size of a swollen letter or of a verse growing into the
/// lead moves by. Each step is drawn as text of its own, so a coarser step keeps fewer glyphs in
/// the atlas.
const SIZE_STEP: f32 = 0.125;
/// How long, in seconds, a glow takes to fade out once its syllable ends. A short syllable takes
/// at most a third of its length.
const GLOW_FADE: f32 = 0.4;
/// A syllable held this long, in seconds, starts to swell, and one held `SWELL_LONG` swells
/// fully. Shorter syllables keep their size.
const SWELL_SHORT: f32 = 1.5;
const SWELL_LONG: f32 = 2.5;
/// How much larger a fully swollen letter grows.
const SWELL: f32 = 0.1;
/// How far, relative to the verse size, a swollen word inside its row may reach past either of
/// its ends, so a long word grows less and never closes the space to its neighbours.
const SWELL_ROOM: f32 = 0.1;
/// How far below the middle of its line a letter's baseline sits, relative to the verse size. A
/// swollen letter grows up from its baseline.
const BASELINE: f32 = 0.35;
/// How long, in seconds, a swollen letter takes to settle back once its syllable ends.
const SWELL_SETTLE: f32 = 0.7;
/// How much of its syllable a swollen letter takes to grow.
const SWELL_GROW: f32 = 0.5;
/// How far into its syllable the last letter starts to grow, after the first. The letters'
/// growth overlaps so much that neighbours only ever differ a little in size.
const SWELL_SPREAD: f32 = 0.35;
/// How long, in seconds, the last letter of a swollen syllable waits after the first before it
/// settles back.
const SWELL_WAVE: f32 = 0.15;
/// How much faster than its song's usual pace the karaoke fill may run. A word timed faster
/// than this, often by a slip in the timings, is spread into the words after it instead of
/// flashing past.
const PACE_HEADROOM: f32 = 2.;
/// The pace limit never drops below this many letters a second, so a slow ballad still fills a
/// quick word at a natural speed.
const PACE_LEAST: f32 = 10.;
/// The furthest the fill may fall behind the singing while it keeps to the pace limit. A word
/// that would need more runs faster instead.
const PACE_LAG: std::time::Duration = std::time::Duration::from_millis(400);
/// How far past the ends of a karaoke row its outer slices reach, relative to the verse size, so
/// a glyph hanging over the start or end of the row is never clipped.
const SLICE_BLEED: f32 = 0.5;
// what a lane row actually takes, plus the gaps between lanes
const LANE_GAP_REM: f32 = 0.25;
const LANE_SLACK: f32 = 0.25;

/// A place in the sheet the pointer can be over: a verse, or the melody break
/// above it. They share a line index, so they need telling apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Warm {
    Verse(usize),
    Break(usize),
}

/// How near the pointer a spot is, and how far it has been pressed.
#[derive(Clone, Copy, Default)]
struct Touch {
    warmth: f32,
    depth: f32,
    waking: bool,
    settling: bool,
}

#[derive(Clone, Copy)]
struct Sung {
    karaoke: bool,
    lane: Pixels,
    scripts: Option<RomanizationScripts>,
    theme: ui::Theme,
    /// The colour of the sung letters, which are drawn over the line's own letters. It fades
    /// out rather than towards the line's colour, so a finished line looks like every other.
    karaoke_tint: gpui::Hsla,
    /// How far a fully risen letter stands above its line. It holds while the verse is sung and
    /// eases back to nothing once the verse is left behind.
    rise: Pixels,
    /// How many `RISE_STEP` steps `rise` spans, which rising letters are rounded to.
    rise_steps: f32,
    /// Whether long held syllables swell. It holds for a worded line with animations on, also
    /// while the line settles after it is left, so a swollen letter shrinks back on its own time.
    swell: bool,
    /// Whether the verse is drawn off the pixel grid and unhinted even where it stands still. A
    /// worded verse with animations on always is, since its words leave the grid as they rise,
    /// and a hinted word would change its look the moment the fill reaches it.
    off_grid: bool,
    /// Whether long held syllables glow, which only reads on light text with effects on.
    glow: bool,
    /// The most letters a second the karaoke fill may run through, worked out from the whole song.
    pace: f32,
    /// The size the verse is drawn at as a share of the size its rows were measured at. A verse
    /// not being led is drawn smaller than the active size its rows are measured for.
    fit: f32,
    /// The size the verse text is drawn at. A swollen word is drawn larger than this and scaled
    /// back down.
    size: Pixels,
    /// Whether the lyrics mostly read right to left, which puts the lead voice on the right.
    mirrored: bool,
}

/// How one verse is drawn outside the sheet, for a still picture of the lyrics such as the
/// settings preview. The sizes are the sheet's own, before an active verse grows.
#[derive(Clone, Copy)]
pub(crate) struct VerseLook {
    pub(crate) active: bool,
    /// The verse's text size and its romanized lane's.
    pub(crate) size: Pixels,
    pub(crate) lane: Pixels,
    pub(crate) karaoke: bool,
    pub(crate) scripts: Option<RomanizationScripts>,
    /// How far out of focus the verse sits, from 0 for sharp to 1 at the sheet's edge.
    pub(crate) haze: f32,
}

#[derive(Clone, Copy)]
struct RowLook {
    playing: bool,
    drop_line: Option<Edge>,
    /// Whether the row is a song someone queued by hand, which names who did when it is known.
    queued: bool,
    /// Whether the row is on another device, where local queue editing is disabled.
    remote: bool,
    /// Whether the provider mixed the song in as a recommendation.
    recommended: bool,
}

/// What a drop onto the queue carried: drag within the app, or files from another program.
enum Dragged<'a> {
    Pin(&'a DraggedPin),
    Paths(&'a [PathBuf]),
}

/// The credit under a sheet, resolved once for the answer it names and the language it was read
/// in, since the sheet redraws every frame while a song plays.
struct Credit {
    source: &'static str,
    writers: Vec<String>,
    language: i18n::Language,
    lines: CreditLines,
}

/// The lines of a sheet's credit: its source, the address that line opens when the source asks
/// for a link back, and its writers when named.
#[derive(Clone)]
struct CreditLines {
    from: SharedString,
    link: Option<&'static str>,
    by: Option<SharedString>,
}

/// What the height of a settled lyrics row depends on besides its own words. A row off screen is
/// drawn as a spacer of the height it was last laid out at, and only while none of this has
/// changed since then.
#[derive(Clone, Copy, PartialEq)]
struct SheetLayout {
    viewport: Size<Pixels>,
    width: Pixels,
    verse: Pixels,
    lane: Pixels,
    scripts: Option<RomanizationScripts>,
    rem: Pixels,
    scale: f32,
    font: u64,
}

/// Where the last pin of the now-playing heading asked the queue to rest, kept until it lands.
#[derive(Clone, Copy)]
struct Pinned {
    goal: Pixels,
    /// How many rows the queue listed when the pin was last applied.
    rows: usize,
    /// The offset gpui settled on after that, or `None` before the list has been laid out again.
    rested: Option<Pixels>,
    /// The scrollbar's nudge count at the pin, which moves once the reader scrolls themselves.
    nudges: u64,
}

#[derive(Clone)]
struct ContextMenuState {
    track: Track,
    revision: u64,
    position: Point<Pixels>,
}

pub(crate) struct Aside {
    queue: Entity<Queue>,
    playback: Entity<Playback>,
    lyrics: Entity<Lyrics>,
    settings: Entity<AppSettings>,
    tab: SideTab,
    verse_bar: Entity<Scrollbar>,
    followed: Option<usize>,
    nudges: u64,
    pinned: bool,
    nudged: Option<std::time::Instant>,
    verse_of: Option<String>,
    verse_take: u64,
    placing: bool,
    /// The verse the sheet was last put on without a glide, and the offset it was put at. While
    /// that verse is still the one followed, the sheet is put again whenever layout moves the
    /// place it belongs, since the rows only reach their final sizes a few frames after the
    /// sheet first shows.
    put: Option<(usize, Pixels)>,
    /// When the verses were last followed, which tells a sheet that was off screen for a while.
    drawn: std::time::Instant,
    /// How far the reader scrolled a plain sheet away from where the song puts it, which it
    /// keeps while it goes on scrolling at the song's pace.
    plain_shift: Pixels,
    /// Where a plain sheet scrolling with the song stood last frame, so a move between frames
    /// tells the reader's scroll apart from the sheet's own.
    plain_at: Option<Pixels>,
    context_menu: Option<ContextMenuState>,
    track_menu: ItemMenu,
    drop_gap: Option<usize>,
    scroll: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    past_len: usize,
    /// The id of the steered device's track the list was last pinned for, or `None` over this
    /// app's own queue. A change pins the now-playing row again.
    queue_track: Option<music::TrackId>,
    anchor: bool,
    /// The last pin while it has not landed yet, cleared once it does.
    queue_pin: Option<Pinned>,
    titled: bool,
    /// How far above the panel's bottom its scrollbars end, clear of the fullscreen corner.
    bar_clearance: Pixels,
    aiming: bool,
    rested: Option<Pixels>,
    since: std::time::Instant,
    over: Option<Warm>,
    hovered: Option<Warm>,
    fading: Option<Warm>,
    linger: Option<Task<()>>,
    previous_active_line: Option<usize>,
    departing_line: Option<usize>,
    departed: std::time::Instant,
    arrived: std::time::Instant,
    arrival: u64,
    departure: u64,
    lyrics_wrap_width: Option<Pixels>,
    lyrics_wrap_size: Option<Pixels>,
    lyrics_wraps: HashMap<usize, Wrapped>,
    /// The fastest the karaoke fill may run through the shown lyrics, kept with the line count and
    /// last line start of the sheet it was worked out for.
    pace: Option<(usize, std::time::Duration, f32)>,
    lane_rooms: HashMap<usize, Pixels>,
    seen: Pixels,
    /// Whether the rows took new heights last frame, when the hold moved the scroll to keep the
    /// sheet in place. The rows do not lag behind that move, since the sheet did not slide.
    reflowed: bool,
    flying: bool,
    flew: bool,
    slid: std::time::Instant,
    drifts: HashMap<usize, SpringState>,
    pinning: Option<usize>,
    held: Option<Warm>,
    rising: Option<Warm>,
    sank: std::time::Instant,
    sinking: Option<Task<()>>,
    swept_frame: std::time::Instant,
    sweeping: Option<Task<()>>,
    showed: bool,
    /// The sheet's lines with only their letters kept, to tell which lines a better sheet rewrites.
    readings: Vec<String>,
    /// The lines the last better sheet rewrote, which fade in from `resolved`.
    rewritten: HashSet<usize>,
    resolved: std::time::Instant,
    /// Set as a better sheet comes in, so the line being sung carries on rather than growing again.
    adopting: bool,
    credit: Option<Credit>,
    /// Set once the sheet has been laid out, and taken by the next render, so rows are only stood
    /// in for while the bounds the scroll handle holds are the last frame's.
    laid: Rc<Cell<bool>>,
    sheet_layout: Option<SheetLayout>,
    /// Which rows this frame drew with nothing about them in motion, by row.
    settled: Vec<bool>,
    /// The same for the frame before, which the scroll handle's bounds describe.
    was_settled: Vec<bool>,
    /// The instrumental break playing on the sheet, by when it ends, and when the sheet first drew
    /// it playing. A break come to by a seek starts its dots from there.
    break_seen: Option<(std::time::Duration, std::time::Instant)>,
    /// The break playing on the sheet as the last frame drew it.
    break_stand: Option<Stand>,
    /// A break the song left before its end, as a seek away from it does, and when it did. The
    /// sheet draws it on while its dots leave and its room closes.
    break_cut: Option<(Stand, std::time::Instant)>,
    /// The row of a break left early and how much room it still has to give up as it closes, as
    /// the last frame drew it, so a line followed is aimed at where it stands once it has.
    break_closing: Option<(usize, Pixels)>,
}

impl Aside {
    pub(crate) fn new(
        queue: Entity<Queue>,
        playback: Entity<Playback>,
        tab: SideTab,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&queue, |this, queue, cx| {
            let revision = queue.read(cx).revision();
            if this
                .context_menu
                .as_ref()
                .is_some_and(|menu| menu.revision != revision)
            {
                this.track_menu.reset(cx);
                this.context_menu = None;
            }
            cx.notify();
        })
        .detach();
        cx.observe(&playback, |_, _, cx| cx.notify()).detach();
        // only the lyrics follow the position as it moves
        let ticks = playback.read(cx).ticks().clone();
        cx.observe(&ticks, |this, _, cx| {
            if this.tab == SideTab::Lyrics {
                cx.notify();
            }
        })
        .detach();
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();

        let me = cx.entity_id();
        let scroll = UniformListScrollHandle::new();
        let scrollbar =
            cx.new(|_| Scrollbar::new(scroll.0.borrow().base_handle.clone()).watching(me));
        let playlist_scrollbar = cx.new(|_| Scrollbar::inset().watching(me));
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            if this.context_menu.is_some() {
                cx.notify();
            }
        })
        .detach();
        let lyrics = Sonora::global(cx).lyrics.clone();
        cx.observe(&lyrics, |_, _, cx| cx.notify()).detach();
        let settings = Sonora::global(cx).settings.clone();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        let verse_bar = cx.new(|_| {
            Scrollbar::new(ScrollHandle::new())
                .spring(Springs::LYRICS_SCROLL)
                .watching(me)
        });

        Self {
            queue,
            playback,
            lyrics,
            settings,
            tab,
            verse_bar,
            followed: None,
            nudges: 0,
            pinned: true,
            nudged: None,
            verse_of: None,
            verse_take: 0,
            placing: false,
            put: None,
            drawn: std::time::Instant::now(),
            plain_shift: Pixels::ZERO,
            plain_at: None,
            context_menu: None,
            track_menu: ItemMenu::new(playlist_scrollbar, cx),
            drop_gap: None,
            scroll,
            scrollbar,
            past_len: 0,
            queue_track: None,
            anchor: true,
            queue_pin: None,
            titled: true,
            bar_clearance: Pixels::ZERO,
            aiming: false,
            rested: None,
            since: std::time::Instant::now(),
            over: None,
            hovered: None,
            fading: None,
            linger: None,
            previous_active_line: None,
            departing_line: None,
            departed: std::time::Instant::now(),
            arrived: std::time::Instant::now(),
            arrival: 0,
            departure: 0,
            lyrics_wrap_width: None,
            lyrics_wrap_size: None,
            lyrics_wraps: HashMap::new(),
            pace: None,
            lane_rooms: HashMap::new(),
            seen: px(0.),
            reflowed: false,
            flying: false,
            flew: true,
            slid: std::time::Instant::now(),
            drifts: HashMap::new(),
            pinning: None,
            held: None,
            rising: None,
            sank: std::time::Instant::now(),
            sinking: None,
            swept_frame: std::time::Instant::now(),
            sweeping: None,
            showed: false,
            readings: Vec::new(),
            rewritten: HashSet::new(),
            resolved: std::time::Instant::now(),
            adopting: false,
            credit: None,
            laid: Rc::new(Cell::new(false)),
            sheet_layout: None,
            settled: Vec::new(),
            was_settled: Vec::new(),
            break_seen: None,
            break_stand: None,
            break_cut: None,
            break_closing: None,
        }
    }

    pub(crate) fn strip(&mut self) {
        self.titled = false;
    }

    /// Ends the panel's scrollbars `clearance` above its bottom, so they stop short of a control
    /// floating over its foot. The rows and verses keep their place.
    pub(crate) fn set_bar_clearance(&mut self, clearance: Pixels, cx: &mut Context<Self>) {
        if self.bar_clearance != clearance {
            self.bar_clearance = clearance;
            cx.notify();
        }
    }

    /// Whether a track menu is open over the panel, which keeps the fullscreen chrome awake.
    pub(crate) fn menu_open(&self) -> bool {
        self.context_menu.is_some()
    }

    /// Whether the pointer is parked on the panel's scrollbar. Fullscreen
    /// reads this to keep its chrome awake while the reader holds it.
    pub(crate) fn scrollbar_active(&self, cx: &App) -> bool {
        match self.tab {
            SideTab::Lyrics => self.verse_bar.read(cx).hovered(),
            // the members are never drawn here, but by `Members`
            SideTab::Members => false,
            SideTab::Queue => self.scrollbar.read(cx).hovered(),
        }
    }

    pub(crate) fn show(&mut self, tab: SideTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.forget_verse();
            self.anchor_verse();
        }
        self.anchor = true;
        cx.notify();
    }

    pub(crate) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    /// How far a verse has sunk under the pointer, or risen back after being let
    /// go of.
    fn sink_progress(&self, window: &mut Window) -> f32 {
        let span = Motion::Quick.span().as_secs_f32().max(f32::EPSILON);
        let progress = (self.sank.elapsed().as_secs_f32() / span).clamp(0., 1.);
        if progress < 1. {
            window.request_animation_frame();
        }
        ease_in_out(progress)
    }

    fn touch(&self, spot: Warm, sharpen: f32, sink: f32) -> Touch {
        let waking = self.hovered == Some(spot);
        let settling = self.fading == Some(spot);
        Touch {
            warmth: match (waking, settling) {
                (true, _) => 1.,
                (_, true) => 1. - sharpen,
                _ => 0.,
            },
            depth: match (self.held == Some(spot), self.rising == Some(spot)) {
                (true, _) => sink,
                (_, true) => 1. - sink,
                _ => 0.,
            },
            waking,
            settling,
        }
    }

    /// Whether the pointer has anything to do with a spot, over it, warming it, holding it or letting
    /// it go. Such a row keeps its listeners, so it hears the pointer leave.
    fn handled(&self, spot: Warm) -> bool {
        [self.over, self.hovered, self.fading, self.held, self.rising].contains(&Some(spot))
    }

    fn press_verse(&mut self, spot: Warm, down: bool, cx: &mut Context<Self>) {
        match down {
            true => {
                if self.held == Some(spot) {
                    return;
                }
                self.held = Some(spot);
                self.rising = None;
                self.sinking = None;
                self.sank = std::time::Instant::now();
            }
            false => {
                if self.held != Some(spot) {
                    return;
                }
                self.held = None;
                self.rising = Some(spot);
                self.sank = std::time::Instant::now();
                self.sinking = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Motion::Quick.span()).await;
                    this.update(cx, |this, cx| {
                        if this.rising != Some(spot) {
                            return;
                        }
                        this.rising = None;
                        cx.notify();
                    })
                    .ok();
                }));
            }
        }
        cx.notify();
    }

    /// Lets go of whichever verse or break is held. Any left release in the window does it, so
    /// the sheet listens once for every row rather than each row listening for its own.
    fn release_verse(&mut self, cx: &mut Context<Self>) {
        if let Some(spot) = self.held {
            self.press_verse(spot, false, cx);
        }
    }

    /// Asks for the next frame of something that moves on its own, the karaoke sweep or a plain
    /// sheet scrolling with the song.
    fn keep_moving(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.sweeping.is_some() {
            return;
        }
        let saved = match window.is_window_active() {
            true => None,
            false => self.settings.read(cx).saver().interval(),
        };
        // Rising letters and a plain sheet move a pixel or two over a second, which only reads as
        // smooth on every frame the display draws. A timer of its own beats against the display and stutters.
        if saved.is_none() && ui::motion::animates(cx) {
            window.request_animation_frame();
            return;
        }
        let interval = KARAOKE_FRAME.max(saved.unwrap_or_default());
        let wait = interval.saturating_sub(self.swept_frame.elapsed());
        self.sweeping = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                this.swept_frame = std::time::Instant::now();
                this.sweeping = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn sharpen_progress(&self, window: &mut Window) -> f32 {
        let span = ui::dim_span().as_secs_f32().max(f32::EPSILON);
        let progress = (self.since.elapsed().as_secs_f32() / span).clamp(0., 1.);
        if progress < 1. {
            window.request_animation_frame();
        }
        ease_in_out(progress)
    }

    fn forget_verse(&mut self) {
        self.flying = false;
        self.put = None;
        self.pinning = None;
        self.previous_active_line = None;
        self.departing_line = None;
        self.break_seen = None;
        self.break_stand = None;
        self.break_cut = None;
        self.break_closing = None;
        self.adopting = false;
        self.placing = true;
        self.drifts.clear();
        self.forget_measurements();
    }

    fn forget_measurements(&mut self) {
        self.lyrics_wraps.clear();
        self.lane_rooms.clear();
        self.sheet_layout = None;
        self.settled.clear();
        self.was_settled.clear();
    }

    /// The fastest the karaoke fill may run through `lines`, in letters a second, worked out once
    /// for each sheet.
    fn song_pace(&mut self, lines: &[music::LyricsLine]) -> f32 {
        let key = (
            lines.len(),
            lines.last().map(|line| line.start).unwrap_or_default(),
        );
        if let Some((count, last, pace)) = self.pace
            && (count, last) == key
        {
            return pace;
        }
        let pace = pace_limit(lines);
        self.pace = Some((key.0, key.1, pace));
        pace
    }

    // the panel took the wheel
    fn flown(&mut self, goal: Pixels, from: Pixels) {
        self.flying = true;
        self.flew = goal <= from;
    }

    // only automatic scrolls
    fn lagged(
        &mut self,
        scroll: &ScrollHandle,
        presentation: Pixels,
        verse: Pixels,
        nudges: u64,
    ) -> Drag {
        let now = std::time::Instant::now();
        let beat = now.duration_since(self.slid).as_secs_f32().min(LAG_STALL);
        self.slid = now;

        // follow the seen position
        let offset = scroll.offset().y + presentation;
        let step = match std::mem::take(&mut self.reflowed) {
            true => px(0.),
            false => offset - self.seen,
        };
        self.seen = offset;
        if nudges != self.nudges {
            self.flying = false;
        }

        Drag {
            step: match self.flying {
                true => step,
                false => px(0.),
            },
            beat,
            downward: self.flew,
            most: (verse * LAG).min(scroll.bounds().size.height * LAG_SHARE),
        }
    }

    /// Steps the physical spring that makes a row lag behind the sheet, fed the inverse scroll
    /// delta and keeping its velocity so a retarget does not restart it. Returns how far the row
    /// is drawn from its place while it still moves, and `None` once it rests, so the caller asks
    /// for one more frame per render however many rows are moving.
    fn dragged(&mut self, row: usize, along: f32, drag: Drag) -> Option<Pixels> {
        let held = self.drifts.get(&row).copied();
        if held.is_none() && drag.step == px(0.) {
            return None;
        }
        let mut state = held.unwrap_or_default();
        state.position = (px(state.position) - drag.step * (LAG_TRAIL * along))
            .clamp(-drag.most, drag.most)
            .as_f32();
        let spring = lag_spring(along);
        state = spring.step(state, 0., drag.beat);
        if spring.is_settled(state, 0., LAG_LEAST.as_f32()) {
            self.drifts.remove(&row);
            return None;
        }
        self.drifts.insert(row, state);
        Some(px(state.position))
    }

    /// Lights the spot under the pointer at once, and lets the one the pointer left fade out.
    fn set_hovered(&mut self, spot: Warm, over: bool, cx: &mut Context<Self>) {
        if !over {
            if self.over == Some(spot) {
                self.over = None;
            }
            if self.hovered == Some(spot) {
                self.hovered = None;
                self.settle(spot, cx);
            }
            return;
        }

        self.over = Some(spot);
        if self.hovered == Some(spot) {
            return;
        }
        if self.fading == Some(spot) {
            self.fading = None;
        }
        // The spot the pointer came from may hear it leave only after this one hears it
        // arrive, so its fade starts here.
        if let Some(left) = self.hovered.replace(spot) {
            self.settle(left, cx);
        }
        cx.notify();
    }

    /// Starts the fade of a spot the pointer has left, and forgets the spot once it is over.
    fn settle(&mut self, spot: Warm, cx: &mut Context<Self>) {
        self.fading = Some(spot);
        self.since = std::time::Instant::now();
        self.linger = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ui::dim_span()).await;
            this.update(cx, |this, cx| {
                if this.fading != Some(spot) {
                    return;
                }
                this.fading = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn set_gap(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        row: usize,
        from: Option<Spot>,
        cx: &mut Context<Self>,
    ) {
        let Some(gap) = drop_gap(bounds, position, row) else {
            return;
        };
        let gap = match from {
            Some(held) => (gap != held.index && gap != held.index + 1).then_some(gap),
            None => Some(gap),
        };
        if self.drop_gap != gap {
            self.drop_gap = gap;
            cx.notify();
        }
    }

    fn enqueue(&mut self, pin: &Pin, gap: Option<usize>, cx: &mut Context<Self>) {
        self.playback
            .update(cx, |playback, cx| playback.enqueue_pin(pin, gap, cx));
    }

    fn enqueue_paths(&mut self, paths: &[PathBuf], gap: Option<usize>, cx: &mut Context<Self>) {
        self.playback.update(cx, |playback, cx| {
            playback.enqueue_paths(paths.to_vec(), gap, cx)
        });
    }

    /// Applies a drop anywhere on the queue at the gap the marker shows, since the marker reaches
    /// past a row into the header and spacing around it. A track moved within the queue stays put
    /// when no gap is marked, and a track dragged in from elsewhere then goes to the end. Files
    /// from another program go in at the marked gap, or at the end when none is marked.
    fn land(&mut self, dropped: Dragged<'_>, cx: &mut Context<Self>) {
        let gap = self.drop_gap.take();
        match dropped {
            Dragged::Pin(dragged) => match (dragged.spot(QUEUE), gap) {
                (Some(held), Some(gap)) => self.queue.update(cx, |queue, cx| {
                    if queue.revision() == held.revision {
                        queue.move_upcoming_to_gap(held.index, gap, cx);
                    }
                }),
                (Some(_), None) => {}
                (None, gap) => self.enqueue(&dragged.pin, gap, cx),
            },
            Dragged::Paths(paths) => self.enqueue_paths(paths, gap, cx),
        }
        cx.notify();
    }

    fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        self.track_menu.reset(cx);
        self.context_menu = None;
        cx.notify();
    }

    fn row(
        track: Track,
        index: usize,
        position: QueuePosition,
        queue_revision: u64,
        (look, listing): (RowLook, &state::QueueView),
        (place, total): (usize, usize),
        cx: &Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let RowLook {
            playing,
            drop_line,
            queued,
            remote,
            recommended,
        } = look;
        let theme = *cx.theme();
        let queue_index = position.upcoming().filter(|_| !remote);
        let uid = listing.uid(position, cx);
        let remote_pick = listing.remote_pick(position, cx);
        let play_uid = uid.clone();
        let press_pick = remote_pick.clone();
        let can_pick_remote = remote_pick.is_some();
        let press_uid = uid.clone();
        let current = position == QueuePosition::Current;
        let title = match position {
            QueuePosition::Past(_) => theme.muted_foreground,
            QueuePosition::Current => theme.primary,
            QueuePosition::Upcoming(_) => theme.foreground,
        };
        let station = ListenMode::of(Some(&track)).live();
        let pin = track.pin();
        let menu_track = track.clone();
        // A queue entry keeps its uid while it moves, so its nodes stay put for screen readers.
        let key = match (uid.as_deref(), position) {
            (Some(uid), QueuePosition::Past(_)) => format!("past-{uid}"),
            (Some(uid), QueuePosition::Current) => format!("now-{uid}"),
            (Some(uid), QueuePosition::Upcoming(_)) => format!("next-{uid}"),
            (None, _) => index.to_string(),
        };
        let added = track
            .added_by
            .as_deref()
            .filter(|added| queued && !added.name.is_empty() && added.name != added.id);
        let mut about = match added {
            Some(added) => format!(
                "{}, {}",
                track.artists,
                t!("queue-added-by", name = added.name.as_str())
            ),
            None => track.artists.to_string(),
        };
        if recommended {
            about = format!("{about}, {}", t!("queue-recommended"));
        }
        let about = SharedString::from(about);

        let card = Card::new(
            SharedString::from(format!("queue-track-{key}")),
            SharedString::from(track.name.clone()),
        )
        .aria_description(about)
        .cover(track.cover.clone())
        // A row with nothing under its title, as a radio station's is, keeps it centred
        .when(!track.artists.is_empty() || added.is_some(), |card| {
            card.bare_meta(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .child(
                        crate::shared::cells::artist_links(
                            SharedString::from(format!("queue-track-artist-{key}")),
                            track.artist_refs.clone(),
                            track.artists.clone(),
                            theme.muted_foreground,
                        )
                        .text_size(theme.text(Text::Small))
                        .truncate(),
                    )
                    .when_some(added, |this, added| this.child(adder(added, &theme))),
            )
        })
        .tint(title)
        .when(track.explicit, Card::explicit)
        .when(recommended, Card::recommended)
        .when(station, |card| card.fallback("icons/radio.svg").stops())
        .when(!remote || current || can_pick_remote, |card| {
            card.play(
                playing,
                cx.listener(move |this, _, _, cx| {
                    this.playback
                        .update(cx, |playback, cx| match (remote, play_uid.as_deref()) {
                            (true, _) if current => playback.toggle_play(cx),
                            (true, _) => {
                                if let Some(pick) = &remote_pick {
                                    playback.jump_remote_queue(pick, cx);
                                }
                            }
                            (false, Some(uid)) => playback.play_queue(uid, cx),
                            _ => {}
                        });
                }),
            )
        })
        .menu(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
            this.track_menu.reset(cx);
            this.context_menu = Some(ContextMenuState {
                track: menu_track.clone(),
                revision: queue_revision,
                position: event.position,
            });
            cx.notify();
        }))
        .when(!current && (!remote || press_pick.is_some()), |card| {
            card.press(cx.listener(move |this, _, _, cx| {
                if let Some(pick) = &press_pick {
                    this.playback
                        .update(cx, |playback, cx| playback.jump_remote_queue(pick, cx));
                } else if let Some(uid) = press_uid.as_deref() {
                    this.playback
                        .update(cx, |playback, cx| playback.play_queue(uid, cx));
                }
            }))
        })
        .when(queue_index.is_some(), |card| {
            card.collapsed_action(
                Button::new(SharedString::from(format!("remove-queued-track-{key}")))
                    .ghost()
                    .small()
                    .mr_1()
                    .icon("icons/x.svg")
                    .tooltip("menu-remove-from-queue")
                    .tint(theme.muted_foreground)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.queue.update(cx, |queue, cx| {
                            if let Some(position) =
                                uid.as_deref().and_then(|uid| queue.position(uid))
                            {
                                queue.remove(position, cx);
                            }
                        });
                    })),
            )
        })
        .when_some(queue_index, |this, target| {
            this.on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                    this.set_gap(
                        event.bounds,
                        event.event.position,
                        target,
                        event.drag(cx).spot(QUEUE),
                        cx,
                    );
                }),
            )
            .on_drag_move(cx.listener(
                move |this, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                    this.set_gap(event.bounds, event.event.position, target, None, cx);
                },
            ))
        })
        .when_some(pin, |this, pin| match queue_index {
            Some(index) => this.pin_from(pin, Spot::new(QUEUE, index).revision(queue_revision)),
            None => this.pin(pin),
        });

        div()
            .id(SharedString::from(format!("queue-track-container-{key}")))
            .role(Role::ListItem)
            .aria_position_in_set(place)
            .aria_size_of_set(total)
            .relative()
            .min_w_0()
            .child(card)
            .when_some(drop_line, |this, edge| this.child(drop_marker(edge, cx)))
    }

    fn menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let ContextMenuState {
            track, position, ..
        } = self.context_menu.clone()?;

        Some(
            Popup::new(position, self.track_menu.for_track(&track, cx))
                .on_close(cx.listener(|this, _, _, cx| this.dismiss_menu(cx))),
        )
    }

    /// The panel's title and, over this app's own queue, the controls that change it. They go
    /// while another device has playback, since its queue is shown read only.
    fn header(
        &self,
        sections: &Sections,
        remote: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = *cx.theme();

        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap_2()
            .h(snapped(theme.metrics.header, window))
            // The title starts where the section labels under it do.
            .pl_4()
            .pr_2()
            .when(self.titled, |this| {
                this.child(eyebrow(
                    match self.tab {
                        SideTab::Queue => t!("queue-title"),
                        SideTab::Lyrics => t!("lyrics-title"),
                        SideTab::Members => t!("members-title"),
                    },
                    cx,
                ))
            })
            .when(!self.titled, |this| {
                this.justify_end().pr(theme.metrics.control + px(8.))
            })
            .when(self.tab == SideTab::Queue && !remote, |this| {
                this.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        // Only where a station exists to keep the queue going, and never under
                        // an internet radio station, which has no end for it to follow.
                        .when(
                            Sonora::global(cx).session.read(cx).capabilities().radio
                                && !self.playback.read(cx).listen_mode().live(),
                            |this| {
                                this.child(
                                    Button::new("toggle-radio")
                                        .ghost()
                                        .small()
                                        .icon("icons/radio.svg")
                                        .tooltip("queue-radio")
                                        .aria_toggled(Toggled::from(self.playback.read(cx).radio()))
                                        .tint(match self.playback.read(cx).radio() {
                                            true => theme.primary,
                                            false => theme.muted_foreground,
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.playback.update(cx, |playback, cx| {
                                                playback.toggle_radio(cx)
                                            });
                                        })),
                                )
                            },
                        )
                        .child(
                            Button::new("reset-queue")
                                .ghost()
                                .small()
                                .label(t!("queue-reset"))
                                .tint(theme.muted_foreground)
                                .disabled(!self.queue.read(cx).reordered())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.queue.update(cx, |queue, cx| queue.reset(cx));
                                })),
                        )
                        .child(
                            Button::new("clear-queue")
                                .ghost()
                                .small()
                                .label(t!("queue-clear"))
                                .tint(theme.muted_foreground)
                                .disabled(sections.upcoming == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.queue.update(cx, |queue, cx| queue.clear_upcoming(cx));
                                })),
                        ),
                )
            })
    }

    fn follow(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != SideTab::Lyrics || self.pinned {
            return None;
        }

        Some(
            self.raised(
                ui::perched(
                    Button::new("resume-pin")
                        .secondary()
                        .icon("icons/undo-2.svg")
                        .tooltip("lyrics-follow")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.anchor_verse();
                            cx.notify();
                        })),
                    cx,
                ),
                cx,
            ),
        )
    }

    /// The trip back to the now-playing row, or to the top while nothing is playing, once the
    /// queue has drifted far enough from it to want one.
    fn recall(&self, sections: &Sections, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != SideTab::Queue {
            return None;
        }
        let goal = self.resting_offset(sections, window, cx)?;
        let tooltip = match sections.current {
            true => "queue-return-playing",
            false => "nav-return-top",
        };
        let perch = ui::return_to("queue-return-top", &self.scrollbar, goal, tooltip, cx)?;

        Some(self.raised(perch, cx))
    }

    /// The floating follow and return buttons of a fullscreen aside, which leaves them out of
    /// its own render. The fullscreen player draws them over the panel itself, so they stay
    /// above the visualizer it lays over the panel's text.
    pub(crate) fn perches(&self, window: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let sections = self.playback.read(cx).shown_queue(cx).sections;
        self.follow(cx)
            .into_iter()
            .chain(self.recall(&sections, window, cx))
            .collect()
    }

    /// Places floating controls the way every sidebar does in the workspace, or above the
    /// fullscreen transport.
    fn raised(&self, perch: Div, cx: &App) -> Div {
        match self.titled {
            true => Chrome::sidebar_perch(perch, cx),
            false => perch.bottom_16(),
        }
    }

    /// Only workspace asides sit behind the player bar; fullscreen keeps its own clearance.
    fn bottom(&self, cx: &App) -> Pixels {
        match self.titled {
            true => Chrome::bottom(cx),
            false => Pixels::ZERO,
        }
    }

    fn verses(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let playback = self.playback.read(cx);
        let (position, singing) = match playback.steered(cx) {
            Some(remote) => (remote.state.live_position(), remote.state.playing),
            None => (
                playback.live_position(),
                matches!(playback.state(), PlaybackState::Playing),
            ),
        };
        let lyrics = self.lyrics.read(cx);
        let state = lyrics.state().clone();
        let shown = lyrics.current().is_some();
        let mirrored = lyrics
            .current()
            .is_some_and(|hit| reads_right_to_left(&hit.lyrics));
        let lines = match (&state, lyrics.current().map(|hit| &hit.lyrics)) {
            (LyricsState::Ready, Some(music::Lyrics::Synced { lines })) => Some(lines.clone()),
            _ => None,
        };
        if let Some(hit) = lyrics.current() {
            let language = i18n::language();
            let fresh = self.credit.as_ref().is_some_and(|credit| {
                credit.source == hit.source
                    && credit.writers == hit.writers
                    && credit.language == language
            });
            if !fresh {
                self.credit = Some(Credit {
                    source: hit.source,
                    writers: hit.writers.clone(),
                    language,
                    lines: credit_lines(hit.source, &hit.writers),
                });
            }
        }
        let following = (self.verse_of.as_deref() != lyrics.following())
            .then(|| lyrics.following().map(str::to_owned));
        let take = lyrics.revision();
        let (karaoke_lyrics, romanization_scripts) = {
            let settings = self.settings.read(cx);
            (
                settings.karaoke_lyrics(),
                settings
                    .romanized_lyrics()
                    .then(|| settings.romanization_scripts()),
            )
        };
        let karaoke_effects = karaoke_lyrics && effects();
        let frame_scale = match self.titled {
            true => 1.,
            false => lyrics_frame_scale(window.viewport_size()),
        };
        let scale = match self.titled {
            true => self.settings.read(cx).panel_lyrics_scale(),
            false => self.settings.read(cx).fullscreen_lyrics_scale(),
        } * frame_scale;
        let (verse, lane_size) = verse_sizes(self.titled, scale, &theme);
        let pace = match &lines {
            Some(lines) => self.song_pace(lines),
            None => f32::INFINITY,
        };
        let line_height = active_verse_size(verse) * ui::LEADING;
        let phrase_gap = verse_gap(verse);
        let sung = Sung {
            karaoke: karaoke_effects,
            lane: lane_size,
            scripts: romanization_scripts,
            theme,
            karaoke_tint: theme.foreground,
            rise: px(0.),
            rise_steps: 1.,
            swell: false,
            off_grid: false,
            glow: effects() && theme.foreground.l > 0.5,
            pace,
            fit: 1.,
            size: active_verse_size(verse),
            mirrored,
        };

        if let Some(following) = following {
            self.verse_of = following;
            self.verse_take = take;
            self.readings = readings(lines.as_deref());
            self.rewritten.clear();
            self.forget_verse();
            self.anchor_verse();
            let scroll = self.verse_bar.read(cx).scroll().clone();
            scroll.set_offset(gpui::point(scroll.offset().x, px(0.)));
            self.verse_bar
                .update(cx, |bar, _| bar.remember_offset(scroll.offset().y));
        } else if self.verse_take != take {
            self.verse_take = take;
            let readings = readings(lines.as_deref());
            let known = self.readings.iter().collect::<HashSet<_>>();
            // Nothing was on screen before, so there is no change to play: the
            // sheet is simply put up.
            self.rewritten = match self.showed {
                true => (readings.iter().enumerate())
                    .filter(|(_, reading)| !known.contains(reading))
                    .map(|(index, _)| index)
                    .collect(),
                false => HashSet::new(),
            };
            self.readings = readings;
            self.resolved = std::time::Instant::now();
            // New lyrics for the same song keep a break that plays on through them.
            let seen = self.break_seen;
            self.forget_verse();
            self.break_seen = seen;
            self.adopting = true;
            self.anchor_verse();
        }
        self.showed = shown;

        let empty = |key: &'static str, cx: &mut Context<Self>| {
            let text = i18n::lookup(key, None);
            vacant(text.clone(), cx)
                .id(key)
                .role(Role::Label)
                .aria_value(text)
                .flex_1()
                .into_any_element()
        };

        // aim before reading
        if let Some(lines) = &lines {
            let live = active_lyrics_row(lines, position);
            let focus = match self.pinning {
                Some(row) if Some(row) != live => Some(row),
                _ => {
                    self.pinning = None;
                    live
                }
            };
            self.pin_verse(focus, window, cx);
        }
        let plain = state == LyricsState::Ready
            && matches!(
                self.lyrics.read(cx).current().map(|hit| &hit.lyrics),
                Some(music::Lyrics::Plain { .. })
            );
        match plain && self.settings.read(cx).scroll_plain_lyrics() {
            true => self.scroll_plain(position, singing, window, cx),
            false if lines.is_none() => {
                self.anchor_verse();
                self.nudges = self.verse_bar.read(cx).nudges();
            }
            false => {}
        }

        let verse_pad = verse * VERSE_SIDE_PADDING;
        let sheet_padding = theme.metrics.pad * 0.75;
        let wrap_size = active_verse_size(verse);
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let (nudges, presentation) = {
            let bar = self.verse_bar.read(cx);
            (bar.nudges(), bar.presentation().y)
        };
        let animations = ui::motion::animates(cx);
        if !animations {
            self.drifts.clear();
        }
        let drag = match (lines.is_some(), animations) {
            (true, true) => self.lagged(&scroll, presentation, verse, nudges),
            _ => Drag::default(),
        };
        let row_width = scroll.bounds().size.width - sheet_padding * 2.;
        // Both voices and wrapped phrases share the same inset from either panel edge.
        let wrap_width = (row_width - verse_pad * 2.).max(Pixels::ZERO);
        let rewrapped =
            self.lyrics_wrap_width != Some(wrap_width) || self.lyrics_wrap_size != Some(wrap_size);
        if rewrapped {
            self.lyrics_wrap_width = Some(wrap_width);
            self.lyrics_wrap_size = Some(wrap_size);
            self.forget_measurements();
            self.reflowed = true;
            // The hold keeps the followed line where it stood while the rows take their new
            // heights, so the sheet only aims again, for when the end of the sheet moved it.
            if self.pinned {
                self.aiming = true;
            }
            window.request_animation_frame();
        }

        let layout = SheetLayout {
            viewport: window.viewport_size(),
            width: scroll.bounds().size.width,
            verse,
            lane: lane_size,
            scripts: romanization_scripts,
            rem: window.rem_size(),
            scale: window.scale_factor(),
            font: font_key(self.settings.read(cx).font()),
        };
        let measured = self.laid.replace(false) && self.sheet_layout == Some(layout);
        self.sheet_layout = Some(layout);
        std::mem::swap(&mut self.settled, &mut self.was_settled);
        self.settled.clear();

        let mut drifting = false;
        let mut body: Vec<gpui::AnyElement> = match (&lines, &state) {
            (Some(lines), _) => {
                let active_line = sung_line(lines, position);
                if singing
                    && karaoke_effects
                    && lines.iter().enumerate().any(|(index, line)| {
                        line.worded()
                            && primary_karaoke_visible(line, Some(index) == active_line, position)
                    })
                {
                    self.keep_moving(window, cx);
                }
                if std::mem::take(&mut self.adopting) {
                    self.previous_active_line = active_line;
                }
                if self.previous_active_line != active_line {
                    if self.previous_active_line.is_some() {
                        self.departing_line = self.previous_active_line;
                        self.departure = self.departure.wrapping_add(1);
                        self.departed = std::time::Instant::now();
                    }
                    if active_line.is_some() {
                        self.arrival = self.arrival.wrapping_add(1);
                        self.arrived = std::time::Instant::now();
                    }
                    self.previous_active_line = active_line;
                }
                if self.departing_line.is_some() && self.departed.elapsed() >= Motion::Base.span() {
                    self.departing_line = None;
                }
                let instrumental_line = active_instrumental(lines, position);
                let break_end = instrumental_line.map(|line| lines[line].start);
                let same_break = |end: std::time::Duration| {
                    break_end.is_some_and(|now| now.abs_diff(end) <= BREAK_SAME)
                };
                // A break that stops playing takes its room with it and moves the lines after it,
                // so a line aimed at while it still stood, as a click is before its seek lands,
                // is aimed at again.
                if self.pinned && self.break_seen.is_some_and(|(end, _)| !same_break(end)) {
                    self.aiming = true;
                    window.request_animation_frame();
                }
                // A break the song leaves before its end, as a seek away from it does, sees its
                // dots out rather than dropping them.
                if let Some(stand) = self.break_stand.take()
                    && animations
                    && instrumental_line != Some(stand.line)
                    && !stand.cut(std::time::Duration::ZERO).over()
                {
                    self.break_cut = Some((stand, std::time::Instant::now()));
                }
                self.break_closing = None;
                self.break_seen = match (break_end, self.break_seen) {
                    (Some(now), Some((end, at))) if same_break(end) => Some((now, at)),
                    (Some(now), _) => Some((now, std::time::Instant::now())),
                    (None, _) => None,
                };
                let hazing = effects() && self.settings.read(cx).blur_lyrics() && self.pinned;
                let blur = verse * BLUR;
                let sharpen = self.sharpen_progress(window);
                // with motion turned down a press is simply on or off
                let sink = match animations {
                    true => self.sink_progress(window),
                    false => 1.,
                };
                let resolve = match animations && !self.rewritten.is_empty() {
                    true => ramp(self.resolved, window),
                    false => 1.,
                };
                if resolve >= 1. {
                    self.rewritten.clear();
                }
                let view = scroll.bounds();
                if hazing && scroll.bounds_for_item(0).is_none() {
                    window.request_animation_frame();
                }
                let mut rendered = Vec::with_capacity(lyric_row_count(lines) + 1);

                for (index, line) in lines.iter().enumerate() {
                    let seek = line.start;
                    let gap = instrumental_gap_before(lines, index);
                    let instrumental_start = line.start.saturating_sub(gap);
                    let has_instrumental = gap >= INSTRUMENTAL_BREAK;

                    let verse_touch = self.touch(Warm::Verse(index), sharpen, sink);
                    let notes_touch = self.touch(Warm::Break(index), sharpen, sink);
                    let warmth = verse_touch.warmth;
                    let depth = verse_touch.depth;
                    // whatever the pointer rests on comes back into focus
                    let clearing = |touch: Touch, depth: f32| match (touch.waking, touch.settling) {
                        (true, _) => 0.,
                        (false, true) => depth * sharpen,
                        (false, false) => depth,
                    };
                    let haze = |depth: f32| clearing(verse_touch, depth);
                    if has_instrumental {
                        let notes_row = rendered.len();
                        self.settled.push(false);
                        let seen = self
                            .break_seen
                            .filter(|_| instrumental_line == Some(index))
                            .map(|(_, at)| at.elapsed());
                        let span = instrumental_start..line.start;
                        let interlude = match seen {
                            Some(seen) => {
                                let shown = seen.min(position.saturating_sub(instrumental_start));
                                self.break_stand = Some(Stand {
                                    line: index,
                                    span: span.clone(),
                                    position,
                                    shown,
                                });
                                if singing || (animations && seen < Interlude::ENTRANCE) {
                                    window.request_animation_frame();
                                }
                                Some(Interlude {
                                    span,
                                    position,
                                    shown,
                                    moving: animations,
                                    cut: None,
                                })
                            }
                            None => {
                                let cut = (self.break_cut.as_ref())
                                    .filter(|(stand, _)| stand.line == index)
                                    .map(|(stand, at)| stand.cut(at.elapsed()));
                                match cut {
                                    Some(cut) if cut.over() => {
                                        self.break_cut = None;
                                        None
                                    }
                                    Some(cut) => {
                                        window.request_animation_frame();
                                        Some(cut)
                                    }
                                    None => None,
                                }
                            }
                        };
                        match interlude {
                            // A break takes no room until it plays, so the sheet reads as the
                            // lyrics alone. The empty row keeps every line on its row number.
                            None => {
                                self.drifts.remove(&notes_row);
                                rendered.push(
                                    div()
                                        .flex_none()
                                        .w_full()
                                        .h(px(0.))
                                        .mb(-phrase_gap)
                                        .into_any_element(),
                                );
                            }
                            Some(interlude) => {
                                let open = interlude.open();
                                let notes_along =
                                    viewport_along(&scroll, notes_row, view, drag.downward);
                                let notes_drift = self.dragged(notes_row, notes_along, drag);
                                drifting |= notes_drift.is_some();
                                let notes_translation =
                                    presentation + notes_drift.unwrap_or_default();
                                let room = (line_height + verse * VERSE_PADDING * 2.) * open;
                                if interlude.cut.is_some() {
                                    self.break_closing =
                                        Some((notes_row, room + phrase_gap * open));
                                }
                                // Like a verse, the hover tint sits on the dots so it ends where
                                // they do.
                                let glyphs = interlude
                                    .dots(verse, room, sung.mirrored, sung.glow, window, &theme)
                                    .px(verse_pad)
                                    .rounded(theme.radius)
                                    .when(notes_touch.warmth > 0., |this| {
                                        this.bg(theme.table_hover.opacity(notes_touch.warmth))
                                    });
                                let notes = div()
                                    .id(("instrumental", index))
                                    .role(Role::Button)
                                    .aria_label(t!("lyrics-instrumental-break"))
                                    .aria_selected(interlude.cut.is_none())
                                    .w_full()
                                    .flex()
                                    .when(sung.mirrored, |this| this.justify_end())
                                    .cursor_pointer()
                                    .child(glyphs)
                                    .when(notes_touch.depth > 0., |this| {
                                        this.layer_scale(1. - (1. - PRESSED) * notes_touch.depth)
                                    })
                                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                        this.set_hovered(Warm::Break(index), *over, cx)
                                    }))
                                    .on_mouse_down(
                                        gpui::MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.press_verse(Warm::Break(index), true, cx)
                                        }),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.seek_verse(notes_row, instrumental_start, cx);
                                    }));
                                // The gap below the row closes with it, here on the sheet's own
                                // child where the column lays it out.
                                rendered.push(
                                    div()
                                        .flex_none()
                                        .w_full()
                                        .mb(-phrase_gap * (1. - open))
                                        .child(adrift(notes, notes_translation, false, window))
                                        .into_any_element(),
                                );
                            }
                        }
                    }

                    let row = rendered.len();
                    let along = viewport_along(&scroll, row, view, drag.downward);
                    let drift = self.dragged(row, along, drag);
                    drifting |= drift.is_some();
                    let translation = presentation + drift.unwrap_or_default();
                    let active = Some(index) == active_line;
                    let departing = Some(index) == self.departing_line;
                    let karaoke = karaoke_effects
                        && line.worded()
                        && primary_karaoke_visible(line, active, position);
                    let primary_karaoke = karaoke && line.words.is_some();
                    if let std::collections::hash_map::Entry::Vacant(slot) =
                        self.lyrics_wraps.entry(index)
                    {
                        let parts = lyrics_parts(&line.text, line.words.as_deref());
                        if let Some(wrapped) =
                            lyrics_wrap_rows(&parts, wrap_size, wrap_width, window)
                        {
                            slot.insert(wrapped);
                        }
                    }
                    // A settled row far off screen is only a spacer of the height it had last frame,
                    // which is the height it would have now.
                    let settled =
                        !active && !departing && !karaoke && !self.handled(Warm::Verse(index));
                    let spared = (measured && settled && self.was_settled.get(row) == Some(&true))
                        .then(|| viewport_place(&scroll, row, view, translation))
                        .flatten()
                        .filter(|place| {
                            place.top + place.height < -view.size.height * SPARE_MARGIN
                                || place.top > view.size.height * (1. + SPARE_MARGIN)
                        });
                    self.settled.push(settled);
                    if let Some(place) = spared {
                        rendered.push(
                            div()
                                .flex_none()
                                .w_full()
                                .h(place.height)
                                .into_any_element(),
                        );
                        continue;
                    }
                    let wrapped = self.lyrics_wraps.get(&index);
                    let line_has_ended = active_line.is_some_and(|active| index < active)
                        || line_has_passed(line, position);
                    let worded = karaoke_effects && line.worded() && line.words.is_some();
                    let shade = |singing: bool| match (singing, line_has_ended) {
                        (true, _) if worded => quiet(&theme),
                        (true, _) => theme.foreground,
                        (false, true) => quiet(&theme).opacity(PAST),
                        (false, false) => quiet(&theme).opacity(AHEAD),
                    };
                    let tint = shade(Some(index) == active_line);

                    let dimming = (animations && departing).then_some(self.departure);
                    let growing =
                        animations && active && self.arrived.elapsed() < Motion::Base.span();
                    let shrinking = dimming.is_some();
                    let active_size = active_verse_size(verse);
                    // A verse growing into the lead or shrinking out of it is drawn as text at
                    // each size in between rather than scaled as a layer, which would soften it
                    // and then snap sharp once the layer is gone. Both ways land on the exact
                    // size the verse rests at.
                    let size = match (growing, shrinking && !active) {
                        (true, _) => {
                            verse + stepped_size((active_size - verse) * ramp(self.arrived, window))
                        }
                        (_, true) => {
                            verse
                                + stepped_size(
                                    (active_size - verse) * (1. - ramp(self.departed, window)),
                                )
                        }
                        _ if active => active_size,
                        _ => verse,
                    };
                    // A risen letter keeps its height until the verse is left behind or its last
                    // word has rung out, whichever comes later, and then settles with the line.
                    let rung_out = own_sung_end(line).map_or(1., |end| {
                        progress_between(end, end + Motion::Control.span(), position)
                    });
                    let leaving = match shrinking {
                        true => 1. - ramp(self.departed, window),
                        false => 0.,
                    };
                    let settle = match active {
                        true => 1.,
                        false => (1. - ease_out_cubic(rung_out)).max(leaving),
                    };
                    let sung_through = own_sung_end(line).is_some_and(|end| position >= end);
                    let rise = match animations && worded && (primary_karaoke || sung_through) {
                        true => letter_rise(verse, window.scale_factor()) * settle,
                        false => px(0.),
                    };
                    let paint = match (growing, shrinking) {
                        (true, _) => mix(shade(false), tint, ramp(self.arrived, window)),
                        (_, true) => mix(shade(true), tint, ramp(self.departed, window)),
                        _ => tint,
                    };
                    let sung = Sung {
                        karaoke_tint: karaoke_tint(line, active, position, &theme),
                        rise,
                        swell: animations && worded,
                        off_grid: animations && worded,
                        fit: size / active_size,
                        size,
                        rise_steps: (rise.as_f32() * window.scale_factor() / RISE_STEP)
                            .ceil()
                            .max(1.),
                        ..sung
                    };

                    let primary = match (primary_karaoke, line.words.as_ref(), wrapped) {
                        (true, Some(words), Some(plan)) => karaoke_lane(
                            plan, line.start, words, position, verse, line.voice, &sung,
                        )
                        .into_any_element(),
                        (_, _, Some(plan)) => {
                            fixed_lyrics_lane(&plan.text, line.voice, &sung).into_any_element()
                        }
                        _ => div()
                            .child(SharedString::from(line.text.clone()))
                            .into_any_element(),
                    };
                    let fade = match (line.secondary.is_empty(), active, departing) {
                        (true, _, _) => None,
                        (_, true, _) => Some(("lane-in", self.arrival, growing)),
                        (_, _, true) => Some(("lane-out", self.departure, animations)),
                        _ => None,
                    };
                    let room = fade.map(|_| match self.lane_rooms.get(&index) {
                        Some(room) => *room,
                        None => {
                            let room = lanes_room(
                                &line.secondary,
                                romanization_scripts,
                                lane_size,
                                line_height,
                                wrap_width,
                                window,
                            );
                            self.lane_rooms.insert(index, room);
                            room
                        }
                    });
                    // gpui wraps a lane by assuming each glyph sits right of the one before
                    // it, which right-to-left text breaks, so such a lane is measured here
                    let lane_plans = match fade.is_some() {
                        true => line
                            .secondary
                            .iter()
                            .map(|lane| {
                                has_right_to_left(&lane.text)
                                    .then(|| {
                                        let parts = lyrics_parts(&lane.text, lane.words.as_deref());
                                        lyrics_wrap_rows(&parts, lane_size, wrap_width, window)
                                    })
                                    .flatten()
                            })
                            .collect::<Vec<_>>(),
                        false => Vec::new(),
                    };
                    let lanes = fade.zip(room).map(|((tag, take, animated), room)| {
                        let arriving = tag == "lane-in";
                        let group = div().flex().flex_col().gap_1().children(
                            line.secondary.iter().zip(&lane_plans).map(|(lane, plan)| {
                                let sung_by_end = line
                                    .sung_end()
                                    .is_some_and(|end| secondary_lane_started(lane, end));
                                secondary_lyrics_lane(
                                    lane,
                                    plan.as_ref(),
                                    line_has_ended,
                                    position,
                                    dimming.filter(|_| sung_by_end),
                                    line.voice,
                                    &sung,
                                )
                            }),
                        );
                        match animated {
                            true => group
                                .overflow_hidden()
                                .with_animation(
                                    (tag, take as usize),
                                    Animation::new(Motion::Base.span()).with_easing(ease_in_out),
                                    move |this, t| {
                                        let shown = match arriving {
                                            true => t,
                                            false => 1. - t,
                                        };
                                        this.opacity(shown).max_h(room * shown)
                                    },
                                )
                                .into_any_element(),
                            false => group.into_any_element(),
                        }
                    });
                    // The hover tint sits on the content rather than the row, so a one-row verse
                    // ends it where the words do. A wrapped verse spans the row instead of
                    // ending at its longest row.
                    let spans_row = wrapped.is_some_and(|plan| plan.text.len() > 1);
                    let content = div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .min_w_0()
                        .px(verse_pad)
                        .when(spans_row, |this| this.w_full())
                        .py(verse * VERSE_PADDING)
                        .rounded(theme.radius)
                        .when(warmth > 0., |this| {
                            this.bg(theme.table_hover.opacity(warmth))
                        })
                        .when(hugs_end(line.voice, sung.mirrored), |this| {
                            this.items_end().text_right()
                        })
                        .child(primary)
                        .when_some(
                            selected_romanization(&line.romanized, romanization_scripts),
                            |this, text| this.child(romanized_lyrics_lane(text, lane_size, &theme)),
                        )
                        .children(lanes)
                        .when(depth > 0., |this| {
                            this.layer_scale(1. - (1. - PRESSED) * depth)
                        });

                    let softness = match hazing && Some(index) != active_line {
                        true => haze(viewport_haze(&scroll, row, view, blur, translation)),
                        false => 0.,
                    };
                    let row_blur = match background_line_singing(line, active, position) {
                        true => BACKGROUND_SINGING_BLUR,
                        false => blur,
                    };
                    let traded = index
                        .checked_sub(1)
                        .is_some_and(|previous| lines[previous].voice != line.voice);
                    // the romanization and the backing vocals under a line are read after it
                    let lanes_spoken = selected_romanization(&line.romanized, romanization_scripts)
                        .into_iter()
                        .chain(line.secondary.iter().map(|lane| lane.text.clone()))
                        .filter(|text| !text.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let verse_line = div()
                        .id(("verse", index))
                        .role(Role::Button)
                        .aria_label(SharedString::from(line.text.clone()))
                        .when(!lanes_spoken.is_empty(), |this| {
                            this.aria_description(SharedString::from(lanes_spoken))
                        })
                        .when(active, |this| this.aria_selected(true))
                        .aria_position_in_set(index + 1)
                        .aria_size_of_set(lines.len())
                        .w_full()
                        .flex()
                        .when(hugs_end(line.voice, sung.mirrored), |this| {
                            this.justify_end()
                        })
                        .when(traded, |this| this.mt(phrase_gap * 0.5))
                        .cursor_pointer()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.press_verse(Warm::Verse(index), true, cx)
                            }),
                        )
                        .text_size(verse)
                        .line_height(line_height)
                        .text_color(tint)
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                            this.set_hovered(Warm::Verse(index), *over, cx)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.seek_verse(row, seek, cx);
                        }))
                        .child(content);

                    let shown = match self.rewritten.contains(&index) {
                        true => resolve,
                        false => 1.,
                    };
                    let verse_line = verse_line
                        .when(softness > 0. || shown < 1., |this| {
                            this.opacity((1. - VEIL * softness) * shown)
                        })
                        .map(|this| {
                            match stepped(row_blur * softness + verse * RESOLVE_BLUR * (1. - shown))
                            {
                                soft if soft > HAZE_LEAST => this.blur(soft),
                                _ => this,
                            }
                        });
                    let verse_line = match growing || shrinking || active {
                        true => verse_line.text_size(size).text_color(paint),
                        false => verse_line,
                    };
                    rendered.push(adrift(verse_line, translation, traded, window));
                }

                rendered
            }
            (None, LyricsState::Ready) => {
                match self.lyrics.read(cx).current().map(|hit| &hit.lyrics) {
                    Some(music::Lyrics::Plain { text, romanized }) => {
                        let romanized = selected_romanization(romanized, romanization_scripts);
                        let romanized_lines = romanized
                            .as_deref()
                            .map_or_else(Vec::new, |text| text.lines().collect::<Vec<_>>());
                        let plain_size = (lane_size * PLAIN_LYRICS_GROWTH).round();
                        // gpui wraps text by assuming each glyph sits right of the one before it,
                        // which right-to-left text breaks, so such lyrics are wrapped here
                        let rows = has_right_to_left(text).then(|| {
                            text.lines()
                                .map(|line| {
                                    lyrics_wrap_rows(
                                        &lyrics_parts(line, None),
                                        plain_size,
                                        wrap_width,
                                        window,
                                    )
                                    .filter(|plan| !plan.text.is_empty())
                                    .map_or_else(
                                        || vec![SharedString::from(line.to_owned())],
                                        |plan| plan.text,
                                    )
                                })
                                .collect::<Vec<_>>()
                        });
                        vec![
                            div()
                                .id("plain-lyrics")
                                .role(Role::Paragraph)
                                .aria_label(SharedString::from(text.clone()))
                                .w_full()
                                .px(verse_pad)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .text_size(plain_size)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .when(sung.mirrored, |this| this.text_right())
                                .map(|this| match (&rows, romanized.is_some()) {
                                    (None, false) => this.child(SharedString::from(text.clone())),
                                    _ => this.children(text.lines().enumerate().map(
                                        |(index, line)| {
                                            let spoken = match &rows {
                                                Some(rows) => fixed_lyrics_lane(
                                                    &rows[index],
                                                    Voice::Lead,
                                                    &sung,
                                                ),
                                                None => {
                                                    div().child(SharedString::from(line.to_owned()))
                                                }
                                            };
                                            div().flex().flex_col().child(spoken).when_some(
                                                romanized_lines
                                                    .get(index)
                                                    .filter(|line| !line.is_empty()),
                                                |this, line| {
                                                    this.child(
                                                        romanized_lyrics_lane(
                                                            (*line).to_owned(),
                                                            lane_size,
                                                            &theme,
                                                        )
                                                        .font_weight(FontWeight::NORMAL),
                                                    )
                                                },
                                            )
                                        },
                                    )),
                                })
                                .into_any_element(),
                        ]
                    }
                    _ => vec![wordless("lyrics-missing", "icons/mic-off.svg")],
                }
            }
            (None, LyricsState::Idle) => vec![empty("lyrics-idle", cx)],
            (None, LyricsState::Loading) => vec![empty("lyrics-loading", cx)],
            (None, LyricsState::Instrumental) => {
                vec![wordless("lyrics-instrumental", "icons/guitar.svg")]
            }
            (None, LyricsState::Missing) => {
                vec![wordless("lyrics-missing", "icons/mic-off.svg")]
            }
            (None, LyricsState::Failed(reason)) => {
                match Network::lost(cx) || music::trouble::offline(reason) {
                    true => vec![wordless("trouble-offline", "icons/wifi-off.svg")],
                    false => vec![empty("lyrics-failed", cx)],
                }
            }
        };

        if state == LyricsState::Ready
            && shown
            && let Some(CreditLines { from, link, by }) =
                self.credit.as_ref().map(|credit| credit.lines.clone())
        {
            let credit = body.len();
            let along = viewport_along(&scroll, credit, scroll.bounds(), drag.downward);
            let drift = self.dragged(credit, along, drag);
            drifting |= drift.is_some();
            let translation = match lines.is_some() {
                true => presentation + drift.unwrap_or_default(),
                false => px(0.),
            };
            let note = div()
                .w_full()
                .px(verse_pad)
                .pt_2()
                .flex()
                .flex_col()
                .text_size(theme.text(Text::Small))
                .text_color(quiet(&theme))
                .child(match link {
                    Some(url) => div()
                        .id("lyrics-credit-link")
                        .role(Role::Link)
                        .aria_label(from.clone())
                        .self_start()
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .on_click(move |_, _, cx| cx.open_url(url))
                        .child(from)
                        .into_any_element(),
                    None => ui::spoken("lyrics-credit-source", from).into_any_element(),
                })
                .children(by.map(|by| ui::spoken("lyrics-credit-writers", by)));
            body.push(adrift(note, translation, false, window));
        }
        if drifting {
            window.request_animation_frame();
        }

        let (over, under) = match &lines {
            Some(lines) => self.verse_slack(lyric_row_count(lines), window, cx),
            None => (px(REST), px(REST)),
        };
        // A sheet following the sung line holds that line in place when it reflows, in the same
        // frame, and a sheet the listener scrolled holds its top.
        let kept = self.followed.filter(|_| self.pinned && lines.is_some());

        let sheet = Scroller::new("lyrics", &self.verse_bar)
            .hold_while(!self.pinned || kept.is_some())
            .keep(kept)
            .reflowed(rewrapped)
            .bottom_inset(self.bottom(cx))
            .bar_bottom(self.bar_clearance)
            .when(lines.is_some(), Scroller::manual_presentation)
            .when(lines.is_some(), |this| {
                this.capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if event.button == gpui::MouseButton::Left {
                        this.release_verse(cx);
                    }
                }))
                .on_mouse_up_out(
                    gpui::MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.release_verse(cx)),
                )
            })
            .flex()
            .flex_col()
            .items_center()
            .when(shown, |this| this.items_start())
            .gap(phrase_gap)
            .flex_1()
            .min_h_0()
            .px(sheet_padding)
            .pt(over)
            .pb(under)
            .when(effects(), |this| {
                let fade = verse * VERSE_FADE;
                this.fade_edges(fade, fade)
            })
            .children(body);

        sheet.into_any_element()
    }

    /// An empty element that marks the sheet as laid out once the frame it renders in has been.
    fn witness(&self) -> impl IntoElement {
        let laid = self.laid.clone();
        canvas(move |_, _, _| laid.set(true), |_, _, _, _| {})
            .absolute()
            .size_0()
    }

    fn verse_slack(&self, count: usize, window: &Window, cx: &App) -> (Pixels, Pixels) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let view = scroll.bounds().size.height;
        if view <= px(0.) {
            window.request_animation_frame();
            return (px(REST), px(REST));
        }
        let tail = count
            .checked_sub(1)
            .and_then(|last| scroll.bounds_for_item(last))
            .map_or(px(0.), |item| item.size.height);

        (
            snapped((view * PIN).max(px(REST)), window),
            snapped((view * (1. - PIN) - tail).max(px(REST)), window),
        )
    }

    fn anchor_verse(&mut self) {
        self.pinned = true;
        self.aiming = false;
        self.rested = None;
        self.followed = None;
        self.nudged = None;
        self.plain_shift = Pixels::ZERO;
        self.plain_at = None;
    }

    /// Scrolls a plain sheet along with the song, so its end comes into view `PLAIN_TAIL` before
    /// the song ends. A reader who scrolls it moves it off that place, and it goes on at the same
    /// pace from where they left it until the follow button brings it back.
    fn scroll_plain(
        &mut self,
        position: std::time::Duration,
        singing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (_, total) = self.playback.read(cx).shown_time(cx);
        let (nudges, gliding, scroll) = {
            let bar = self.verse_bar.read(cx);
            (bar.nudges(), bar.gliding(), bar.scroll().clone())
        };
        // A new sheet is laid out only after this frame, so its reach is read again on the next.
        if self.plain_at.is_none() {
            window.request_animation_frame();
        }
        let reach = scroll.max_offset().y;
        if reach <= Pixels::ZERO || total.is_zero() {
            self.nudges = nudges;
            self.plain_at = Some(Pixels::ZERO);
            return;
        }
        let span = total.saturating_sub(PLAIN_TAIL);
        let along = match span.is_zero() {
            true => 1.,
            false => (position.as_secs_f32() / span.as_secs_f32()).min(1.),
        };
        if singing && along < 1. {
            self.keep_moving(window, cx);
        }
        let at = -scroll.offset().y;
        let due = reach * along;
        let stirred = self.nudges != nudges;
        self.nudges = nudges;
        // A wheel glide goes on moving the sheet for a while after the last nudge.
        let moved = !self.pinned
            && (gliding
                || self
                    .plain_at
                    .is_some_and(|was| f32::from(at - was).abs() > PLAIN_REST));
        if stirred || moved {
            self.pinned = false;
            self.plain_shift = at - due;
            self.plain_at = Some(at);
            return;
        }
        let goal = snapped((due + self.plain_shift).clamp(Pixels::ZERO, reach), window);
        let gap = f32::from(goal - at).abs();
        let glide = self.pinned
            && gap > PLAIN_STEP
            && px(gap) < scroll.bounds().size.height
            && !cx.reduce_motion();
        self.verse_bar.update(cx, |bar, _| match glide {
            true => bar.aim(-goal, window),
            false if gap > 0. => bar.place(-goal),
            false => {}
        });
        self.plain_at = Some(goal);
    }

    /// Seeks to a verse and holds the panel on the row it was asked for. The
    /// clock takes a moment to report the new position, and until it does the
    /// verse being sung is still the old one, which is where the panel would
    /// otherwise fly off to.
    fn seek_verse(&mut self, row: usize, position: std::time::Duration, cx: &mut Context<Self>) {
        self.pinning = Some(row);
        self.seek_lyrics(position, cx);
    }

    fn seek_lyrics(&mut self, position: std::time::Duration, cx: &mut Context<Self>) {
        self.anchor_verse();
        self.playback
            .update(cx, |playback, cx| playback.seek(position, cx));
        cx.notify();
    }

    fn pin_verse(&mut self, sung: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let scroll = self.verse_bar.read(cx).scroll().clone();
        let resting = scroll.offset().y;
        let nudges = self.verse_bar.read(cx).nudges();
        // A sheet that was off screen while the song went on, behind the fullscreen player or
        // a closed sidebar, comes back to a verse far from the one it left. It is put there
        // rather than scrolled across everything in between.
        let away = self.drawn.elapsed() >= AWAY;
        self.drawn = std::time::Instant::now();
        let far =
            matches!((self.followed, sung), (Some(left), Some(now)) if left.abs_diff(now) > 1);
        if away && far {
            self.flying = false;
            self.drifts.clear();
            self.placing = true;
        }
        if self.nudges != nudges {
            self.nudges = nudges;
            self.pinned = false;
            self.flying = false;
            self.put = None;
            self.drifts.clear();
            self.nudged = Some(std::time::Instant::now());
        }
        if !self.pinned {
            self.followed = sung;
            // Keep the reader in charge for as long as they keep moving: the timer counts from the
            // last scroll, not from the first one.
            if self.rested != Some(resting) {
                self.rested = Some(resting);
                self.nudged = Some(std::time::Instant::now());
            }
            if self.nudged.is_some_and(|at| at.elapsed() >= SETTLE) {
                self.anchor_verse();
            } else {
                return;
            }
        }
        if sung.is_none() {
            return;
        }
        // The rows a verse sits among change on the very frame it starts being sung, and their
        // bounds only settle once that frame has been laid out. Aim on the next one.
        if self.followed != sung {
            self.followed = sung;
            self.aiming = true;
            window.request_animation_frame();
            return;
        }
        let Some((row, item)) =
            sung.and_then(|index| Some((index, scroll.bounds_for_item(index)?)))
        else {
            return;
        };
        let view = scroll.bounds();
        // A break left early gives up its room as it closes, moving the lines after it, so the
        // verse is aimed at where it stands once the break has shut.
        let (closing, above) = self
            .break_closing
            .map_or((px(0.), px(0.)), |(at, closing)| {
                (
                    closing,
                    match at < row {
                        true => closing,
                        false => px(0.),
                    },
                )
            });
        // Preserve the fractional target. Spring scrolls are presented by the compositor, so the
        // text never has to walk the raster grid while the layer is settling.
        let goal = anchored_lyrics_offset(
            view.origin.y,
            item.origin.y - above,
            view.size.height,
            (scroll.max_offset().y - closing).max(px(0.)),
        );
        if !self.aiming {
            // The verse was put before its rows had their final sizes, so the place it belongs
            // has moved under it. Put it again, without dragging the rows along.
            let moved = self
                .put
                .is_some_and(|(put, at)| put == row && f32::from(goal - at).abs() > PUT_REST);
            if moved {
                self.flying = false;
                self.put = Some((row, goal));
                self.verse_bar.update(cx, |bar, _| bar.place(goal));
            }
            return;
        }
        self.aiming = false;
        self.flown(goal, scroll.offset().y);
        match std::mem::take(&mut self.placing) || cx.reduce_motion() {
            true => {
                self.put = Some((row, goal));
                self.verse_bar.update(cx, |bar, _| bar.place(goal));
            }
            false => {
                self.put = None;
                self.verse_bar.update(cx, |bar, _| bar.aim(goal, window));
            }
        }
    }

    fn pin(&mut self, sections: &Sections, window: &Window, cx: &Context<Self>) {
        let Some(index) = sections.current_index() else {
            self.anchor = false;
            return;
        };

        let handle = self.scroll.0.borrow().base_handle.clone();
        if handle.bounds().size.height <= px(0.) {
            window.request_animation_frame();
            return;
        }

        let goal = Self::pinned_offset(index, window, cx);
        handle.set_offset(gpui::point(handle.offset().x, -goal));
        self.queue_pin = Some(Pinned {
            goal,
            rows: sections.len(),
            rested: None,
            nudges: self.scrollbar.read(cx).nudges(),
        });
        self.anchor = false;
    }

    /// Applies the last pin again when rows arrive under it, as when the upcoming songs load
    /// after the restored one and gpui clamped the pin short. It lets go once the pin lands or
    /// the queue is scrolled away from where it rested.
    fn settle_pin(&mut self, sections: &Sections, cx: &App) {
        let Some(pinned) = self.queue_pin else {
            return;
        };
        let handle = self.scroll.0.borrow().base_handle.clone();
        let at = -handle.offset().y;
        let moved = self.scrollbar.read(cx).nudges() != pinned.nudges
            || pinned
                .rested
                .is_some_and(|rested| (at - rested).abs() > px(0.5));
        if at >= pinned.goal - px(0.5) || moved {
            self.queue_pin = None;
            return;
        }
        self.queue_pin = Some(match sections.len() == pinned.rows {
            true => Pinned {
                rested: Some(at),
                ..pinned
            },
            false => {
                handle.set_offset(gpui::point(handle.offset().x, -pinned.goal));
                Pinned {
                    rows: sections.len(),
                    rested: None,
                    ..pinned
                }
            }
        });
    }

    /// How far `pin` scrolls the queue so the previous song is the only history row left above
    /// the now-playing heading. A queue without history stays at the top. gpui clamps the
    /// offset when it lays the list out, so a queue too short to scroll stays where it fits.
    fn pinned_offset(index: usize, window: &Window, cx: &App) -> Pixels {
        let row = snapped(cx.theme().metrics.list_row, window);
        row * index.saturating_sub(2) as f32
    }

    /// Where the queue rests once `pin` has placed the now-playing row, in scrolled pixels,
    /// clamped the way gpui clamps the list. Zero while nothing is playing, so a recall falls
    /// back to the top, and None before the list has been laid out.
    fn resting_offset(&self, sections: &Sections, window: &Window, cx: &App) -> Option<Pixels> {
        let handle = self.scroll.0.borrow().base_handle.clone();
        if handle.bounds().size.height <= px(0.) {
            return None;
        }
        let Some(index) = sections.current_index() else {
            return Some(Pixels::ZERO);
        };
        let goal = Self::pinned_offset(index, window, cx);
        Some(goal.clamp(Pixels::ZERO, handle.max_offset().y))
    }

    /// The name and page of the collection the current track was queued from. `None` for a track
    /// added on its own or an origin without a name, so the header shows no source.
    fn playing_from(
        &self,
        origin: &state::Origin,
        cx: &App,
    ) -> Option<(SharedString, Destination)> {
        let id = SharedString::from(origin.id.clone());
        let place = match origin.whence {
            Whence::Album => Destination::Album(id),
            Whence::Playlist => Destination::Playlist(id),
            Whence::Artist => Destination::Artist(id),
            Whence::Radio => Destination::Song(id),
            Whence::CollectionRadio(RadioSeed::Album) => Destination::Album(id),
            Whence::CollectionRadio(RadioSeed::Playlist) => Destination::Playlist(id),
            Whence::CollectionRadio(RadioSeed::Artist) => Destination::Artist(id),
            Whence::Saved | Whence::Local => Destination::Library(LibraryTab::Songs),
        };
        let name = match origin.whence {
            Whence::Saved => match Sonora::global(cx).library.read(cx).shape(Shelf::Streaming) {
                Shape::Saved => t!("library-liked-songs"),
                Shape::Catalog(_) => t!("nav-songs"),
            },
            Whence::Local => t!("nav-local"),
            Whence::Radio | Whence::CollectionRadio(_) => {
                t!("queue-from-radio", name = origin.name.as_deref()?)
            }
            Whence::Album | Whence::Playlist | Whence::Artist => origin.name.clone()?,
        };

        Some((name, place))
    }

    fn rows(
        &self,
        listing: QueueView,
        sections: Sections,
        cx: &mut Context<Self>,
    ) -> gpui::UniformList {
        let remote = !listing.editable();
        let from = listing
            .origin(cx)
            .and_then(|origin| self.playing_from(&origin, cx));
        let drop_gap = self.drop_gap;
        let upcoming = sections.upcoming;
        let audible = listing.playing;
        // A uniform list only draws rows inside its padding, so the space under a see-through
        // player bar is made of blank rows, which keeps the songs scrolling under it drawn.
        let under = (self.bottom(cx) / cx.theme().metrics.list_row).ceil() as usize;

        uniform_list(
            "queue-rows",
            sections.len() + under + TAIL_ROWS,
            cx.processor(move |_, range: Range<usize>, window, cx| {
                let reach = (range.len() as f32 * PREFETCH_REACH).ceil() as usize;
                let near = (range.start.saturating_sub(reach)..range.start)
                    .chain(range.end..(range.end + reach).min(sections.len()));
                let revision = listing.revision(cx);
                let row = |index, cx: &mut Context<Self>| match sections.slot(index) {
                    None => div().into_any_element(),
                    Some(Slot::Header(key)) => {
                        let label = section_label(key, cx);
                        match (key, from.clone()) {
                            ("queue-now-playing", Some((name, place))) => label
                                .w_full()
                                .min_w_0()
                                .overflow_hidden()
                                .gap_1()
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(cx.theme().text(Text::Small))
                                        .text_color(cx.theme().muted_foreground)
                                        .child(BULLET),
                                )
                                .child(faint(cx).child(ui::spoken("queue-from", t!("queue-from"))))
                                .child(source_link(name, place, cx))
                                .into_any_element(),
                            _ => label.into_any_element(),
                        }
                    }
                    Some(Slot::Track(position)) => {
                        let Some(track) = listing.track(position, cx) else {
                            return div().into_any_element();
                        };
                        let drop_line = match (position.upcoming(), drop_gap) {
                            (Some(queued), Some(gap)) if gap == queued => Some(Edge::Above),
                            (Some(queued), Some(gap))
                                if gap == upcoming && queued + 1 == upcoming =>
                            {
                                Some(Edge::Below)
                            }
                            _ => None,
                        };
                        let look = RowLook {
                            playing: audible && position == QueuePosition::Current,
                            drop_line,
                            queued: sections.kind(position) == Some(state::QueueKind::Queued),
                            remote,
                            recommended: listing.recommended(position, cx),
                        };
                        let place = track_place(&sections, position);
                        Self::row(
                            track,
                            index,
                            position,
                            revision,
                            (look, &listing),
                            place,
                            cx,
                        )
                        .into_any_element()
                    }
                };
                let rows = range.map(|index| row(index, cx)).collect();
                for index in near {
                    prefetch(row(index, cx), window, cx);
                }
                rows
            }),
        )
    }
}

impl Render for Aside {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scrollbar.read(cx).sync();
        let listing = self.playback.read(cx).shown_queue(cx);
        let sections = listing.sections.clone();
        let remote = !listing.editable();
        let empty = sections.is_empty();
        if !cx.has_active_drag() {
            self.drop_gap = None;
        }

        if self.past_len != sections.past {
            self.past_len = sections.past;
            self.anchor = true;
        }
        let queue_track = listing
            .track(QueuePosition::Current, cx)
            .and_then(|track| track.id);
        if self.queue_track != queue_track {
            self.queue_track = queue_track;
            self.anchor = true;
        }
        if self.tab == SideTab::Queue {
            self.settle_pin(&sections, cx);
        }
        if self.anchor && self.tab == SideTab::Queue {
            self.pin(&sections, window, cx);
        }

        div()
            .id("aside")
            .role(Role::Complementary)
            .aria_label(match self.tab {
                SideTab::Queue => t!("queue-title"),
                SideTab::Lyrics => t!("lyrics-title"),
                SideTab::Members => t!("members-title"),
            })
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .on_drag_move(cx.listener(|this, _: &DragMoveEvent<DraggedPin>, _, cx| {
                if this.drop_gap.take().is_some() {
                    cx.notify();
                }
            }))
            .on_drag_move(
                cx.listener(|this, _: &DragMoveEvent<ExternalPaths>, _, cx| {
                    if this.drop_gap.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .when(self.titled || self.tab == SideTab::Queue, |this| {
                this.child(self.header(&sections, remote, window, cx))
            })
            .child(
                div()
                    .id("queue-drop")
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .when(self.tab == SideTab::Queue && !remote, |this| {
                        this.on_drop(cx.listener(|this, dragged: &DraggedPin, _, cx| {
                            this.land(Dragged::Pin(dragged), cx)
                        }))
                        .on_drop(cx.listener(
                            |this, dragged: &ExternalPaths, _, cx| {
                                this.land(Dragged::Paths(dragged.paths()), cx)
                            },
                        ))
                    })
                    .when(self.tab == SideTab::Lyrics, |this| {
                        this.child(self.verses(window, cx)).child(self.witness())
                    })
                    .when(self.tab == SideTab::Queue && empty, |this| {
                        this.child(
                            vacant(t!("queue-empty"), cx)
                                .id("queue-empty")
                                .role(Role::Label)
                                .aria_value(t!("queue-empty"))
                                .flex_1(),
                        )
                    })
                    .when(self.tab == SideTab::Queue && !empty, |this| {
                        this.child(
                            div().flex_1().min_h_0().child(
                                Scroller::listing("queue-rows", &self.scrollbar)
                                    .bottom_inset(self.bottom(cx))
                                    .bar_bottom(self.bar_clearance)
                                    .when(effects(), |this| {
                                        let under = match self.titled {
                                            true => Pixels::ZERO,
                                            false => px(FADE * 0.5),
                                        };
                                        // Beside a floating island the rows fade out at the foot
                                        // as the page does. The fullscreen queue keeps its own.
                                        let island = self.titled && PlayerBar::floating(window, cx);
                                        let under = match island {
                                            true => under.max(cx.theme().metrics.inset),
                                            false => under,
                                        };
                                        let scrolled =
                                            -self.scroll.0.borrow().base_handle.offset().y
                                                > px(0.5);
                                        let over = match scrolled {
                                            true => cx.theme().metrics.pad * 2.,
                                            false => Pixels::ZERO,
                                        };
                                        this.fade_edges(over, under)
                                    })
                                    .child(
                                        self.rows(listing, sections.clone(), cx)
                                            .px_2()
                                            .pt(cx.theme().metrics.pad)
                                            .track_scroll(&self.scroll)
                                            .size_full(),
                                    ),
                            ),
                        )
                    })
                    .when(self.titled, |this| {
                        this.children(self.follow(cx))
                            .children(self.recall(&sections, window, cx))
                    }),
            )
            .children(self.menu(cx))
    }
}

/// The part of a queue row that names who queued the song: a bullet, their round picture or
/// initials, and "Added by NAME".
fn adder(added: &Contributor, theme: &ui::Theme) -> Div {
    let face = theme.text(Text::Small) * ADDER_FACE;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .child(BULLET)
        .child(match &added.avatar {
            Some(image) => Avatar::new(Some(image.clone()))
                .size(face)
                .into_any_element(),
            None => Initials::new(added.name.clone(), face).into_any_element(),
        })
        .child(t!("queue-added-by", name = added.name.as_str()))
}

/// Where the song at `position` stands among every song the queue lists, counted from one and
/// leaving out the section headings, and how many songs that is.
fn track_place(sections: &Sections, position: QueuePosition) -> (usize, usize) {
    let current = usize::from(sections.current);
    let before = match position {
        QueuePosition::Past(at) => at,
        QueuePosition::Current => sections.past,
        QueuePosition::Upcoming(at) => sections.past + current + at,
    };
    (before + 1, sections.past + current + sections.upcoming)
}

fn source_link(name: SharedString, to: Destination, cx: &App) -> impl IntoElement {
    let theme = *cx.theme();
    let text = StyledText::new(name.clone());
    let layout = text.layout().clone();

    div()
        .id("queue-source")
        .role(Role::Link)
        .aria_label(name.clone())
        .min_w_0()
        .flex_shrink(1.)
        .truncate()
        .tails()
        .text_size(theme.text(Text::Small))
        .text_color(theme.muted_foreground)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(|style| style.underline())
        .link(to)
        .child(text)
        .tip_clipped(name, layout, Perch::Above)
        .glowed_text(theme.muted_foreground, theme.foreground)
}

/// Rows that `lyrics_wrap_rows` already broke, one line each. They never wrap again, because at
/// some window sizes gpui finds a row that measured as fitting a hair too wide and would push its
/// last word onto a line of its own.
fn fixed_lyrics_lane(rows: &[SharedString], voice: Voice, sung: &Sung) -> Div {
    div()
        .flex()
        .flex_col()
        .children(rows.iter().map(move |row| {
            raised(
                div()
                    .relative()
                    .w_full()
                    .whitespace_nowrap()
                    .when(hugs_end(voice, sung.mirrored), |this| this.text_right())
                    .child(row.clone()),
                sung.rise,
                sung.off_grid,
            )
        }))
}

/// One verse drawn the way the sheet draws it at rest, with its karaoke sweep at `position` and
/// its romanized lane, but without the sheet's pointer handling, drift or growth animations.
pub(crate) fn verse(
    line: &music::LyricsLine,
    look: VerseLook,
    position: std::time::Duration,
    theme: &ui::Theme,
) -> Div {
    let karaoke = look.karaoke && effects();
    let ended = line_has_passed(line, position);
    let worded = karaoke && line.worded() && line.words.is_some();
    let tint = match (look.active, ended) {
        (true, _) if worded => quiet(theme),
        (true, _) => theme.foreground,
        (false, true) => quiet(theme).opacity(PAST),
        (false, false) => quiet(theme).opacity(AHEAD),
    };
    let mirrored = right_to_left(&line.text);
    let sung = Sung {
        karaoke,
        lane: look.lane,
        scripts: look.scripts,
        theme: *theme,
        karaoke_tint: karaoke_tint(line, look.active, position, theme),
        rise: px(0.),
        swell: false,
        off_grid: false,
        fit: 1.,
        size: look.size,
        rise_steps: 1.,
        glow: false,
        pace: f32::INFINITY,
        mirrored,
    };
    let primary = match (
        worded && primary_karaoke_visible(line, look.active, position),
        line.words.as_deref(),
    ) {
        (true, Some(words)) => karaoke_lane(
            &loose_plan(&line.text, words),
            line.start,
            words,
            position,
            look.size,
            line.voice,
            &sung,
        ),
        _ => div()
            .w_full()
            .when(hugs_end(line.voice, mirrored), |this| this.text_right())
            .child(SharedString::from(line.text.clone())),
    };
    let active_size = active_verse_size(look.size);
    let haze = match effects() {
        true => look.haze,
        false => 0.,
    };

    div()
        .w_full()
        .px(look.size * VERSE_SIDE_PADDING)
        .py(look.size * VERSE_PADDING)
        .text_size(match look.active {
            true => active_size,
            false => look.size,
        })
        .line_height(active_size * ui::LEADING)
        .text_color(tint)
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .when(hugs_end(line.voice, mirrored), |this| {
                    this.items_end().text_right()
                })
                .child(primary)
                .when_some(
                    selected_romanization(&line.romanized, look.scripts),
                    |this, text| this.child(romanized_lyrics_lane(text, look.lane, theme)),
                ),
        )
        .when(haze > 0., |this| this.opacity(1. - VEIL * haze))
        .map(|this| match look.size * BLUR * haze {
            soft if soft > HAZE_LEAST => this.blur(soft),
            _ => this,
        })
}

/// The verse and lane sizes the sheet sets at `scale`, in the side panel or in Now playing,
/// leaving out how much a large window grows Now playing's.
pub(crate) fn verse_sizes(panel: bool, scale: f32, theme: &ui::Theme) -> (Pixels, Pixels) {
    let verse = match panel {
        true => theme.text(Text::Large),
        false => theme.text(Text::Title) + FULLSCREEN_VERSE_GROWTH,
    };
    (verse * scale, theme.text(Text::Body) * scale)
}

/// The gap between lyric phrases, scaled with the text in both the sheet and its preview.
pub(crate) fn verse_gap(verse: Pixels) -> Pixels {
    verse * VERSE_GAP
}

// a lane with no measured plan of its own, split on the spot
fn loose_plan(line: &str, words: &[music::LyricsWord]) -> Wrapped {
    let parts = karaoke_parts(line, words);
    let fragments = parts
        .iter()
        .map(|(text, _)| SharedString::from(text.clone()))
        .collect::<Vec<_>>();
    let spoken = parts.iter().map(|(_, word)| *word).collect::<Vec<_>>();
    Wrapped {
        rtl: right_to_left(line),
        spans: Vec::new(),
        fragments,
        spoken,
        rows: Vec::new(),
        widths: Vec::new(),
        text: Vec::new(),
        cells: Vec::new(),
        letters: Vec::new(),
    }
}

fn karaoke_lane(
    plan: &Wrapped,
    line_start: std::time::Duration,
    words: &[music::LyricsWord],
    position: std::time::Duration,
    verse: Pixels,
    voice: Voice,
    sung: &Sung,
) -> Div {
    let edge_fade = verse * REVEAL;
    let Wrapped {
        fragments, spoken, ..
    } = plan;
    let windows = (0..words.len())
        .map(|word| karaoke_window(line_start, words, word))
        .collect::<Vec<_>>();
    let windows = paced(windows, words, sung.pace);
    let sweep = |word: usize| match windows.get(word) {
        Some(&(start, end)) => progress_between(start, end, position),
        None => 0.,
    };
    // the letters move by spoken unit, which splits a long syllable written without spaces
    let (units, moments) = spoken_units(plan, &windows);
    let unit_of = |fragment: usize| units.get(fragment).copied().unwrap_or(fragment);
    let rise_of = |first: usize, last: usize| match (moments.get(first), moments.get(last)) {
        (Some(&(start, _)), Some(&(_, end))) => rising(start, end, position),
        _ => 0.,
    };
    let glow_of = |unit: usize| match moments.get(unit) {
        Some(&(start, end)) if sung.glow => glowing(start, end, position),
        _ => 0.,
    };
    let swells_of = |unit: usize| {
        moments
            .get(unit)
            .is_some_and(|&(start, end)| end.saturating_sub(start).as_secs_f32() > SWELL_SHORT)
    };
    let swell_of = |unit: usize, letter: usize, letters: usize| match moments.get(unit) {
        Some(&(start, end)) if sung.swell => swelling(start, end, position, letter, letters),
        _ => 0.,
    };
    // a right-to-left line is read from its right edge, so its fill grows from there, and the
    // text inside it hangs from that edge to line up with the text beneath
    let rtl = plan.rtl;
    let overlay = |text: SharedString, reveal: Reveal, tint: gpui::Hsla| {
        div()
            .absolute()
            .map(|this| match rtl {
                true => this.right_0(),
                false => this.left_0(),
            })
            .top_0()
            .bottom_0()
            .map(|this| match reveal.width {
                Some(width) => this.w(width),
                None => this.w(relative(reveal.share)),
            })
            .overflow_hidden()
            .text_color(tint)
            .when(reveal.soft > px(0.), |this| match rtl {
                true => this.fade_sides(reveal.soft, px(0.)),
                false => this.fade_sides(px(0.), reveal.soft),
            })
            .child(
                div()
                    .whitespace_nowrap()
                    .when(rtl, |this| this.absolute().top_0().right_0())
                    .child(text),
            )
    };
    let lit = |text: SharedString, reveal: Reveal| {
        div()
            .relative()
            .flex_none()
            .whitespace_nowrap()
            .child(text.clone())
            .when(reveal.shown, |this| {
                this.child(overlay(text, reveal, sung.karaoke_tint))
            })
    };

    match plan.rows.is_empty() {
        false => div()
            .flex()
            .flex_col()
            .text_left()
            .children((0..plan.rows.len()).map(|row| {
                let reveal = revealed(plan, row, &windows, position, edge_fade, sung.fit);
                let paint = || lit(plan.text[row].clone(), reveal);
                div()
                    .flex()
                    .when(hugs_end(voice, sung.mirrored), |this| this.justify_end())
                    .child(risen_row(
                        plan,
                        row,
                        reveal,
                        &paint,
                        Letters {
                            rise: &rise_of,
                            glow: &glow_of,
                            swell: &swell_of,
                            swells: &swells_of,
                            unit: &unit_of,
                        },
                        verse,
                        sung,
                    ))
            })),
        true => div()
            .flex()
            .flex_wrap()
            // right-to-left words flow from the right, where row-reverse starts, so for them
            // the far end of a row is its left
            .when(rtl, |this| this.flex_row_reverse())
            .text_left()
            .when(hugs_end(voice, sung.mirrored) != rtl, |this| {
                this.justify_end()
            })
            .children((0..fragments.len()).map(|index| {
                let share = sweep(spoken.get(index).copied().unwrap_or(index));
                let reveal = Reveal {
                    shown: share > 0.,
                    width: None,
                    share,
                    soft: match share < 1. {
                        true => edge_fade * ((1. - share) / LANDING).min(1.),
                        false => px(0.),
                    },
                };
                let unit = unit_of(index);
                let share = rise_of(unit, unit);
                raised(
                    lit(fragments[index].clone(), reveal),
                    sung.rise * share,
                    sung.off_grid,
                )
            })),
    }
}

/// How the letters of a karaoke row move at the current position, asked per word.
struct Letters<'a> {
    /// How far a word on screen has risen, from 0 on the line to 1, given its first and last
    /// spoken syllable.
    rise: &'a dyn Fn(usize, usize) -> f32,
    /// The opacity of a word's glow, 0 where it does not glow.
    glow: &'a dyn Fn(usize) -> f32,
    /// How much larger the `letter`th of a word's `letters` is drawn than its own size, 0 where
    /// it is not swollen.
    swell: &'a dyn Fn(usize, usize, usize) -> f32,
    /// Whether a word is held long enough to swell at all.
    swells: &'a dyn Fn(usize) -> bool,
    /// The spoken unit a fragment of the row belongs to, which every other question is asked by.
    unit: &'a dyn Fn(usize) -> usize,
}

/// One letter of a karaoke row and how it stands at the current position.
#[derive(Clone, Copy)]
struct Mark {
    /// Which word on screen it belongs to, counted along the row.
    word: usize,
    /// Where the letter starts along the row.
    start: Pixels,
    /// Where the next letter starts, or the row ends.
    end: Pixels,
    /// The point of its word on screen it swells away from: the word's start when the word ends
    /// the row, so it grows into the free room after it, and the word's middle otherwise.
    anchor: Pixels,
    /// How far it has risen, from 0 to 1.
    share: f32,
    /// The opacity of its word's glow.
    glow: f32,
    /// How much larger it is drawn than its own size.
    grown: f32,
    /// Whether its word swells, which keeps its row drawn letter by letter the whole time its
    /// verse is sung, so the row never changes how it is drawn in the middle of a syllable.
    big: bool,
}

/// One measured row of a karaoke verse whose words rise one after another as the sweep reaches
/// them, with a faint glow over a long held syllable whose letters also swell a little.
/// Every letter is its own whole glyph at the place the row's shaping gave it, so a letter moves
/// without cutting into its neighbours, and the sweep is laid over each letter from the same
/// front so its soft edge runs across them unbroken. A row whose letters all stand together is
/// drawn whole by `paint`.
fn risen_row(
    plan: &Wrapped,
    row: usize,
    reveal: Reveal,
    paint: &dyn Fn() -> Div,
    letters: Letters,
    verse: Pixels,
    sung: &Sung,
) -> Div {
    // the cells were measured at the active size, and a verse drawn smaller scales them down
    let cells = plan.cells.get(row).map(Vec::as_slice).unwrap_or_default();
    let texts = plan.letters.get(row).map(Vec::as_slice).unwrap_or_default();
    let word_of = |fragment: usize| (letters.unit)(fragment);
    let row_width = plan.rows[row]
        .clone()
        .map(|index| plan.widths.get(index).copied().unwrap_or(px(0.)))
        .fold(px(0.), |sum, width| sum + width)
        * sung.fit;
    let moving = sung.rise > px(0.);
    // each spoken syllable of the row with its first cell and how many cells it has
    let mut syllables: Vec<(usize, usize, usize)> = Vec::new();
    let mut first = 0;
    while first < cells.len() {
        let word = word_of(cells[first].1);
        let count = cells[first..]
            .iter()
            .take_while(|&&(_, fragment)| word_of(fragment) == word)
            .count();
        syllables.push((word, first, count));
        first += count;
    }
    // syllables written together, like "On" and "ly", make one word on screen, which rises and
    // swells as one so it never breaks into a staircase
    let mut marks: Vec<Mark> = Vec::with_capacity(cells.len());
    let mut at = 0;
    while at < syllables.len() {
        let joined = syllables[at + 1..]
            .iter()
            .zip(&syllables[at..])
            .take_while(|&(&(_, next, _), &(_, _, _))| {
                let left = plan
                    .fragments
                    .get(cells[next - 1].1)
                    .map_or("", |text| text.as_ref());
                let right = plan
                    .fragments
                    .get(cells[next].1)
                    .map_or("", |text| text.as_ref());
                !separable(left, right)
            })
            .count();
        let group = &syllables[at..=at + joined];
        let (first_word, first_cell, _) = group[0];
        let (last_word, last_cell, last_count) = group[group.len() - 1];
        let cells_end = last_cell + last_count;
        let count = cells_end - first_cell;
        let from = cells[first_cell].0 * sung.fit;
        let end = cells
            .get(cells_end)
            .map_or(row_width, |next| next.0 * sung.fit);
        let anchor = match cells_end >= cells.len() {
            true => from,
            false => (from + end) / 2.,
        };
        let share = match moving {
            true => {
                ((letters.rise)(first_word, last_word) * sung.rise_steps).round() / sung.rise_steps
            }
            false => 0.,
        };
        let big = sung.swell && group.iter().any(|&(word, _, _)| (letters.swells)(word));
        // a word that ends its row grows into the free room after it, and any other one only as
        // far as leaves the spaces around it open
        let room = match cells_end >= cells.len() {
            true => 1.,
            false => (SWELL_ROOM * 2. * sung.size.as_f32() / (end - from).as_f32().max(1.) / SWELL)
                .min(1.),
        };
        for &(word, syllable_cell, syllable_count) in group {
            let glow = (letters.glow)(word);
            for cell in syllable_cell..syllable_cell + syllable_count {
                let letter = cell - first_cell;
                marks.push(Mark {
                    word: at,
                    start: cells[cell].0 * sung.fit,
                    end: cells
                        .get(cell + 1)
                        .map_or(row_width, |next| next.0 * sung.fit),
                    anchor,
                    share,
                    glow,
                    grown: match big {
                        true => {
                            room * group
                                .iter()
                                .map(|&(word, _, _)| (letters.swell)(word, letter, count))
                                .fold(0., f32::max)
                        }
                        false => 0.,
                    },
                    big,
                });
            }
        }
        at += group.len();
    }
    let together = marks.first().is_none_or(|first| {
        marks
            .iter()
            .all(|mark| mark.share == first.share && mark.glow <= 0. && !mark.big)
    });
    if together {
        let share = marks.first().map_or(0., |mark| mark.share);
        return raised(paint(), sung.rise * share, sung.off_grid);
    }

    let rtl = plan.rtl;
    let bleed = verse * SLICE_BLEED;
    let place = move |this: Div, near: Pixels| match rtl {
        true => this.right(near),
        false => this.left(near),
    };
    let tint = sung.karaoke_tint;
    let front = reveal.width.unwrap_or(row_width * reveal.share);
    // the fill as the words are timed, before `revealed` stretched it to carry the soft edge past
    // the row's ends, so a syllable's first letter starts to glow just as the syllable starts
    let timed = match reveal.width.is_some() && row_width > px(0.) {
        true => front * (row_width / (row_width + reveal.soft)),
        false => front,
    };
    let blur = (verse * GLOW_BLUR).max(GLOW_BLUR_LEAST);
    // a right-to-left word is drawn whole, since its letters join across its syllables and
    // shaping them one by one would break them apart
    let mut pieces: Vec<(Mark, SharedString)> = Vec::with_capacity(marks.len());
    for (mark, text) in marks.iter().zip(texts) {
        match pieces.last_mut() {
            Some((last, joined)) if rtl && last.word == mark.word => {
                last.end = mark.end;
                // a joined word glows and swells only as far as all of it does, so a syllable
                // not yet sung never lights up early
                last.glow = last.glow.min(mark.glow);
                last.grown = last.grown.min(mark.grown);
                *joined = SharedString::from(format!("{joined}{text}"));
            }
            _ => pieces.push((*mark, text.clone())),
        }
    }
    let glyphs = pieces.iter().map(|(mark, text)| {
        // a swollen letter is drawn at the size it has grown to rather than scaled as a layer,
        // which would soften it, and its box is the letter's own box at that size
        let drawn = match mark.grown > 0. {
            true => {
                (sung.size.as_f32() * (1. + mark.grown) / SIZE_STEP).round() * SIZE_STEP
                    / sung.size.as_f32()
            }
            false => 1.,
        };
        let width = mark.end - mark.start;
        // how far past the letter's start the sweep has reached
        let reached = front - mark.start;
        // a letter glows as far as the fill has crossed it, so the glow follows the fill
        let glow = match reveal.shown && width > px(0.) {
            true => mark.glow * ease_in_out(((timed - mark.start) / width).clamp(0., 1.)),
            false => 0.,
        };
        // a glowing letter lets some of its glow through
        let lit = tint.opacity(1. - GLOW_SEE * (glow / GLOW_MOST).min(1.));
        // the letter moves away from its anchor by its exact growth rather than by the stepped
        // size it is drawn at, since one size step moves a letter far from its anchor by a
        // whole pixel or more, and the box reaches `bleed` past the letter on every side, so
        // nothing it paints is cut
        let near = mark.anchor + (mark.start - mark.anchor) * (1. + mark.grown) - bleed * drawn;
        let span = (width + bleed * 2.) * drawn;
        // A letter that never moves, in a verse kept on the grid, stays hinted on a whole-pixel
        // baseline as the whole row draws it, so it never shifts when a neighbour starts to glow.
        // Every box inside keeps its fraction across, since a rounded one would shift the letter.
        let rest = !sung.off_grid && mark.share <= 0. && drawn == 1.;
        let grid = move |this: Div| match rest {
            true => this.pixel_snap(true).pixel_snap_x(false),
            false => this,
        };
        let glyph = || {
            grid(place(div().absolute().top(bleed), bleed * drawn))
                .whitespace_nowrap()
                .child(text.clone())
        };
        let full = reveal.shown && reached - reveal.soft >= width + bleed;
        let partly = reveal.shown && !full && reached > -bleed;
        let halo = (glow > 0.).then(|| {
            glyph()
                .text_color(gpui::transparent_black())
                .text_shadow([TextShadow {
                    color: tint.opacity(glow),
                    offset: Point::default(),
                    blur: blur * drawn,
                }])
        });
        let sweep = partly.then(|| {
            let soft = reveal.soft * drawn;
            grid(place(div().absolute().top_0().bottom_0(), px(0.)))
                .w((reached + bleed) * drawn)
                .overflow_hidden()
                .text_color(lit)
                .map(|this| match rtl {
                    true => this.fade_sides(soft, px(0.)),
                    false => this.fade_sides(px(0.), soft),
                })
                .child(glyph())
        });
        let letter = grid(place(div().absolute().top(-bleed).bottom(-bleed), near))
            .w(span)
            .when(drawn != 1., |this| this.text_size(sung.size * drawn))
            .children(halo)
            .child(glyph())
            // a sung letter lies over its unsung self, as the sweep does while it crosses it, so
            // it keeps its colour when the sweep moves on
            .when(full, |this| this.child(glyph().text_color(lit)))
            .children(sweep);
        // a larger letter sits centred on its line, so it rises by what that moves its baseline
        // and grows up from where it stands
        let lift = sung.rise * mark.share + sung.size * BASELINE * (drawn - 1.);
        risen(letter, lift, bleed)
    });

    // the letters keep the unrounded places the shaping gave them, so a letter stands where the
    // whole row draws it however the row lands on the pixel grid
    div()
        .relative()
        .flex_none()
        .pixel_snap(false)
        .child(paint().invisible())
        .children(glyphs)
}

/// Raises a positioned element by `rise` through layout. Its parent opts out of pixel snapping,
/// so the rise keeps its fraction and its text is drawn at a quarter pixel rather than stepping
/// a whole one or softening in a layer. `above` is how far the element already reaches above its
/// place.
fn risen(word: Div, rise: Pixels, above: Pixels) -> Div {
    match rise > px(0.) {
        true => word.top(-above - rise),
        false => word,
    }
}

/// Raises an element in the flow by `rise`, in a wrapper that keeps its place on the pixel grid
/// and lets the element inside move between pixels. An element at rest stays on the grid unless
/// `off_grid` asks it to be drawn the way it is when it moves.
fn raised(word: Div, rise: Pixels, off_grid: bool) -> Div {
    match rise > px(0.) || off_grid {
        true => div().pixel_snap(false).child(risen(word, rise, px(0.))),
        false => word,
    }
}

/// How far a fully risen letter of a `verse` sized line stands above it, in whole device pixels
/// at `scale` so a risen letter sits on the pixel grid.
fn letter_rise(verse: Pixels, scale: f32) -> Pixels {
    px((verse.as_f32() * LETTER_RISE * scale).round().max(1.) / scale)
}

/// How far a syllable sung from `start` to `end` has risen at `position`, from 0 to 1. Its letters
/// rise together, so a word never breaks into a staircase, in a slow rise that starts when the
/// sweep reaches it and keeps going while the sweep crosses the rest of the line. A syllable held
/// longer than `RISE_LEAST` stretches the rise to its own length. The result depends only on the
/// position, so a seek lands every word where it belongs.
/// The spoken units a line moves by, one for every fragment of `plan`, and when each unit is
/// sung. A word written without spaces and timed as one syllable, like a line of Japanese sung
/// as a single word, is sung a character at a time, so each of its fragments becomes a unit of
/// its own over an even share of the word's time. Any other word is one unit.
fn spoken_units(
    plan: &Wrapped,
    windows: &[(std::time::Duration, std::time::Duration)],
) -> (Vec<usize>, Vec<(std::time::Duration, std::time::Duration)>) {
    let mut units = Vec::with_capacity(plan.spoken.len());
    let mut moments = Vec::new();
    let mut index = 0;
    while index < plan.spoken.len() {
        let word = plan.spoken[index];
        let count = plan.spoken[index..]
            .iter()
            .take_while(|&&other| other == word)
            .count();
        let (start, end) = windows.get(word).copied().unwrap_or_default();
        let unspaced = count > 1
            && plan.fragments[index..index + count].iter().all(|fragment| {
                fragment
                    .chars()
                    .all(|letter| wide(letter) || letter.is_whitespace())
            });
        match unspaced {
            true => {
                let span = end.saturating_sub(start);
                for part in 0..count {
                    units.push(moments.len());
                    moments.push((
                        start + span.mul_f32(part as f32 / count as f32),
                        start + span.mul_f32((part + 1) as f32 / count as f32),
                    ));
                }
            }
            false => {
                units.extend(std::iter::repeat_n(moments.len(), count));
                moments.push((start, end));
            }
        }
        index += count;
    }
    (units, moments)
}

fn rising(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    let held = end.saturating_sub(start);
    let span = held.max(std::time::Duration::from_secs_f32(RISE_LEAST));
    let progress = progress_between(start, start + span, position);
    1. - (1. - progress) * (1. - progress)
}

/// The opacity of the glow over a syllable sung from `start` to `end`, at `position`. Only a
/// syllable held past `GLOW_SHORT` glows, from the moment it starts. The glow holds through the
/// syllable, keeps brightening through the first half of a hold past `GLOW_LONG`, and fades out
/// once the syllable ends. Each letter shows only as much of it as the fill has reached, so the
/// glow spreads across the word with the fill.
fn glowing(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    let held = end.saturating_sub(start);
    let secs = held.as_secs_f32();
    let weight = ((secs - GLOW_SHORT) / (GLOW_LONG - GLOW_SHORT)).clamp(0., 1.);
    if weight <= 0. || position < start {
        return 0.;
    }
    let fade = held
        .div_f32(3.)
        .min(std::time::Duration::from_secs_f32(GLOW_FADE));
    let gone = ease_in_out(progress_between(end, end + fade, position));
    let longer = ease_in_out(((secs - GLOW_LONG) / (GLOW_LONGEST - GLOW_LONG)).clamp(0., 1.));
    let swell = ease_in_out(progress_between(start, start + held / 2, position));
    (GLOW * weight + (GLOW_MOST - GLOW) * longer * swell) * (1. - gone)
}

/// How much larger the `letter`th of the `letters` of a syllable sung from `start` to `end` is
/// drawn at `position`, 0 at its own size. Only a syllable held past `SWELL_SHORT` swells. The
/// letters start to grow one after another over the first part of the syllable and are full
/// grown well before it ends, then settle back one after another once it has.
fn swelling(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
    letter: usize,
    letters: usize,
) -> f32 {
    let held = end.saturating_sub(start);
    let secs = held.as_secs_f32();
    let weight = ease_in_out(((secs - SWELL_SHORT) / (SWELL_LONG - SWELL_SHORT)).clamp(0., 1.));
    if weight <= 0. {
        return 0.;
    }
    let along = letter as f32 / letters.max(1) as f32;
    let from = start + held.mul_f32(SWELL_SPREAD * along);
    let grow = ease_in_out(progress_between(
        from,
        from + held.mul_f32(SWELL_GROW),
        position,
    ));
    let settle_from = end + std::time::Duration::from_secs_f32(SWELL_WAVE * along);
    let settle = ease_in_out(progress_between(
        settle_from,
        settle_from + std::time::Duration::from_secs_f32(SWELL_SETTLE),
        position,
    ));
    SWELL * weight * grow * (1. - settle)
}

#[derive(Clone, Copy)]
struct Reveal {
    shown: bool,
    width: Option<Pixels>,
    share: f32,
    /// How wide the soft edge at the far end of the fill is.
    soft: Pixels,
}

/// How far the karaoke fill has reached across one row at `position`. The fill follows one
/// smooth curve through the start and end of every word in the row, so its speed changes
/// gradually from word to word and eases in and out around rests rather than surging at the
/// start of each word. `fit` scales the measured row to the size the verse is drawn at.
fn revealed(
    plan: &Wrapped,
    row: usize,
    windows: &[(std::time::Duration, std::time::Duration)],
    position: std::time::Duration,
    fade: Pixels,
    fit: f32,
) -> Reveal {
    // the time and place every word of the row starts and ends at
    let mut keys: Vec<(f32, f32)> = Vec::new();
    let mut key = |at: f32, reach: Pixels| match keys.last_mut() {
        Some(last) if at <= last.0 => last.1 = last.1.max(reach.as_f32()),
        _ => keys.push((
            at,
            keys.last().map_or(0., |last| last.1).max(reach.as_f32()),
        )),
    };
    let mut offset = px(0.);
    let mut fragments = plan.rows[row].clone().peekable();
    while let Some(first) = fragments.next() {
        let word = plan.spoken.get(first).copied().unwrap_or(first);
        let from = offset;
        let mut last = first;
        offset += plan.widths.get(first).copied().unwrap_or(px(0.));
        while let Some(next) = fragments.next_if(|&next| plan.spoken.get(next) == Some(&word)) {
            offset += plan.widths.get(next).copied().unwrap_or(px(0.));
            last = next;
        }
        let Some(&(start, end)) = windows.get(word) else {
            continue;
        };
        // a word that wraps onto the next row spends only its share of its time on this one
        let (before, whole) = plan.spans.get(first).copied().unwrap_or((px(0.), px(0.)));
        let after = plan
            .spans
            .get(last)
            .map_or(whole, |&(before, _)| before + plan.widths[last]);
        let (enter, leave) = match whole > px(0.) {
            true => (before / whole, after / whole),
            false => (0., 1.),
        };
        let span = (end - start.min(end)).as_secs_f32();
        key(start.as_secs_f32() + span * enter, from);
        key(start.as_secs_f32() + span * leave, offset);
    }
    // the rows were measured at the active size, and a verse drawn smaller scales them down
    let front = px(monotone(&keys, position.as_secs_f32())) * fit;
    let offset = offset * fit;

    // The soft edge keeps one width the whole way across the row, centred on the front. The
    // front is stretched so the edge starts wholly before the first letter and ends wholly
    // past the last, which leaves an untouched row dark and a finished one fully lit.
    let reach = match offset > px(0.) {
        true => front * ((offset + fade) / offset),
        false => px(0.),
    };

    Reveal {
        shown: reach > px(0.),
        width: Some(reach),
        share: 1.,
        soft: fade,
    }
}

/// The value at `at` of a monotone cubic through `keys`, which are (time, value) pairs with both
/// rising. It never overshoots a key, eases in from the first and out to the last, and holds
/// still along a stretch where the value does not change. Before the first key it is 0 and after
/// the last it is the last value.
fn monotone(keys: &[(f32, f32)], at: f32) -> f32 {
    let (Some(&(first, _)), Some(&(end, last))) = (keys.first(), keys.last()) else {
        return 0.;
    };
    if at <= first {
        return 0.;
    }
    if at >= end {
        return last;
    }
    let segment = keys.windows(2).position(|pair| at < pair[1].0).unwrap_or(0);
    let slope = |index: usize| {
        let (t0, x0) = keys[index];
        let (t1, x1) = keys[index + 1];
        (x1 - x0) / (t1 - t0).max(f32::EPSILON)
    };
    let span = |index: usize| keys[index + 1].0 - keys[index].0;
    // the tangent at a key, the weighted harmonic mean of the slopes on either side, as PCHIP
    // takes it, and flat at both ends and wherever the value stops changing
    let tangent = |index: usize| {
        if index == 0 || index + 1 >= keys.len() {
            return 0.;
        }
        let (before, after) = (slope(index - 1), slope(index));
        if before <= 0. || after <= 0. {
            return 0.;
        }
        let (left, right) = (span(index - 1), span(index));
        let (w1, w2) = (2. * right + left, right + 2. * left);
        (w1 + w2) / (w1 / before + w2 / after)
    };
    let (t0, x0) = keys[segment];
    let (_, x1) = keys[segment + 1];
    let h = span(segment).max(f32::EPSILON);
    let s = ((at - t0) / h).clamp(0., 1.);
    let (s2, s3) = (s * s, s * s * s);
    (2. * s3 - 3. * s2 + 1.) * x0
        + (s3 - 2. * s2 + s) * h * tangent(segment)
        + (-2. * s3 + 3. * s2) * x1
        + (s3 - s2) * h * tangent(segment + 1)
}

fn secondary_lyrics_lane(
    lane: &music::LyricsLane,
    plan: Option<&Wrapped>,
    line_passed: bool,
    position: std::time::Duration,
    dimming: Option<u64>,
    voice: Voice,
    sung: &Sung,
) -> gpui::AnyElement {
    let theme = &sung.theme;
    let passed = line_passed || lane.sung_end().is_some_and(|end| position >= end);
    let shade = |singing: bool| {
        let active =
            singing && position >= lane.start && lane.sung_end().is_none_or(|end| position < end);
        // a sung lane keeps the colour its fill runs over from the moment its line is sung, so
        // it does not jump when its own singing starts
        let karaoke = singing && sung.karaoke && lane.worded();

        match (active, passed, karaoke) {
            (_, _, true) => quiet(theme),
            (true, _, false) => theme.foreground,
            (false, true, false) => quiet(theme).opacity(PAST),
            (false, false, false) => quiet(theme).opacity(AHEAD),
        }
    };
    // a lane only shows under the line being sung
    let tint = shade(true);
    let size = sung.lane;
    let karaoke_capable = sung.karaoke && lane.worded();
    // a lane holds still while the line above it grows and rises
    let still = Sung {
        glow: false,
        fit: 1.,
        size,
        rise: px(0.),
        swell: false,
        off_grid: false,
        ..*sung
    };
    let lyrics =
        div()
            .text_size(size)
            .map(|this| match (karaoke_capable, lane.words.as_ref(), plan) {
                (true, Some(words), Some(plan)) => this.child(karaoke_lane(
                    plan, lane.start, words, position, size, voice, &still,
                )),
                (true, Some(words), None) => this.child(karaoke_lane(
                    &loose_plan(&lane.text, words),
                    lane.start,
                    words,
                    position,
                    size,
                    voice,
                    &still,
                )),
                (_, _, Some(plan)) => this.child(fixed_lyrics_lane(&plan.text, voice, &still)),
                _ => this.child(SharedString::from(lane.text.clone())),
            });
    let held = shade(true);
    let lyrics = match dimming {
        Some(departure) => lyrics
            .motion(("lane-dim", departure as usize), Motion::Quick, {
                move |this, t| this.text_color(mix(held, tint, t))
            })
            .into_any_element(),
        None => lyrics.text_color(tint).into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .when(hugs_end(voice, sung.mirrored), |this| {
            this.items_end().text_right()
        })
        .child(lyrics)
        .when_some(
            selected_romanization(&lane.romanized, sung.scripts),
            |this, text| this.child(romanized_lyrics_lane(text, size, theme)),
        )
        .into_any_element()
}

fn secondary_lane_started(lane: &music::LyricsLane, position: std::time::Duration) -> bool {
    position >= lane.start
}

fn selected_romanization(
    romanized: &Option<music::RomanizedText>,
    scripts: Option<RomanizationScripts>,
) -> Option<String> {
    let romanized = romanized.as_ref()?;
    scripts?
        .contains(romanized.writing_system)
        .then(|| romanized.text.clone())
}

/// Which source a sheet came from and who wrote the song when it names them. A source that asks to
/// be credited is named as that service, with its link.
fn credit_lines(source: &str, writers: &[String]) -> CreditLines {
    let credit = lyrics::credit(source);
    let from = match (source == lyrics::LOCAL, credit) {
        (true, _) => t!("lyrics-source-local"),
        (false, Some(credit)) => t!("lyrics-source", source = credit.name),
        (false, None) => t!("lyrics-source", source = source),
    };
    let by = (!writers.is_empty()).then(|| {
        let writers = writers.join(", ");
        t!("lyrics-writers", writers = writers.as_str())
    });
    let link = credit.map(|credit| credit.url);
    CreditLines { from, link, by }
}

/// A fingerprint of a font name, so the sheet notices a change of font without keeping a copy.
fn font_key(font: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    font.hash(&mut hasher);
    hasher.finish()
}

fn romanized_lyrics_lane(text: String, size: Pixels, theme: &ui::Theme) -> Div {
    div()
        .text_size(size)
        .text_color(quiet(theme))
        .child(SharedString::from(text))
}

fn karaoke_window(
    line_start: std::time::Duration,
    words: &[music::LyricsWord],
    index: usize,
) -> (std::time::Duration, std::time::Duration) {
    let word = &words[index];
    let start = match index {
        0 => line_start.min(word.start),
        _ => word.start,
    };
    let sung = word.end.max(start);
    let end = match words.get(index + 1) {
        // a rest after a word ends its sweep there rather than dragging it along
        Some(next) => match sung > start {
            true => next.start.max(start).min(sung),
            false => next.start.max(start),
        },
        None => sung,
    };
    (start, end)
}

/// How many letters of a word the fill runs through, leaving out the spaces around it.
fn letters_in(word: &music::LyricsWord) -> usize {
    word.text.trim().chars().count().max(1)
}

/// The fastest the karaoke fill may run through `lines`, in letters a second: `PACE_HEADROOM`
/// times the pace of the song's median word, and never below `PACE_LEAST`. Lyrics without word
/// timings set no limit.
fn pace_limit(lines: &[music::LyricsLine]) -> f32 {
    let mut paces = lines
        .iter()
        .filter_map(|line| Some((line.start, line.words.as_deref()?)))
        .flat_map(|(start, words)| {
            (0..words.len()).map(move |index| {
                let (from, to) = karaoke_window(start, words, index);
                letters_in(&words[index]) as f32 / (to - from).as_secs_f32().max(0.01)
            })
        })
        .collect::<Vec<_>>();
    if paces.is_empty() {
        return f32::INFINITY;
    }
    let middle = paces.len() / 2;
    let (_, median, _) = paces.select_nth_unstable_by(middle, f32::total_cmp);
    (*median * PACE_HEADROOM).max(PACE_LEAST)
}

/// The fill windows of a line's words, retimed so the fill never runs faster than `pace` letters
/// a second. A word too quick for it ends later, pushing the words after it along until a rest
/// lets the fill catch up, and the fill never falls more than `PACE_LAG` behind the singing.
fn paced(
    windows: Vec<(std::time::Duration, std::time::Duration)>,
    words: &[music::LyricsWord],
    pace: f32,
) -> Vec<(std::time::Duration, std::time::Duration)> {
    if !pace.is_finite() {
        return windows;
    }
    let mut free = std::time::Duration::ZERO;
    windows
        .into_iter()
        .zip(words)
        .map(|((start, end), word)| {
            let begin = start.max(free).min(start + PACE_LAG);
            let least = std::time::Duration::from_secs_f32(letters_in(word) as f32 / pace);
            let finish = (begin + least).min(end + PACE_LAG).max(end).max(begin);
            free = finish;
            (begin, finish)
        })
        .collect()
}

#[cfg(test)]
fn karaoke_fragments(line: &str, words: &[music::LyricsWord]) -> Vec<String> {
    karaoke_parts(line, words)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}

fn karaoke_parts(line: &str, words: &[music::LyricsWord]) -> Vec<(String, usize)> {
    let mut starts = Vec::with_capacity(words.len());
    let mut cursor = 0;
    for word in words {
        if word.text.is_empty() {
            return spaced_words(words);
        }
        let Some(remainder) = line.get(cursor..) else {
            return spaced_words(words);
        };
        let Some(relative) = remainder.find(&word.text) else {
            return spaced_words(words);
        };
        let start = cursor + relative;
        starts.push(start);
        cursor = start + word.text.len();
    }

    starts
        .iter()
        .enumerate()
        .flat_map(|(index, start)| {
            let start = match index {
                0 => 0,
                _ => *start,
            };
            let end = starts.get(index + 1).copied().unwrap_or(line.len());
            plain_lyrics_fragments(&line[start..end])
                .into_iter()
                .map(move |piece| (piece, index))
        })
        .collect()
}

fn spaced_words(words: &[music::LyricsWord]) -> Vec<(String, usize)> {
    words
        .iter()
        .enumerate()
        .flat_map(|(index, word)| {
            let mut text = word.text.clone();
            if words
                .get(index + 1)
                .is_some_and(|next| needs_space(&word.text, &next.text))
            {
                text.push(' ');
            }
            plain_lyrics_fragments(&text)
                .into_iter()
                .map(move |piece| (piece, index))
        })
        .collect()
}

fn needs_space(left: &str, right: &str) -> bool {
    let Some(last) = left.chars().next_back() else {
        return false;
    };
    let Some(first) = right.chars().next() else {
        return false;
    };
    if last.is_whitespace() || first.is_whitespace() {
        return false;
    }
    if wide(last) || wide(first) {
        return false;
    }
    !matches!(last, '(' | '[' | '{' | '\'' | '’' | '-' | '—')
        && !matches!(
            first,
            ')' | ']' | '}' | ',' | '.' | '!' | '?' | ';' | ':' | '%' | '\'' | '’' | '-' | '—'
        )
}

/// How far along a transition started at this moment is, asking for frames while
/// it runs.
fn ramp(at: std::time::Instant, window: &mut Window) -> f32 {
    let span = Motion::Base.span().as_secs_f32().max(f32::EPSILON);
    let progress = (at.elapsed().as_secs_f32() / span).clamp(0., 1.);
    if progress < 1. {
        window.request_animation_frame();
    }
    ease_out_expo(progress)
}

/// Rounds a font size, or the part of one a verse has grown by, to the nearest `SIZE_STEP`, so
/// text that grows or shrinks through many sizes keeps few of them in the glyph atlas.
fn stepped_size(size: Pixels) -> Pixels {
    px((size.as_f32() / SIZE_STEP).round() * SIZE_STEP)
}

/// How much a window grows fullscreen lyrics past `LYRICS_FRAME`. The tighter of its width and
/// height decides, and a window no larger than the frame, stacked layouts included, keeps 1.
fn lyrics_frame_scale(viewport: Size<Pixels>) -> f32 {
    (viewport.width / LYRICS_FRAME.width)
        .min(viewport.height / LYRICS_FRAME.height)
        .clamp(1., LYRICS_FRAME_MOST)
}

fn active_verse_size(verse: Pixels) -> Pixels {
    verse + ACTIVE_VERSE_GROWTH
}

fn lyrics_parts(line: &str, words: Option<&[music::LyricsWord]>) -> Vec<(String, usize)> {
    match words {
        Some(words) if !words.is_empty() => karaoke_parts(line, words),
        _ => plain_lyrics_fragments(line)
            .into_iter()
            .enumerate()
            .map(|(index, piece)| (piece, index))
            .collect(),
    }
}

fn plain_lyrics_fragments(line: &str) -> Vec<String> {
    let mut fragments = Vec::new();
    let mut start = 0;
    let mut spacing = false;
    let mut before = None;
    let mut previous = None;
    for (index, letter) in line.char_indices() {
        if letter.is_whitespace() {
            spacing = true;
        } else if spacing
            || previous.is_some_and(|previous| {
                parts(previous, letter) || hyphen_break(before, previous, letter)
            })
        {
            fragments.push(line[start..index].to_owned());
            start = index;
            spacing = false;
        }
        before = previous;
        previous = Some(letter);
    }
    if start < line.len() {
        fragments.push(line[start..].to_owned());
    }
    fragments
}

// everything a line needs to lay out and light up, measured once per width
#[derive(Clone)]
struct Wrapped {
    fragments: Vec<SharedString>,
    spoken: Vec<usize>,
    rows: Vec<Range<usize>>,
    widths: Vec<Pixels>,
    spans: Vec<(Pixels, Pixels)>,
    text: Vec<SharedString>,
    /// Whether the line reads right to left, which sets the side its karaoke fill starts from.
    rtl: bool,
    /// Where each row may be cut for its letters to rise on their own, as the offset of every
    /// letter from the row's reading start and the fragment it belongs to. A right-to-left row
    /// is cut only between fragments, since its letters are not measured one by one.
    cells: Vec<Vec<(Pixels, usize)>>,
    /// The text of every cell in `cells`, a letter with its combining marks or, in a
    /// right-to-left row, a whole fragment.
    letters: Vec<Vec<SharedString>>,
}

fn lyrics_wrap_rows(
    parts: &[(String, usize)],
    font_size: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Option<Wrapped> {
    if width <= px(0.) {
        return None;
    }

    let mut style = window.text_style();
    style.font_weight = FontWeight::SEMIBOLD;
    let fragments = parts
        .iter()
        .map(|(text, _)| SharedString::from(text.clone()))
        .collect::<Vec<_>>();
    let spoken = parts.iter().map(|(_, word)| *word).collect::<Vec<_>>();
    // one shaped line per verse rather than one per fragment: a line of wide
    // characters is a shaping call each otherwise, and the widths that come back
    // this way also carry the kerning across a boundary
    let whole = SharedString::from(
        parts
            .iter()
            .map(|(text, _)| text.as_str())
            .collect::<String>(),
    );
    let rtl = right_to_left(&whole);
    let (widths, marks) = match has_right_to_left(&whole) {
        // right-to-left text sits left of what follows it, so positions along the shaped line no
        // longer measure a fragment: each is shaped on its own instead, and cut only at its ends
        true => parts
            .iter()
            .map(|(text, _)| {
                let run = style.to_run(text.len());
                let width = window
                    .text_system()
                    .shape_line(SharedString::from(text.clone()), font_size, &[run], None)
                    .width;
                (width, vec![px(0.)])
            })
            .unzip::<_, _, Vec<_>, Vec<_>>(),
        false => {
            let run = style.to_run(whole.len());
            let shaped = window
                .text_system()
                .shape_line(whole, font_size, &[run], None);
            let mut widths = Vec::with_capacity(parts.len());
            let mut marks = Vec::with_capacity(parts.len());
            let mut at = 0;
            let mut left = shaped.x_for_index(0);
            for (text, _) in parts {
                marks.push(
                    text.char_indices()
                        .map(|(char_at, _)| shaped.x_for_index(at + char_at) - left)
                        .collect::<Vec<_>>(),
                );
                at += text.len();
                let right = shaped.x_for_index(at);
                widths.push(right - left);
                left = right;
            }
            (widths, marks)
        }
    };
    let breaks = fragments
        .iter()
        .enumerate()
        .map(|(index, fragment)| match index.checked_sub(1) {
            Some(previous) => {
                separable(&fragments[previous], fragment)
                    || hyphen_joins(&fragments[previous], fragment)
            }
            None => true,
        })
        .collect::<Vec<_>>();
    let rows = wrap_fragment_widths(&widths, &breaks, width);
    let text = rows
        .iter()
        .map(|row| {
            SharedString::from(parts[row.clone()].iter().fold(
                String::new(),
                |mut whole, (piece, _)| {
                    whole.push_str(piece);
                    whole
                },
            ))
        })
        .collect::<Vec<_>>();
    let (cells, letters) = rows
        .iter()
        .map(|row| {
            let mut cells: Vec<(Pixels, usize)> = Vec::new();
            let mut letters: Vec<String> = Vec::new();
            let mut offset = px(0.);
            for index in row.clone() {
                let text = parts[index].0.as_str();
                // a fragment measured one letter at a time is cut at every letter, and one
                // measured whole stays one piece
                let starts = match marks[index].len() == text.chars().count() {
                    true => text.char_indices().map(|(at, _)| at).collect::<Vec<_>>(),
                    false => vec![0],
                };
                for (piece, mark) in marks[index].iter().enumerate() {
                    let at = offset + *mark;
                    let bytes = starts.get(piece).copied().unwrap_or(text.len())
                        ..starts.get(piece + 1).copied().unwrap_or(text.len());
                    let letter = text.get(bytes).unwrap_or_default();
                    // a combining mark has no width of its own and stays with its letter
                    match (cells.last(), letters.last_mut()) {
                        (Some(&(last, _)), Some(previous)) if at <= last => {
                            previous.push_str(letter)
                        }
                        _ => {
                            cells.push((at, index));
                            letters.push(letter.to_owned());
                        }
                    }
                }
                offset += widths[index];
            }
            let letters = letters
                .into_iter()
                .map(SharedString::from)
                .collect::<Vec<_>>();
            (cells, letters)
        })
        .unzip::<_, _, Vec<_>, Vec<_>>();

    Some(Wrapped {
        rtl,
        cells,
        letters,
        spans: word_spans(&spoken, &widths),
        fragments,
        spoken,
        rows,
        widths,
        text,
    })
}

// a fragment's own slice of the word it belongs to
fn word_spans(spoken: &[usize], widths: &[Pixels]) -> Vec<(Pixels, Pixels)> {
    let words = spoken.iter().copied().max().map_or(0, |last| last + 1);
    let mut wholes = vec![px(0.); words];
    for (index, word) in spoken.iter().enumerate() {
        wholes[*word] += widths.get(index).copied().unwrap_or(px(0.));
    }
    let mut befores = vec![px(0.); words];
    spoken
        .iter()
        .enumerate()
        .map(|(index, word)| {
            let before = befores[*word];
            befores[*word] += widths.get(index).copied().unwrap_or(px(0.));
            (before, wholes[*word])
        })
        .collect()
}

fn separable(left: &str, right: &str) -> bool {
    // spacing ends a row
    if right.starts_with(char::is_whitespace) {
        return false;
    }
    if left.ends_with(char::is_whitespace) {
        return true;
    }

    match (left.chars().next_back(), right.chars().next()) {
        (Some(left), Some(right)) => parts(left, right),
        _ => false,
    }
}

/// Whether a row may end between two fragments because `left` ends in a hyphen joining it to
/// `right`. Letter rise keeps such syllables together, so only wrapping asks this.
fn hyphen_joins(left: &str, right: &str) -> bool {
    let mut ending = left.chars().rev();
    match (ending.next(), right.chars().next()) {
        (Some(hyphen), Some(after)) => hyphen_break(ending.next(), hyphen, after),
        _ => false,
    }
}

/// Whether a row may end after `hyphen` when it joins two words, as in `La-la-la` or
/// `twenty-one`. A leading dash or one before a digit stays with what follows.
fn hyphen_break(before: Option<char>, hyphen: char, after: char) -> bool {
    matches!(hyphen, '-' | '\u{2010}')
        && before.is_some_and(char::is_alphanumeric)
        && after.is_alphabetic()
}

fn wide(letter: char) -> bool {
    matches!(letter,
        '\u{2E80}'..='\u{303E}'
        | '\u{3041}'..='\u{33FF}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{A000}'..='\u{A4CF}'
        | '\u{AC00}'..='\u{D7AF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{FF00}'..='\u{FF60}'
    )
}

fn parts(left: char, right: char) -> bool {
    if !wide(left) || !wide(right) {
        return false;
    }

    !matches!(
        right,
        '、' | '。'
            | '，'
            | '．'
            | '！'
            | '？'
            | '：'
            | '；'
            | '」'
            | '』'
            | '）'
            | '】'
            | '〉'
            | '》'
            | '〕'
            | '・'
            | 'ー'
            | '…'
            | '々'
            | 'ゝ'
            | 'ゞ'
            | 'っ'
            | 'ッ'
    ) && !matches!(left, '「' | '『' | '（' | '【' | '〈' | '《' | '〔')
}

fn wrap_fragment_widths(widths: &[Pixels], breaks: &[bool], width: Pixels) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = px(0.);

    for (index, fragment) in widths.iter().copied().enumerate() {
        if index > start
            && used + fragment > width
            && let Some(split) = (start + 1..=index)
                .rev()
                .find(|at| breaks.get(*at).copied().unwrap_or(true))
        {
            rows.push(start..split);
            used = widths[split..index].iter().copied().sum();
            start = split;
        }
        used += fragment;
    }
    if start < widths.len() {
        rows.push(start..widths.len());
    }
    rows
}

fn anchored_lyrics_offset(view: Pixels, item: Pixels, height: Pixels, reach: Pixels) -> Pixels {
    let delta = view - item + height * PIN;
    delta.clamp(-reach, px(0.))
}

/// Each line of a sheet as it reads, lowercased and with only its letters and digits, so two
/// sources that write a line with other capitals or punctuation count as reading it the same.
fn readings(lines: Option<&[music::LyricsLine]>) -> Vec<String> {
    lines
        .unwrap_or_default()
        .iter()
        .map(|line| {
            line.text
                .chars()
                .filter(|letter| letter.is_alphanumeric())
                .flat_map(char::to_lowercase)
                .collect()
        })
        .collect()
}

/// Where a spring that set out from 0 toward 1 at `velocity` a second stands `elapsed` seconds
/// later. It can overshoot 1 on its way to settling there.
fn sprung(spring: SpringConfig, velocity: f32, elapsed: f32) -> f32 {
    let rest = SpringState {
        position: 0.,
        velocity,
    };
    spring.step(rest, 1., elapsed.max(0.)).position
}

/// gpui's quintic ease-out, held to its range: off fast, then gliding to a stop.
fn quint(progress: f32) -> f32 {
    gpui::ease_out_quint()(progress.clamp(0., 1.))
}

/// How much of a spat dot shows, `apart` dot widths from the dot it comes out of, `size` and `other`
/// being how large each is against a dot: none while it lies wholly inside that dot and all once
/// the two only touch. The dots are translucent, so two drawn over each other would show brighter
/// where they overlap, and the one coming out stays all but hidden until it is nearly out.
fn emerged(apart: f32, size: f32, other: f32) -> f32 {
    let inside = (size - other).abs() / 2.;
    let touching = (size + other) / 2.;
    ((apart - inside) / (touching - inside).max(f32::EPSILON))
        .clamp(0., 1.)
        .powi(3)
}

/// Where the dots of a break stand `spat` seconds after the first spat the other two out. Each
/// hangs on a spring: the first is held at the text's edge and each of the others is pulled toward
/// a step past the one before, wherever that one is, so whatever one does the next follows a moment
/// later. Springs that pull on each other have no closed form, so the chain is worked out a small
/// step at a time from the spit.
fn chained(spat: f32) -> [Link; 3] {
    let mut links = [Link::default(); 3];
    if spat <= 0. {
        return links;
    }
    let springs: [f32; 3] = std::array::from_fn(|index| {
        let span = CHAIN_SPAN
            * match index {
                0 => CHAIN_FIRST,
                _ => 1. + CHAIN_SLOWER * index as f32,
            };
        std::f32::consts::TAU / span
    });
    let damping = 1. - CHAIN_BOUNCE;
    // the first is pushed down as it spits the others up out of its underside
    links[0].rising = -SPIT_KICK;
    for link in links.iter_mut().skip(1) {
        *link = Link {
            along: 0.,
            up: SPAT_FROM,
            speed: SPAT_SPEED,
            rising: SPAT_TOSS,
        };
    }
    for _ in 0..(spat / CHAIN_STEP).round() as usize {
        for index in 0..links.len() {
            let natural = springs[index];
            let (along, up) = match index.checked_sub(1) {
                Some(before) => (links[before].along + 1., links[before].up),
                None => (0., 0.),
            };
            let pull = |off: f32, speed: f32| {
                (-natural * natural * off - 2. * damping * natural * speed) * CHAIN_STEP
            };
            let link = &mut links[index];
            if index > 0 {
                link.speed += pull(link.along - along, link.speed);
            }
            link.rising += pull(link.up - up, link.rising);
            link.along += link.speed * CHAIN_STEP;
            link.up += link.rising * CHAIN_STEP;
        }
    }
    links
}

/// Where the dots of a break stand `gone` seconds after they start to leave from `raised` verse
/// sizes above their row, worked out `CHAIN_STEP` at a time, with whether they have hopped yet and
/// whether the first is bursting.
fn left(gone: f32, raised: [f32; 3]) -> ([Leaver; 3], bool, bool) {
    let mut dots: [Leaver; 3] = std::array::from_fn(|index| Leaver {
        along: SpringState {
            position: index as f32,
            velocity: match index {
                0 => 0.,
                _ => LEAVE_LEAN * (1. + LEAVE_LEAN_FAR * (index - 1) as f32),
            },
        },
        up: SpringState {
            position: raised[index],
            velocity: -LEAVE_CROUCH,
        },
        size: SpringState {
            position: 1.,
            velocity: -LEAVE_INHALE,
        },
        here: true,
    });
    let bursts = DOTS_LEAVE.as_secs_f32() - LEAVE_BURST;
    let (mut hopped, mut bursting, mut swallowed) = (false, false, 0.);
    for step in 0..(gone / CHAIN_STEP).round() as usize {
        let at = step as f32 * CHAIN_STEP;
        if !hopped && at >= LEAVE_HOP {
            hopped = true;
            for (index, dot) in dots.iter_mut().enumerate() {
                dot.up.velocity += LEAVE_HOP_SPEED * (1. + LEAVE_HOP_GROWTH * index as f32);
            }
        }
        if !bursting && at >= bursts {
            bursting = true;
            dots[0].size.velocity += LEAVE_BURST_KICK;
        }
        let first = &mut dots[0];
        match bursting {
            true => {
                pulled(&mut first.size, 0., LEAVE_BURSTING, 0.);
                if first.size.position <= LEAVE_LAST {
                    first.here = false;
                }
            }
            false => pulled(
                &mut first.size,
                LEAVE_SWELL + LEAVE_FULLER * swallowed,
                LEAVE_SIZE,
                LEAVE_SIZE_BOUNCE,
            ),
        }
        pulled(&mut first.up, 0., LEAVE_HANG, LEAVE_HANG_BOUNCE);
        for index in 1..dots.len() {
            if !dots[index].here {
                continue;
            }
            let before = (0..index)
                .rev()
                .find(|&before| dots[before].here)
                .unwrap_or(0);
            let (along, up) = (dots[before].along.position, dots[before].up.position);
            let link = index as f32;
            let pull = LEAVE_PULL * (1. + LEAVE_PULL_SLOWER * link);
            let pull_bounce = LEAVE_PULL_BOUNCE + LEAVE_LOOSER * link;
            let dot = &mut dots[index];
            match hopped {
                true => {
                    pulled(&mut dot.along, along, pull, pull_bounce);
                    pulled(&mut dot.up, up - LEAVE_SINK, pull, pull_bounce);
                }
                false => {
                    pulled(&mut dot.along, link, pull, pull_bounce);
                    pulled(
                        &mut dot.up,
                        0.,
                        LEAVE_HANG * (1. + LEAVE_HANG_SLOWER * link),
                        LEAVE_HANG_BOUNCE + LEAVE_LOOSER * link,
                    );
                }
            }
            dot.along.position = dot.along.position.max(along - LEAVE_PAST);
            pulled(
                &mut dot.size,
                LEAVE_SWELL + LEAVE_SWELL_STEP * link,
                LEAVE_SIZE,
                LEAVE_SIZE_BOUNCE,
            );
            let apart = ((dot.along.position - along) * (DOT + DOT_GAP) / DOT)
                .hypot((dot.up.position - up) / DOT);
            if hopped && dot.along.position - along < LEAVE_SWALLOW_ALONG && apart < LEAVE_SWALLOW {
                dot.here = false;
                swallowed += 1.;
                dots[0].size.velocity += LEAVE_GULP;
            }
        }
    }
    (dots, hopped, bursting)
}

/// How much of a dot the sung colour covers, averaged across it, when the sweep's front stands
/// `reach` dot widths past the dot's near side. The front fades out over a dot's width.
fn covered(reach: f32) -> f32 {
    let reach = reach.clamp(0., 2.);
    match reach <= 1. {
        true => reach * reach / 2.,
        false => 1. - (2. - reach).powi(2) / 2.,
    }
}

/// Steps `state` one `CHAIN_STEP` toward `target` on a spring settling over `span` seconds with
/// `bounce`, as `ui::spring` sets one up.
fn pulled(state: &mut SpringState, target: f32, span: f32, bounce: f32) {
    let natural = std::f32::consts::TAU / span;
    state.velocity += (-natural * natural * (state.position - target)
        - 2. * (1. - bounce) * natural * state.velocity)
        * CHAIN_STEP;
    state.position += state.velocity * CHAIN_STEP;
}

/// Hides each dot of a break by how far it still lies inside the dot `into` names for it, since
/// the dots are translucent and two drawn over each other would show brighter where they
/// overlap. Where each stands is counted in dot widths from where the first rests, and the first
/// grows from the edge the text starts at, so its middle moves as it grows.
fn hide_inside(poses: &mut [Pose; 3], into: [usize; 3]) {
    let middle = |index: usize, pose: &Pose| {
        let grown = match index {
            0 => (pose.scale - 1.) / 2.,
            _ => 0.,
        };
        gpui::point(
            (index as f32 - pose.back) * (DOT + DOT_GAP) / DOT + grown,
            pose.up / DOT,
        )
    };
    for index in 1..poses.len() {
        let other = into[index];
        let (from, here) = (middle(other, &poses[other]), middle(index, &poses[index]));
        let apart = (from.x - here.x).hypot(from.y - here.y);
        poses[index].opacity *= emerged(apart, poses[index].scale, poses[other].scale);
    }
}

fn progress_between(
    start: std::time::Duration,
    end: std::time::Duration,
    position: std::time::Duration,
) -> f32 {
    if position < start {
        return 0.;
    }
    if position >= end {
        return 1.;
    }
    let span = (end - start).as_secs_f32();
    ((position - start).as_secs_f32() / span).clamp(0., 1.)
}

fn instrumental_gap_before(lines: &[music::LyricsLine], index: usize) -> std::time::Duration {
    let start = lines[index].start;
    match index {
        0 => start,
        _ => {
            let previous = &lines[index - 1];
            start.saturating_sub(previous.sung_end().unwrap_or(previous.start))
        }
    }
}

fn active_instrumental(
    lines: &[music::LyricsLine],
    position: std::time::Duration,
) -> Option<usize> {
    let next_line = lines.iter().position(|line| line.start > position)?;
    let gap = instrumental_gap_before(lines, next_line);
    let start = lines[next_line].start.saturating_sub(gap);
    (gap >= INSTRUMENTAL_BREAK && position >= start).then_some(next_line)
}

fn lyric_row_count(lines: &[music::LyricsLine]) -> usize {
    lines.len()
        + (0..lines.len())
            .filter(|index| instrumental_gap_before(lines, *index) >= INSTRUMENTAL_BREAK)
            .count()
}

fn line_row(lines: &[music::LyricsLine], index: usize) -> usize {
    index
        + (0..=index)
            .filter(|line| instrumental_gap_before(lines, *line) >= INSTRUMENTAL_BREAK)
            .count()
}

fn active_lyrics_row(lines: &[music::LyricsLine], position: std::time::Duration) -> Option<usize> {
    if let Some(index) = sung_line(lines, position) {
        return Some(line_row(lines, index));
    }
    let index = active_instrumental(lines, position)?;
    line_row(lines, index).checked_sub(1)
}

fn sung_line(lines: &[music::LyricsLine], position: std::time::Duration) -> Option<usize> {
    match active_instrumental(lines, position) {
        Some(_) => None,
        None => lyrics::active(lines, position),
    }
}

fn lanes_room(
    lanes: &[music::LyricsLane],
    scripts: Option<RomanizationScripts>,
    size: Pixels,
    leading: Pixels,
    width: Pixels,
    window: &mut Window,
) -> Pixels {
    let rows = lanes
        .iter()
        .map(|lane| {
            let spoken = wrapped_rows(&lane.text, size, width, window);
            let romanized = selected_romanization(&lane.romanized, scripts)
                .map_or(0, |text| wrapped_rows(&text, size, width, window));
            spoken + romanized
        })
        .sum::<usize>();

    // a lane inherits the line height of the verse, not its own text size
    let gaps = window.rem_size() * LANE_GAP_REM * lanes.len().saturating_sub(1) as f32;

    leading * (rows as f32 + LANE_SLACK) + gaps
}

fn wrapped_rows(text: &str, size: Pixels, width: Pixels, window: &mut Window) -> usize {
    let parts = lyrics_parts(text, None);
    lyrics_wrap_rows(&parts, size, width, window).map_or(1, |wrapped| wrapped.rows.len().max(1))
}

/// Draws a sheet row `shift` away from where layout put it. A moved row goes in a wrapper, so the
/// sheet's scroll handle keeps measuring where the row rests, which the haze and the follow read.
/// A row at rest goes in bare, since it lays out the same, unless `margined` says it carries an
/// outer margin the wrapper's bounds have to keep.
fn adrift(
    row: impl Styled + IntoElement,
    shift: Pixels,
    margined: bool,
    window: &Window,
) -> gpui::AnyElement {
    if shift == px(0.) && !margined {
        return row.into_any_element();
    }
    let grid = snapped(shift, window);

    div()
        .w_full()
        .flex()
        .flex_col()
        .items_start()
        .child(
            row.top(grid)
                .layer_translate(gpui::point(px(0.), shift - grid)),
        )
        .into_any_element()
}

struct Place {
    top: Pixels,
    height: Pixels,
    travel: f32,
    along: f32,
}

// shift is drawn, not laid out
fn viewport_place(
    scroll: &ScrollHandle,
    row: usize,
    view: Bounds<Pixels>,
    shift: Pixels,
) -> Option<Place> {
    let height = view.size.height;
    let item = scroll.bounds_for_item(row)?;
    if height <= px(0.) {
        return None;
    }
    let top = item.origin.y - view.origin.y + scroll.offset().y + shift;
    let travel = top - height * PIN;
    let reach = height
        * match travel >= px(0.) {
            true => 1. - PIN,
            false => PIN,
        };
    Some(Place {
        top,
        height: item.size.height,
        travel: (travel / reach.max(px(1.))).clamp(-1., 1.),
        along: (top / height).clamp(0., 1.),
    })
}

fn viewport_haze(
    scroll: &ScrollHandle,
    row: usize,
    view: Bounds<Pixels>,
    margin: Pixels,
    drift: Pixels,
) -> f32 {
    let Some(place) = viewport_place(scroll, row, view, drift) else {
        return 0.;
    };
    if place.top + place.height + margin < px(0.) || place.top - margin > view.size.height {
        return 0.;
    }
    place.travel.abs().powf(HAZE)
}

#[derive(Clone, Copy, Default)]
struct Drag {
    step: Pixels,
    beat: f32,
    downward: bool,
    most: Pixels,
}

fn lag_spring(along: f32) -> SpringConfig {
    let frequency = 1. - LAG_STAGGER * along.clamp(0., 1.);
    let spring = Springs::LYRICS_ROW;
    SpringConfig::new(
        spring.stiffness * frequency * frequency,
        spring.damping * frequency,
        spring.mass,
    )
}

// incoming rows last
fn viewport_along(scroll: &ScrollHandle, row: usize, view: Bounds<Pixels>, downward: bool) -> f32 {
    let Some(place) = viewport_place(scroll, row, view, px(0.)) else {
        return 0.;
    };
    match downward {
        true => place.along,
        false => 1. - place.along,
    }
}

/// A row's blur rounded to the nearest `HAZE_STEP`.
fn stepped(blur: Pixels) -> Pixels {
    HAZE_STEP * (blur / HAZE_STEP).round()
}

fn line_has_passed(line: &music::LyricsLine, position: std::time::Duration) -> bool {
    line.sung_end().is_some_and(|end| position >= end)
}

/// When a line's own words end, leaving out the backing vocals under it. A line that is no
/// longer the one being sung shows none of its lanes, so only its own words keep it lit.
fn own_sung_end(line: &music::LyricsLine) -> Option<std::time::Duration> {
    line.words
        .as_ref()
        .and_then(|words| words.iter().rev().find(|word| !word.text.trim().is_empty()))
        .map(|word| word.end.max(word.start).max(line.start))
        .or(line.end)
}

/// How long a line keeps its karaoke after its own words end: a paced fill may finish up to
/// `PACE_LAG` late, and a swollen letter settles after that, before the line is drawn plain.
fn karaoke_tail() -> std::time::Duration {
    (PACE_LAG + std::time::Duration::from_secs_f32(SWELL_SETTLE + SWELL_WAVE))
        .max(Motion::Control.span())
}

fn primary_karaoke_visible(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> bool {
    line_active
        || (position >= line.start
            && own_sung_end(line).is_some_and(|end| position < end + karaoke_tail()))
}

fn primary_karaoke_fade(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> f32 {
    if line_active {
        return 0.;
    }
    own_sung_end(line).map_or(0., |end| {
        progress_between(end, end + Motion::Control.span(), position)
    })
}

/// The colour of a line's sung letters at `position`. They lie over the line's own letters, so
/// a lit layer in the line's translucent colour would double it, and it fades out instead.
fn karaoke_tint(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
    theme: &ui::Theme,
) -> gpui::Hsla {
    theme
        .foreground
        .opacity(1. - primary_karaoke_fade(line, line_active, position))
}

fn background_line_singing(
    line: &music::LyricsLine,
    line_active: bool,
    position: std::time::Duration,
) -> bool {
    !line_active && position >= line.start && own_sung_end(line).is_some_and(|end| position < end)
}

/// Where a dot of an instrumental break stands against where it rests, as it comes in or leaves.
#[derive(Clone, Copy)]
struct Pose {
    /// How far back toward the first dot it stands, in steps from one dot to the next.
    back: f32,
    /// How high above its row it stands, relative to the verse size.
    up: f32,
    scale: f32,
    /// How much wider and flatter than round it is: its width is `1 + squash` of a dot's and its
    /// height the inverse, so it keeps its size.
    squash: f32,
    /// How blurred it is, as a share of a dot's width.
    blur: f32,
    opacity: f32,
}

impl Pose {
    const REST: Self = Self {
        back: 0.,
        up: 0.,
        scale: 1.,
        squash: 0.,
        blur: 0.,
        opacity: 1.,
    };
    const HIDDEN: Self = Self {
        opacity: 0.,
        scale: 0.,
        ..Self::REST
    };

    /// This pose with `other` laid over it.
    fn then(self, other: Self) -> Self {
        Self {
            back: self.back + other.back,
            up: self.up + other.up,
            scale: self.scale * other.scale,
            squash: self.squash + other.squash,
            blur: self.blur + other.blur,
            opacity: self.opacity * other.opacity,
        }
    }
}

/// One dot of the chain the dots of a break hang on as they come in: how far along it stands, in
/// steps from the first dot, how high, relative to the verse size, and how fast each changes.
#[derive(Clone, Copy, Default)]
struct Link {
    along: f32,
    up: f32,
    speed: f32,
    rising: f32,
}

/// One dot as the dots of a break leave: where it stands along the row in steps from the first
/// dot and how high relative to the verse size, how large against its size, each with how fast it
/// changes, and whether it is still there, not yet swallowed or burst.
#[derive(Clone, Copy)]
struct Leaver {
    along: SpringState,
    up: SpringState,
    size: SpringState,
    here: bool,
}

/// An instrumental break while it plays, drawn as three dots in the room the sheet opens for it.
/// As the room opens the first dot springs up and spits the other two out, then the sung colour
/// sweeps across them as it does across a sung word, handing a small lift from dot to dot as it
/// goes, while the row breathes. Just before the next line they go back into the first the way
/// they came out of it, in one small hop, and it swallows them and bursts before the room closes.
/// A song that leaves the break early, as a seek away from it does, sees the dots out the same way
/// from wherever they stood.
struct Interlude {
    /// From the end of the line before to the start of the line after.
    span: Range<std::time::Duration>,
    /// Where the song is in the break, or where it last was in one it left early.
    position: std::time::Duration,
    /// How long the dots have been on screen, which is less than the break has played after a
    /// seek into it, so they come in from nothing either way.
    shown: std::time::Duration,
    /// Whether the dots move at all. With motion turned down they only light up.
    moving: bool,
    /// How long ago the song left the break before its end. The dots then stand lit as far as
    /// the sweep had come and leave at once, and the room closes after them.
    cut: Option<std::time::Duration>,
}

/// An instrumental break as the sheet drew it playing: the line it comes before, the break from
/// the end of the line before to that line's start, where the song was in it and how long its
/// dots had shown.
#[derive(Clone)]
struct Stand {
    line: usize,
    span: Range<std::time::Duration>,
    position: std::time::Duration,
    shown: std::time::Duration,
}

impl Stand {
    /// The break `since` after the song left it early, its dots on their way out.
    fn cut(&self, since: std::time::Duration) -> Interlude {
        Interlude {
            span: self.span.clone(),
            position: self.position,
            shown: self.shown + since,
            moving: true,
            cut: Some(since),
        }
    }
}

impl Interlude {
    /// How long the dots take to come in and settle, counted from when the sheet first draws the
    /// break. Past it they stand at rest.
    const ENTRANCE: std::time::Duration = std::time::Duration::from_millis(1200);

    /// How far the room for the dots is open, from 0 to 1. It opens as the dots come in and
    /// closes once they are gone, so the next line slides into place right as it starts.
    fn open(&self) -> f32 {
        if !self.moving {
            return 1.;
        }
        let opening = sprung(DOTS_OPENING, 0., self.shown.as_secs_f32()).min(1.);
        // it closes `DOTS_CLOSING` before the dots' time is up, the next line's start for a song
        // that plays on into it
        let closes = (DOTS_LEAVE + DOTS_GONE)
            .saturating_sub(DOTS_CLOSING)
            .as_secs_f32();
        let Some(closing) = self.gone().map(|gone| gone - closes).filter(|at| *at >= 0.) else {
            return opening;
        };
        // the spring would still be a little open as the line starts, so it is hurried to shut
        let left = |elapsed: f32| 1. - sprung(DOTS_OPENING, 0., elapsed);
        let tail = left(DOTS_CLOSING.as_secs_f32());
        let closing = (left(closing) - tail) / (1. - tail);
        opening.min(closing.clamp(0., 1.))
    }

    /// When the dots start to leave, for a song that plays on through the break.
    fn leaving(&self) -> std::time::Duration {
        self.span.end.saturating_sub(DOTS_GONE + DOTS_LEAVE)
    }

    /// How long, in seconds, the dots have been leaving, once they have started to.
    fn gone(&self) -> Option<f32> {
        let into = self.position.checked_sub(self.leaving());
        match self.cut {
            Some(cut) => Some((into.unwrap_or_default() + cut).as_secs_f32()),
            None => into.map(|into| into.as_secs_f32()),
        }
    }

    /// Whether the dots are gone and the room shut, so the break takes no room again.
    fn over(&self) -> bool {
        self.gone()
            .is_some_and(|gone| gone >= (DOTS_LEAVE + DOTS_GONE).as_secs_f32())
    }

    /// When the dots start to light up, once they have come in.
    fn lighting(&self) -> std::time::Duration {
        (self.span.start + DOTS_HOLD).min(self.leaving())
    }

    /// How far the sung colour has swept across the dots, from 0 to 1. It crosses them at an even
    /// pace and reaches the end of the last one as they start to leave, so they never stand all
    /// lit and waiting.
    fn swept(&self) -> f32 {
        progress_between(self.lighting(), self.leaving(), self.position)
    }

    /// Where each dot stands as it comes in: the first springs up from nothing at the text's edge
    /// and spits the other two up out of its underside, and all three hang on a chain of springs,
    /// so the push the first takes in spitting them out runs on down the chain.
    fn entering(&self) -> [Pose; 3] {
        if !self.moving || self.shown >= Self::ENTRANCE {
            return [Pose::REST; 3];
        }
        let shown = self.shown.as_secs_f32();
        let spat = shown - DOTS_SPIT.as_secs_f32();
        let links = chained(spat);
        let mut poses: [Pose; 3] = std::array::from_fn(|index| match index {
            0 => {
                let grown = shown - DOT_APPEAR.as_secs_f32();
                match grown > 0. {
                    true => Pose {
                        up: links[0].up,
                        scale: sprung(DOT_GROWTH, DOT_GROWTH_SPEED, grown),
                        blur: DOTS_BLURRED * (1. - quint(grown / DOT_CLEARING)),
                        opacity: (grown / DOT_SHOW).min(1.),
                        ..Pose::REST
                    },
                    false => Pose::HIDDEN,
                }
            }
            _ => match spat > 0. {
                true => Pose {
                    back: index as f32 - links[index].along,
                    up: links[index].up,
                    scale: SPAT_SMALL + (1. - SPAT_SMALL) * quint(spat / SPAT_GROWTH),
                    squash: SPAT_STRETCH * (links[index].speed.abs() / SPAT_SPEED).min(1.),
                    blur: DOTS_BLURRED * (1. - quint(spat / CHAIN_SPAN)),
                    opacity: (spat / DOT_SHOW).min(1.),
                },
                false => Pose::HIDDEN,
            },
        });
        // each comes out of the one before it
        hide_inside(&mut poses, [0, 0, 1]);
        poses
    }

    /// Where each dot stands as it leaves: all three crouch and hop a little at once, and the far
    /// two go back into the first from below as the chain shortens under them, each swelling like
    /// a held breath. The first swallows them, swells with them and bursts where the next line
    /// starts. They set out from `raised` verse sizes above their row, where the sweep's lift had
    /// put them.
    fn exiting(&self, raised: [f32; 3]) -> [Pose; 3] {
        let Some(gone) = self.gone().filter(|_| self.moving) else {
            return [Pose::REST; 3];
        };
        let (dots, hopped, bursting) = left(gone, raised);
        // the dot each goes into: the nearest before it still there, or the first
        let into: [usize; 3] = std::array::from_fn(|index| {
            (0..index)
                .rev()
                .find(|&before| dots[before].here)
                .unwrap_or(0)
        });
        let flying = |dot: &Leaver| -LEAVE_TALL * (dot.up.velocity.abs() / LEAVE_RISING).min(1.);
        let mut poses: [Pose; 3] = std::array::from_fn(|index| {
            let dot = &dots[index];
            if !dot.here {
                return Pose::HIDDEN;
            }
            let size = dot.size.position.max(0.);
            let squash = match hopped {
                true => flying(dot),
                false => LEAVE_SQUAT,
            };
            match index {
                0 => Pose {
                    up: dot.up.position,
                    scale: size,
                    squash,
                    blur: match bursting {
                        true => LEAVE_BURST_BLUR * (1. - size).clamp(0., 1.),
                        false => 0.,
                    },
                    opacity: (size / LEAVE_FADE).min(1.),
                    ..Pose::REST
                },
                _ => {
                    let gap = (dot.along.position - dots[into[index]].along.position).clamp(0., 1.);
                    Pose {
                        back: index as f32 - dot.along.position,
                        up: dot.up.position,
                        scale: size * (LEAVE_SMALL + (1. - LEAVE_SMALL) * gap.sqrt()),
                        squash: match hopped {
                            true => {
                                LEAVE_STRETCH * (dot.along.velocity.abs() / LEAVE_FAST).min(1.)
                                    + squash
                            }
                            false => squash,
                        },
                        blur: DOTS_BLURRED * (1. - gap),
                        opacity: 1.,
                    }
                }
            }
        });
        hide_inside(&mut poses, into);
        poses
    }

    /// When the sweep reaches dot `index` and when it has lit it fully, which is how long that dot
    /// is held as a sung syllable is, for dots `dot` wide and `gap` apart.
    fn held(&self, index: usize, dot: Pixels, gap: Pixels) -> Range<std::time::Duration> {
        let span = self.leaving().saturating_sub(self.lighting());
        // the soft edge is a dot wide, so the sweep runs a dot past the last one
        let along = dot * 4. + gap * 2.;
        let at = |reach: Pixels| self.lighting() + span.mul_f32(reach / along);
        let near = (dot + gap) * index as f32;
        at(near)..at(near + dot * 2.)
    }

    /// How far dot `index` is lifted, from 0 to 1, for dots `dot` wide and `gap` apart. The dot
    /// the sweep is halfway across stands highest, and as the sweep moves on it settles exactly as
    /// the next one rises, so the lift is handed along the dots. The first rises from rest as the
    /// sweep sets out and the last is back at rest as it ends.
    fn lifted(&self, index: usize, dot: Pixels, gap: Pixels) -> f32 {
        if !self.moving {
            return 0.;
        }
        let pitch = dot + gap;
        let along = dot * 4. + gap * 2.;
        // the sweep's soft edge is a dot wide, so it is halfway across a dot once it reaches a
        // dot past that dot's start
        let middle = |index: usize| pitch * index as f32 + dot;
        let front = along * self.swept();
        let here = middle(index);
        let reach = match front < here {
            true => index
                .checked_sub(1)
                .map_or(here, |before| here - middle(before)),
            false => match index < 2 {
                true => pitch,
                false => along - here,
            },
        };
        let away = ((front - here) / reach).clamp(-1., 1.);
        (away * std::f32::consts::FRAC_PI_2).cos().powi(2)
    }

    /// How large the dots are against their resting size. They breathe in whole breaths that fill
    /// the break, so the last ends at rest just as they leave.
    fn scale(&self) -> f32 {
        let leaving = self.leaving();
        if !self.moving || self.position >= leaving {
            return 1.;
        }
        let body = leaving.saturating_sub(self.lighting()).as_secs_f32();
        let breaths = (body / BREATH_SPAN.as_secs_f32()).floor().max(1.);
        let into = self.position.saturating_sub(self.lighting()).as_secs_f32();
        let phase = (into / body.max(f32::EPSILON) * breaths).fract();
        1. + BREATH * (1. - (phase * std::f32::consts::TAU).cos()) / 2.
    }

    /// The row of dots, `room` tall while the sheet opens and closes it, against the right edge
    /// when `mirrored`, and glowing where sung words do when `glow`.
    fn dots(
        &self,
        verse: Pixels,
        room: Pixels,
        mirrored: bool,
        glow: bool,
        window: &Window,
        theme: &ui::Theme,
    ) -> Div {
        // The dots are laid out on whole pixels at their largest and scaled down as one image, so
        // all three stay the same round shape and on one line. They grow from the edge the text
        // starts at, as a sung line does, so the first dot never leaves it.
        let largest = 1. + BREATH;
        let dot = snapped(verse * DOT * largest, window);
        let gap = snapped(verse * DOT_GAP * largest, window);
        let width = dot * 3. + gap * 2.;
        // Each dot glows as a held syllable does, from when the sweep reaches it until it is lit.
        let held: [Range<std::time::Duration>; 3] =
            std::array::from_fn(|index| self.held(index, dot, gap));
        let blur = verse * GLOW_BLUR * largest;
        // Once the dots leave the chain carries them, from as high as the lift held them.
        let lifted: [f32; 3] = std::array::from_fn(|index| self.lifted(index, dot, gap));
        let leaving = self.gone().is_some();
        let (entering, exiting) = (
            self.entering(),
            self.exiting(lifted.map(|lifted| DOT_LIFT * lifted)),
        );
        let poses: [Pose; 3] = std::array::from_fn(|index| entering[index].then(exiting[index]));
        let glows: [f32; 3] = std::array::from_fn(|index| match glow {
            true => {
                let held = &held[index];
                glowing(held.start, held.end, self.position) * poses[index].opacity
            }
            false => 0.,
        });
        let lift = verse * DOT_LIFT * largest;
        let pitch = dot + gap;
        let sung = |index: usize, this: Div| {
            let pose = poses[index];
            let x = pitch
                * pose.back
                * match mirrored {
                    true => 1.,
                    false => -1.,
                };
            let raised = match leaving {
                true => 0.,
                false => lifted[index],
            };
            let y = -(lift * raised + verse * largest * pose.up);
            this.when(pose.squash.abs() > 1e-3, |this| {
                // the footprint stays a dot, so the others keep their places
                let wide = dot * (1. + pose.squash);
                let tall = dot / (1. + pose.squash);
                this.w(wide)
                    .h(tall)
                    .mx((dot - wide) / 2.)
                    .my((dot - tall) / 2.)
            })
            .when(x != px(0.) || y != px(0.), |this| {
                this.layer_translate(gpui::point(x, y))
            })
            .map(|this| match stepped(dot * pose.blur) {
                soft if soft > HAZE_LEAST => this.blur(soft),
                _ => this,
            })
            .when((pose.scale - 1.).abs() > 1e-3, |this| {
                this.layer_scale(pose.scale.max(0.01))
                    // the first dot grows from the edge the text starts at, so it never leaves it
                    .when(index == 0, |this| {
                        this.layer_scale_origin(gpui::point(
                            match mirrored {
                                true => 1.,
                                false => 0.,
                            },
                            0.5,
                        ))
                    })
            })
        };
        // The layer the dots scale in keeps only what lies inside it, so it reaches past them as
        // far as their glow does.
        let margin = snapped(blur * 3., window);
        let row = |dots: [Div; 3]| {
            div()
                .absolute()
                .top(margin)
                .w(width)
                .flex()
                .gap(gap)
                .map(|this| match mirrored {
                    true => this.right(margin).flex_row_reverse(),
                    false => this.left(margin),
                })
                .children(dots)
        };
        let round = || div().flex_none().size(dot).rounded_full();
        let tinted = |index: usize, tint: gpui::Hsla| {
            sung(index, round().bg(tint.opacity(poses[index].opacity)))
        };
        let halos = glow.then(|| {
            row(std::array::from_fn(|index| {
                sung(
                    index,
                    round().shadow(vec![BoxShadow {
                        color: theme.foreground.opacity(glows[index]),
                        offset: Point::default(),
                        blur_radius: blur,
                        spread_radius: px(0.),
                        inset: false,
                    }]),
                )
            }))
        });
        // The sung colour lies over the unsung dots up to the sweep, its far edge a dot wide and
        // soft as a sung letter's is, and runs past the last dot by that edge so it ends fully lit.
        // A glowing dot lets some of its glow through, as a glowing letter does.
        let front = (width + dot) * self.swept();
        let lit = |share: [f32; 3]| {
            row(std::array::from_fn(|index| {
                let see = GLOW_SEE * (glows[index] / GLOW_MOST).min(1.);
                tinted(index, theme.foreground.opacity((1. - see) * share[index]))
            }))
        };
        let sweep = match self.swept() >= 1. || self.cut.is_some() {
            // All lit, or left early with the dots moving off where the sweep stood: each takes as
            // much of the sung colour as the sweep laid on it, whole, so nothing cuts the dots at
            // the sweep's edges as they leave.
            true => Some(lit(std::array::from_fn(|index| {
                covered((front - pitch * index as f32) / dot)
            }))),
            false => (front > px(0.)).then(|| {
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .w(front)
                    .overflow_hidden()
                    .map(|this| match mirrored {
                        true => this.right(margin).fade_sides(dot, px(0.)),
                        false => this.left(margin).fade_sides(px(0.), dot),
                    })
                    .child(lit([1.; 3]).map(|this| match mirrored {
                        true => this.right_0(),
                        false => this.left_0(),
                    }))
            }),
        };
        let room_across = width + margin * 2.;
        let start = margin / room_across;
        let tall = dot + margin * 2.;
        let inset = snapped(verse * DOT_INSET, window) - margin;
        div().h(room).flex().items_center().child(
            div()
                .flex_none()
                .relative()
                .w(room_across)
                .h(tall)
                // the room for the glow reaches past the dots on both sides without widening the row
                .map(|this| match mirrored {
                    true => this.mr(inset).ml(-margin),
                    false => this.ml(inset).mr(-margin),
                })
                .layer_scale(self.scale() / largest)
                .layer_scale_origin(match mirrored {
                    true => gpui::point(1. - start, 0.5),
                    false => gpui::point(start, 0.5),
                })
                .children(halos)
                .child(row(std::array::from_fn(|index| {
                    tinted(index, quiet(theme))
                })))
                .children(sweep),
        )
    }
}

fn wordless(key: &'static str, icon: &'static str) -> gpui::AnyElement {
    Vacancy::new(i18n::lookup(key, None))
        .spoken(key)
        .icon(icon)
        .flex_1()
        .into_any_element()
}

/// Whether a line by `voice` sits against the right edge. The lead voice starts on the side its
/// script starts from, and a counter voice answers from the other.
fn hugs_end(voice: Voice, mirrored: bool) -> bool {
    voice.lead() == mirrored
}

/// Whether most lines of `lyrics` read right to left, as Arabic or Hebrew do, so the lyrics sit
/// against the right edge. Lines without a letter that has a direction do not count.
fn reads_right_to_left(lyrics: &music::Lyrics) -> bool {
    let lean = |text: &str| match unicode_bidi::get_base_direction(text) {
        Direction::Rtl => 1,
        Direction::Ltr => -1,
        Direction::Mixed => 0,
    };
    let leaning: i32 = match lyrics {
        music::Lyrics::Plain { text, .. } => text.lines().map(lean).sum(),
        music::Lyrics::Synced { lines } => lines.iter().map(|line| lean(&line.text)).sum(),
    };
    leaning > 0
}

/// Whether `text` starts right to left, going by its first letter that has a direction.
fn right_to_left(text: &str) -> bool {
    unicode_bidi::get_base_direction(text) == Direction::Rtl
}

/// Whether any letter of `text` reads right to left.
fn has_right_to_left(text: &str) -> bool {
    text.chars().any(|letter| {
        matches!(
            unicode_bidi::bidi_class(letter),
            BidiClass::R | BidiClass::AL
        )
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{LyricsLine, LyricsWord};
    use ui::Springs;

    use super::{
        QueuePosition, Sections, Slot, active_lyrics_row, anchored_lyrics_offset,
        background_line_singing, karaoke_fragments, karaoke_tail, karaoke_window, lag_spring,
        line_has_passed, line_row, lyric_row_count, plain_lyrics_fragments, primary_karaoke_fade,
        primary_karaoke_visible, wrap_fragment_widths,
    };
    use gpui::px;
    use ui::Motion;

    fn slots(sections: Sections) -> Vec<Slot> {
        (0..sections.len())
            .filter_map(|i| sections.slot(i))
            .collect()
    }

    #[test]
    fn lays_out_every_section() {
        let sections = Sections::new(
            2,
            true,
            [
                state::QueueKind::Context,
                state::QueueKind::Queued,
                state::QueueKind::Context,
                state::QueueKind::Suggested,
            ],
        );

        assert_eq!(sections.current_index(), Some(4));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0)),
                Slot::Track(QueuePosition::Past(1)),
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
                Slot::Header("queue-next-in-queue"),
                Slot::Track(QueuePosition::Upcoming(1)),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(2)),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(3)),
            ]
        );
    }

    #[test]
    fn suggests_similar_tracks_without_anything_up_next() {
        let sections = Sections::new(0, true, [state::QueueKind::Suggested]);

        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn drops_headers_for_empty_sections() {
        let sections = Sections::new(0, true, [state::QueueKind::Context]);

        assert_eq!(sections.current_index(), Some(1));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn lays_out_history_without_a_current_track() {
        let sections = Sections::new(1, false, []);

        assert_eq!(sections.current_index(), None);
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0))
            ]
        );
    }

    #[test]
    fn an_empty_queue_has_no_rows() {
        let sections = Sections::new(0, false, []);

        assert_eq!(sections.len(), 0);
        assert_eq!(sections.current_index(), None);
    }

    #[test]
    fn a_long_instrumental_pause_gets_its_own_lyrics_row() {
        let lines = [
            LyricsLine {
                start: Duration::from_secs(2),
                end: Some(Duration::from_secs(5)),
                text: "first".to_owned(),
                ..Default::default()
            },
            LyricsLine {
                start: Duration::from_secs(12),
                end: Some(Duration::from_secs(15)),
                text: "second".to_owned(),
                ..Default::default()
            },
        ];

        assert_eq!(lyric_row_count(&lines), 3);
        assert_eq!(line_row(&lines, 0), 0);
        assert_eq!(line_row(&lines, 1), 2);
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(8)), Some(1));
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(13)), Some(2));
    }

    #[test]
    fn word_timing_exposes_a_pause_hidden_by_the_line_end() {
        let lines = [
            LyricsLine {
                start: Duration::from_secs(2),
                end: Some(Duration::from_secs(12)),
                text: "first".to_owned(),
                words: Some(vec![LyricsWord {
                    start: Duration::from_secs(2),
                    end: Duration::from_secs(5),
                    text: "first".to_owned(),
                }]),
                ..Default::default()
            },
            LyricsLine {
                start: Duration::from_secs(12),
                end: Some(Duration::from_secs(15)),
                text: "second".to_owned(),
                ..Default::default()
            },
        ];

        assert_eq!(lyric_row_count(&lines), 3);
        assert_eq!(active_lyrics_row(&lines, Duration::from_secs(8)), Some(1));
        assert!(line_has_passed(&lines[0], Duration::from_secs(8)));
    }

    #[test]
    fn lyrics_follow_uses_unscrolled_item_bounds() {
        let offset = anchored_lyrics_offset(px(0.), px(200.), px(100.), px(500.));

        assert_eq!(offset, px(-170.));
    }

    #[test]
    fn lyrics_follow_preserves_a_subpixel_target() {
        let offset = anchored_lyrics_offset(px(0.25), px(200.125), px(100.5), px(500.));

        assert!((offset.as_f32() - -169.725).abs() < 0.001);
    }

    #[test]
    fn karaoke_uses_spacing_from_the_complete_line() {
        let text = "I said oooh I'm drowning in the night";
        let words = ["I", "said", "oooh", "I'm", "drowning", "in", "the", "night"]
            .into_iter()
            .enumerate()
            .map(|(index, text)| LyricsWord {
                start: Duration::from_millis(index as u64 * 100),
                end: Duration::from_millis(index as u64 * 100 + 100),
                text: text.to_owned(),
            })
            .collect::<Vec<_>>();

        let fragments = karaoke_fragments(text, &words);

        assert_eq!(fragments.concat(), text);
        assert_eq!(
            fragments,
            [
                "I ",
                "said ",
                "oooh ",
                "I'm ",
                "drowning ",
                "in ",
                "the ",
                "night"
            ]
        );
    }

    #[test]
    fn plain_lyrics_keep_spacing_in_breakable_fragments() {
        let fragments = plain_lyrics_fragments("Ладони полны слёзок, но время");

        assert_eq!(fragments.concat(), "Ладони полны слёзок, но время");
        assert_eq!(fragments, ["Ладони ", "полны ", "слёзок, ", "но ", "время"]);
    }

    #[test]
    fn lyrics_wrap_at_the_active_size_plan() {
        let rows = wrap_fragment_widths(&[px(40.), px(35.), px(30.), px(20.)], &[true; 4], px(80.));

        assert_eq!(rows, [0..2, 2..4]);
    }

    #[test]
    fn lyrics_keep_an_oversized_fragment_on_its_own_row() {
        let rows = wrap_fragment_widths(&[px(120.), px(30.), px(30.)], &[true; 3], px(80.));

        assert_eq!(rows, [0..1, 1..3]);
    }

    #[test]
    fn lyrics_row_springs_stagger_without_changing_their_damping_ratio() {
        let (first_frequency, first_ratio) = lag_spring(0.).canonical();
        let (last_frequency, last_ratio) = lag_spring(1.).canonical();

        assert!(first_frequency > last_frequency);
        assert!((first_ratio - last_ratio).abs() < f32::EPSILON);
        assert!(
            first_ratio < 1.,
            "the lyrics settle should have a subtle overshoot"
        );
    }

    #[test]
    fn lyrics_keep_their_tuned_spring_presets() {
        assert_eq!(Springs::LYRICS_SCROLL.stiffness, 170.);
        assert_eq!(Springs::LYRICS_SCROLL.damping, 23.);
        assert_eq!(Springs::LYRICS_SCROLL.mass, 1.);
        assert_eq!(Springs::LYRICS_ROW.stiffness, 210.);
        assert_eq!(Springs::LYRICS_ROW.damping, 22.);
        assert_eq!(Springs::LYRICS_ROW.mass, 1.);
    }

    #[test]
    fn a_late_first_word_uses_the_whole_lead_in() {
        let words = vec![
            LyricsWord {
                start: Duration::from_millis(1500),
                end: Duration::from_millis(1900),
                text: "first".to_owned(),
            },
            LyricsWord {
                start: Duration::from_millis(2000),
                end: Duration::from_millis(2400),
                text: "second".to_owned(),
            },
        ];

        assert_eq!(
            karaoke_window(Duration::from_millis(1000), &words, 0),
            (Duration::from_millis(1000), Duration::from_millis(1900))
        );
    }

    #[test]
    fn an_overlapped_primary_line_keeps_singing_in_the_background() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(!primary_karaoke_visible(
            &line,
            false,
            Duration::from_millis(1999)
        ));
        assert!(primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(5)
        ));
        assert!(primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(8)
        ));
        assert!(!primary_karaoke_visible(
            &line,
            false,
            Duration::from_secs(8) + karaoke_tail()
        ));
    }

    #[test]
    fn the_active_primary_line_keeps_its_completed_sweep_until_departure() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(5)),
            text: "line".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(5),
                text: "line".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(primary_karaoke_visible(&line, true, Duration::from_secs(8)));
    }

    #[test]
    fn a_finished_background_line_fades_from_white_to_gray() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };
        let fade = Motion::Control.span();

        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_millis(7999)),
            0.
        );
        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_secs(8) + fade / 2),
            0.5
        );
        assert_eq!(
            primary_karaoke_fade(&line, false, Duration::from_secs(8) + fade),
            1.
        );
        assert_eq!(
            primary_karaoke_fade(&line, true, Duration::from_secs(8) + fade),
            0.
        );
    }

    #[test]
    fn only_a_currently_singing_background_line_gets_the_reduced_blur() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(8)),
            text: "Wake me up inside".to_owned(),
            words: Some(vec![LyricsWord {
                start: Duration::from_secs(2),
                end: Duration::from_secs(8),
                text: "Wake me up inside".to_owned(),
            }]),
            ..Default::default()
        };

        assert!(!background_line_singing(
            &line,
            false,
            Duration::from_millis(1999)
        ));
        assert!(background_line_singing(
            &line,
            false,
            Duration::from_secs(5)
        ));
        assert!(!background_line_singing(
            &line,
            false,
            Duration::from_secs(8)
        ));
        assert!(!background_line_singing(
            &line,
            true,
            Duration::from_secs(5)
        ));
    }

    #[test]
    fn a_finished_line_stays_past_during_a_gap() {
        let line = LyricsLine {
            start: Duration::from_secs(2),
            end: Some(Duration::from_secs(5)),
            text: "line".to_owned(),
            ..Default::default()
        };

        assert!(line_has_passed(&line, Duration::from_secs(8)));
    }
}
