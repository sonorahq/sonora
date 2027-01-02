//! The dots an instrumental break of a synced sheet shows while it plays: how they spring out of
//! one another, fill and breathe, and breathe out to nothing before the next line.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::prelude::*;

use gpui::{
    BoxShadow, Div, Pixels, Point, SpringConfig, SpringState, Window, div, ease_in_out,
    linear_color_stop, linear_gradient, px,
};
use ui::snapped;

use crate::shared::quiet;

use super::verse::{
    GLOW_BLUR, GLOW_BLUR_LEAST, GLOW_MOST, GLOW_SEE, HAZE_LEAST, glowing, progress_between, stepped,
};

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
pub(super) const DOTS_OPENING: SpringConfig = ui::spring(0.45, 0.);
const DOTS_CLOSING: Duration = Duration::from_millis(320);
/// How the dots come in, counted from when the room starts to open. The first springs up from
/// nothing at the text's edge after `DOT_APPEAR`, setting out at `DOT_GROWTH_SPEED` sizes a second
/// so it grows a little past its size before settling, and after `DOTS_SPIT` it spits the other two
/// out of
/// its underside. Each shows over `DOT_SHOW` seconds and comes in `DOTS_BLURRED` of its width
/// blurred, clearing as it lands.
const DOT_APPEAR: Duration = Duration::from_millis(80);
const DOTS_SPIT: Duration = Duration::from_millis(130);
const DOT_GROWTH: SpringConfig = ui::spring(0.38, 0.25);
const DOT_GROWTH_SPEED: f32 = 5.;
const DOT_SHOW: f32 = 0.04;
const DOTS_BLURRED: f32 = 0.3;
/// How faint a dot has to be to be drawn without its blur, since it cannot be seen.
const DOT_UNSEEN: f32 = 0.02;
/// How long, in seconds, the first dot takes to clear of its blur.
const DOT_CLEARING: f32 = 0.3;
/// The second dot is spat out `SPAT_FROM` below the first, relative to the verse size, moving along
/// at `SPAT_SPEED` steps a second and up at `SPAT_TOSS` verse sizes a second, and grows from
/// `SPAT_SMALL` of its size over `SPAT_GROWTH` seconds. The first is pushed down at `SPIT_KICK`
/// verse sizes a second as it lets it go. `DOTS_SPIT_NEXT` later the second lets the third go from
/// where it is, as far below the row and tossed up `SPAT_NEXT_TOSS` as hard, pushed on along
/// `SPAT_NEXT` as hard again as the second set out, so the two fan out almost as one.
const SPAT_FROM: f32 = -0.14;
const SPAT_SPEED: f32 = 8.;
const SPAT_TOSS: f32 = 2.;
const SPAT_SMALL: f32 = 0.25;
const SPAT_GROWTH: f32 = 0.35;
const SPIT_KICK: f32 = 0.7;
const DOTS_SPIT_NEXT: f32 = 0.025;
const SPAT_NEXT: f32 = 0.15;
const SPAT_NEXT_TOSS: f32 = 0.7;
/// The springs the dots hang on as they come in, each pulling its dot to its own place in the row,
/// so the far two fan out together like a bellows opening rather than one after the other. Each
/// settles over `CHAIN_SPAN` seconds with `CHAIN_BOUNCE`, the first's `CHAIN_FIRST` as long, and
/// every dot down the row takes `CHAIN_SLOWER` longer. They are worked out `CHAIN_STEP` seconds at
/// a time.
const CHAIN_SPAN: f32 = 0.44;
const CHAIN_BOUNCE: f32 = 0.12;
const CHAIN_FIRST: f32 = 0.8;
const CHAIN_SLOWER: f32 = 0.02;
const CHAIN_STEP: f32 = 1. / 600.;
/// How long after the break starts the sung colour sets out across the dots, once they are in.
const DOTS_HOLD: Duration = Duration::from_millis(500);
/// About how long a breath of the dots lasts, fitted so whole breaths fill the break, how much
/// larger a dot is at its peak, and how much later each dot down the row takes its breath than the
/// one before, so a breath runs along the row as a slow swell rather than all three pulsing as one.
const BREATH_SPAN: Duration = Duration::from_millis(2600);
const BREATH: f32 = 0.12;
const BREATH_LAG: Duration = Duration::from_millis(220);
/// How high the dot being sung stands above the others, relative to the verse size.
const DOT_LIFT: f32 = 0.1;
/// How the dots leave: over `DOTS_LEAVE`, ending `DOTS_GONE` before the next line, each takes one
/// last breath and breathes out to nothing, the last dot first and each one before it
/// `LEAVE_STAGGER` seconds later, so the row empties back toward where the next line starts. The
/// room closes under them as they go.
const DOTS_LEAVE: Duration = Duration::from_millis(330);
const DOTS_GONE: Duration = Duration::from_millis(130);
const LEAVE_STAGGER: f32 = 0.024;
/// Each dot swells toward `LEAVE_SWELL` of its size for `LEAVE_INHALE` seconds, then shrinks to
/// nothing, both on a spring settling over `LEAVE_BREATH` seconds. It fades out as it shrinks from
/// `LEAVE_FADE` of its size to `LEAVE_LAST`, where it is gone, and meanwhile rises from wherever
/// the sweep's lift held it to `LEAVE_RISE` verse sizes above its row on `LEAVE_RISING`.
const LEAVE_SWELL: f32 = 1.22;
const LEAVE_INHALE: f32 = 0.1;
const LEAVE_BREATH: f32 = 0.22;
const LEAVE_FADE: f32 = 0.5;
const LEAVE_LAST: f32 = 0.04;
const LEAVE_RISE: f32 = 0.06;
const LEAVE_RISING: SpringConfig = ui::spring(0.28, 0.);
/// How far the song may run ahead of the time since a break was last drawn and still count as
/// having played on into the next line rather than been seeked there.
const RAN_ON_SLACK: Duration = Duration::from_millis(250);
/// How long a break may go undrawn before a song that left it counts as having done so unseen, as
/// it does while the window is hidden.
const UNWATCHED: Duration = Duration::from_millis(500);

/// Where a dot of an instrumental break stands against where it rests, as it comes in or leaves.
#[derive(Clone, Copy)]
struct Pose {
    /// How far back toward the first dot it stands, in steps from one dot to the next.
    back: f32,
    /// How high above its row it stands, relative to the verse size.
    up: f32,
    scale: f32,
    /// How blurred it is, as a share of a dot's width.
    blur: f32,
    opacity: f32,
}

impl Pose {
    const REST: Self = Self {
        back: 0.,
        up: 0.,
        scale: 1.,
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
            blur: self.blur + other.blur,
            opacity: self.opacity * other.opacity,
        }
    }
}

/// One of the dots of a break as they come in: how far along it stands, in
/// steps from the first dot, how high, relative to the verse size, how fast each changes, and how
/// many seconds ago it was spat out, none while that is not above zero.
#[derive(Clone, Copy, Default)]
struct Link {
    along: f32,
    up: f32,
    speed: f32,
    rising: f32,
    out: f32,
}

/// An instrumental break while it plays, drawn as three dots in the room the sheet opens for it.
/// As the room opens the first dot springs up and spits the other two out, which fan out together,
/// then the sung colour sweeps across them as it does across a sung word, handing a small lift
/// from dot to dot as it goes, while a slow breath runs along the row. Just before the next line
/// they take one last breath and breathe out to nothing, the last first, as the room closes under
/// them.
/// A song that leaves the break early, as a seek away from it does, sees the dots out the same way
/// from wherever they stood. After the last line they stay until the song ends, since no line comes
/// to take their place.
#[derive(Clone, PartialEq)]
pub(super) struct Interlude {
    /// From the end of the line before to the start of the line after, or to the end of the song.
    pub(super) span: Range<Duration>,
    /// Whether the break comes after the last line.
    pub(super) outro: bool,
    /// Where the song is in the break, or where it last was in one it left early.
    pub(super) position: Duration,
    /// How long the dots have been on screen, which is less than the break has played after a
    /// seek into it, so they come in from nothing either way.
    pub(super) shown: Duration,
    /// Whether the dots move at all. With motion turned down they only light up.
    pub(super) moving: bool,
    /// How long ago the song left the break before its end. The dots then stand lit as far as
    /// the sweep had come and leave at once, and the room closes after them.
    pub(super) cut: Option<Duration>,
}

/// An instrumental break as the sheet drew it playing: the line it comes before, which is one past
/// the last for an outro, the break from the end of the line before to that line's start, where the song was in it, how long its dots
/// had shown and when the sheet drew it.
#[derive(Clone)]
pub(super) struct Stand {
    pub(super) line: usize,
    pub(super) span: Range<Duration>,
    pub(super) outro: bool,
    pub(super) position: Duration,
    pub(super) shown: Duration,
    pub(super) drawn: Instant,
}

impl Stand {
    /// Whether a song now at `position` left the break early while the sheet watched, as a seek
    /// away from it does, so its dots are seen out. A playing song that ran on into the next line,
    /// as it does between two frames far apart, or left while the break went undrawn, has its dots
    /// gone already. A paused sheet draws nothing while it stands still, so its age says nothing.
    pub(super) fn left_early(&self, position: Duration, playing: bool) -> bool {
        if !playing {
            return true;
        }
        let since = self.drawn.elapsed();
        let ran_on = position >= self.span.end
            && position.saturating_sub(self.position) <= since + RAN_ON_SLACK;
        since <= UNWATCHED && !ran_on
    }

    /// The break `since` after the song left it early, its dots on their way out. They come in
    /// no further and its room opens no wider than they had when it was left, so a break left as
    /// it starts leaves nothing to see.
    pub(super) fn cut(&self, since: Duration) -> Interlude {
        Interlude {
            span: self.span.clone(),
            outro: self.outro,
            position: self.position,
            shown: self.shown,
            moving: true,
            cut: Some(since),
        }
    }
}

impl Interlude {
    /// How long the dots take to come in and settle, counted from when the sheet first draws the
    /// break. Past it they stand at rest.
    pub(super) const ENTRANCE: Duration = Duration::from_millis(1200);

    /// How far the room for the dots is open, from 0 to 1. It opens as the dots come in and
    /// closes once they are gone, so the next line slides into place right as it starts. A break
    /// left early closes from the moment it is left, in step with the sheet gliding to the line
    /// sought, so the lines move once rather than again after the glide.
    pub(super) fn open(&self) -> f32 {
        if !self.moving {
            return 1.;
        }
        let opening = sprung(DOTS_OPENING, 0., self.shown.as_secs_f32()).min(1.);
        let Some(gone) = self.gone() else {
            return opening;
        };
        // it closes `DOTS_CLOSING` before the dots' time is up, the next line's start for a song
        // that plays on into it
        let over = (DOTS_LEAVE + DOTS_GONE).as_secs_f32();
        let mut closes = over - DOTS_CLOSING.as_secs_f32();
        if self.cut.is_some() {
            let into = self.position.saturating_sub(self.leaving());
            closes = closes.min(into.as_secs_f32());
        }
        // the spring would still be a little open as the line starts, so it is hurried to shut
        let left = |elapsed: f32| 1. - sprung(DOTS_OPENING, 0., elapsed);
        let tail = left(over - closes);
        let closing = (left(gone - closes) - tail) / (1. - tail);
        opening * closing.clamp(0., 1.)
    }

    /// When the dots start to leave, for a song that plays on through the break.
    fn leaving(&self) -> Duration {
        match self.outro {
            true => self.span.end,
            false => self.span.end.saturating_sub(DOTS_GONE + DOTS_LEAVE),
        }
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
    pub(super) fn over(&self) -> bool {
        self.gone()
            .is_some_and(|gone| gone >= (DOTS_LEAVE + DOTS_GONE).as_secs_f32())
    }

    /// When the dots start to light up, once they have come in.
    fn lighting(&self) -> Duration {
        (self.span.start + DOTS_HOLD).min(self.leaving())
    }

    /// How far the sung colour has swept across the dots, from 0 to 1. It crosses them at an even
    /// pace and reaches the end of the last one as they start to leave, so they never stand all
    /// lit and waiting.
    fn swept(&self) -> f32 {
        progress_between(self.lighting(), self.leaving(), self.position)
    }

    /// Where each dot stands as it comes in: the first springs up from nothing at the text's edge
    /// and spits the other two up out of its underside, which fan out to their places together.
    fn entering(&self) -> [Pose; 3] {
        if !self.moving || self.shown >= Self::ENTRANCE {
            return [Pose::REST; 3];
        }
        let shown = self.shown.as_secs_f32();
        let spat = shown - DOTS_SPIT.as_secs_f32();
        let links = fanned(spat);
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
            _ => {
                let Link { along, up, out, .. } = links[index];
                match out > 0. {
                    true => Pose {
                        back: index as f32 - along,
                        up,
                        scale: SPAT_SMALL + (1. - SPAT_SMALL) * quint(out / SPAT_GROWTH),
                        blur: DOTS_BLURRED * (1. - quint(out / CHAIN_SPAN)),
                        opacity: (out / DOT_SHOW).min(1.),
                    },
                    false => Pose::HIDDEN,
                }
            }
        });
        // each comes out of the one before it
        hide_inside(&mut poses, [0, 0, 1]);
        poses
    }

    /// Where each dot stands as it leaves: each takes one last breath and breathes out to nothing,
    /// the last dot first and each one before it a moment later, rising a little as it goes from
    /// `raised` verse sizes above its row, where the sweep's lift had put it.
    fn exiting(&self, raised: [f32; 3]) -> [Pose; 3] {
        let Some(gone) = self.gone().filter(|_| self.moving) else {
            return [Pose::REST; 3];
        };
        std::array::from_fn(|index| {
            let local = gone - LEAVE_STAGGER * (2 - index) as f32;
            if local <= 0. {
                return Pose {
                    up: raised[index],
                    ..Pose::REST
                };
            }
            let scale = breathed_out(local);
            if scale <= LEAVE_LAST {
                return Pose::HIDDEN;
            }
            let rise = sprung(LEAVE_RISING, 0., local);
            Pose {
                up: raised[index] + (LEAVE_RISE - raised[index]) * rise,
                scale,
                opacity: ease_in_out(
                    ((scale - LEAVE_LAST) / (LEAVE_FADE - LEAVE_LAST)).clamp(0., 1.),
                ),
                ..Pose::REST
            }
        })
    }

    /// When the sweep reaches dot `index` and when it has lit it fully, which is how long that dot
    /// is held as a sung syllable is, for dots `dot` wide and `gap` apart.
    fn held(&self, index: usize, dot: Pixels, gap: Pixels) -> Range<Duration> {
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

    /// How large dot `index` is against its resting size. Each breathes in whole breaths that fill
    /// the break from `BREATH_LAG` after the one before, so a breath runs along the row and the
    /// last ends at rest just as they leave.
    fn breath(&self, index: usize) -> f32 {
        let leaving = self.leaving();
        if !self.moving || self.position >= leaving {
            return 1.;
        }
        // Every dot takes as many breaths over as long, so the swell keeps its lag along the row,
        // and the last dot's last breath ends as they leave.
        let body = leaving
            .saturating_sub(self.lighting() + BREATH_LAG * 2)
            .as_secs_f32();
        if body <= 0. {
            return 1.;
        }
        let breaths = (body / BREATH_SPAN.as_secs_f32()).round().max(1.);
        let start = self.lighting() + BREATH_LAG * index as u32;
        let into = self.position.saturating_sub(start).as_secs_f32().min(body);
        let phase = (into / body * breaths).fract();
        1. + BREATH * (1. - (phase * std::f32::consts::TAU).cos()) / 2.
    }

    /// The row of dots, `room` tall while the sheet opens and closes it, against the right edge
    /// when `mirrored`, and glowing where sung words do when `glow`.
    pub(super) fn dots(
        &self,
        verse: Pixels,
        room: Pixels,
        mirrored: bool,
        glow: bool,
        window: &Window,
        theme: &ui::Theme,
    ) -> Div {
        // The dots are laid out on whole pixels where they rest, and whatever they do is drawn
        // over that as a shift and a scale of each dot alone, so they glide rather than step a
        // pixel at a time and stay round. The first grows from the edge the text starts at, as a
        // sung line does, so it never leaves it.
        let dot = snapped(verse * DOT, window);
        let gap = snapped(verse * DOT_GAP, window);
        let width = dot * 3. + gap * 2.;
        let pitch = dot + gap;
        // Each dot glows as a held syllable does, from when the sweep reaches it until it is lit.
        let held: [Range<Duration>; 3] = std::array::from_fn(|index| self.held(index, dot, gap));
        // Once the dots leave their springs carry them, from as high as the lift held them.
        let lifted: [f32; 3] = std::array::from_fn(|index| self.lifted(index, dot, gap));
        let leaving = self.gone().is_some();
        let (entering, exiting) = (
            self.entering(),
            self.exiting(lifted.map(|lifted| DOT_LIFT * lifted)),
        );
        let poses: [Pose; 3] = std::array::from_fn(|index| {
            let breath = Pose {
                scale: self.breath(index),
                ..Pose::REST
            };
            entering[index].then(exiting[index]).then(breath)
        });
        // The sung colour lies over each dot up to the sweep, its far edge a dot wide and soft as a
        // sung letter's is, and runs past the last dot by that edge so it ends fully lit.
        let front = (width + dot) * self.swept();
        // how far the sweep's front stands past dot `index`'s near side, in dot widths
        let reach = |index: usize| (front - pitch * index as f32) / dot;
        // A letter's glow is hidden under its unsung part, but a dot's lies around the whole dot,
        // so it comes up as the sweep crosses the dot rather than all at once.
        let glows: [f32; 3] = std::array::from_fn(|index| match glow {
            true => {
                let held = &held[index];
                glowing(held.start, held.end, held.end - held.start, self.position)
                    * ease_in_out((reach(index) / 2.).clamp(0., 1.))
                    * poses[index].opacity
            }
            false => 0.,
        });
        let lift = verse * DOT_LIFT;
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
            let y = -lift * raised - verse * pose.up;
            this.when(x != px(0.) || y != px(0.), |this| {
                this.layer_translate(gpui::point(x, y))
            })
            // a dot all but hidden inside another is not worth a layer of its own to blur
            .map(|this| match stepped(dot * pose.blur) {
                soft if soft > HAZE_LEAST && pose.opacity > DOT_UNSEEN => this.blur(soft),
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
        // The sung colour is painted on the dot itself, so it goes wherever the dot goes. A glowing
        // dot lets some of its glow through, as a glowing letter does.
        let toward = match mirrored {
            true => 270.,
            false => 90.,
        };
        let paint = |index: usize| -> gpui::Background {
            let pose = poses[index];
            let see = GLOW_SEE * (glows[index] / GLOW_MOST).min(1.);
            let unsung = quiet(theme).opacity(pose.opacity);
            let sung = theme.foreground.opacity((1. - see) * pose.opacity);
            match reach(index) {
                reach if reach <= 0. => unsung.into(),
                reach if reach >= 2. => sung.into(),
                reach => linear_gradient(
                    toward,
                    linear_color_stop(sung, reach - 1.),
                    linear_color_stop(unsung, reach),
                ),
            }
        };
        let blur = (verse * GLOW_BLUR).max(GLOW_BLUR_LEAST);
        let inset = snapped(verse * DOT_INSET, window);
        div().h(room).flex().items_center().child(
            div()
                .flex()
                .gap(gap)
                // A letter is drawn a little in from where it starts, so the dots start as far in,
                // and keep as far from the row's other end so a hover is even around them.
                .mx(inset)
                .when(mirrored, |this| this.flex_row_reverse())
                .children((0..3).map(|index| {
                    let halo = glows[index] > 0.;
                    sung(
                        index,
                        div()
                            .flex_none()
                            .size(dot)
                            .rounded_full()
                            .bg(paint(index))
                            .when(halo, |this| {
                                this.shadow(vec![BoxShadow {
                                    color: theme.foreground.opacity(glows[index]),
                                    offset: Point::default(),
                                    blur_radius: blur,
                                    spread_radius: px(0.),
                                    inset: false,
                                }])
                            }),
                    )
                })),
        )
    }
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

/// Where the dots of a break stand `spat` seconds after the first spat the second out. Each hangs
/// on a spring: the first is held at the text's edge and each of the others is pulled to its own
/// place in the row. The third rides inside the second until that lets it go. A dot let go partway
/// through has no closed form, so the springs are worked out a small step at a time from the spit.
fn fanned(spat: f32) -> [Link; 3] {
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
    // the first is pushed down as it spits the second up out of its underside
    links[0].rising = -SPIT_KICK;
    links[1] = Link {
        along: 0.,
        up: SPAT_FROM,
        speed: SPAT_SPEED,
        rising: SPAT_TOSS,
        out: 0.,
    };
    links[2] = links[1];
    let next = (DOTS_SPIT_NEXT / CHAIN_STEP).round() as usize;
    for step in 0..(spat / CHAIN_STEP).round() as usize {
        if step == next {
            let carrier = links[1];
            links[2] = Link {
                up: SPAT_FROM,
                speed: carrier.speed + SPAT_SPEED * SPAT_NEXT,
                rising: SPAT_TOSS * SPAT_NEXT_TOSS,
                ..carrier
            };
        }
        for index in 0..links.len() {
            if index == 2 && step < next {
                links[2] = links[1];
                continue;
            }
            let natural = springs[index];
            let along = index as f32;
            let pull = |off: f32, speed: f32| {
                (-natural * natural * off - 2. * damping * natural * speed) * CHAIN_STEP
            };
            let link = &mut links[index];
            if index > 0 {
                link.speed += pull(link.along - along, link.speed);
            }
            link.rising += pull(link.up, link.rising);
            link.along += link.speed * CHAIN_STEP;
            link.up += link.rising * CHAIN_STEP;
        }
    }
    links[1].out = spat;
    links[2].out = spat - DOTS_SPIT_NEXT;
    links
}

/// How large a dot is, against its size, `local` seconds after it starts to leave: it breathes in
/// toward `LEAVE_SWELL` for `LEAVE_INHALE` and then out to nothing, worked out `CHAIN_STEP` at a
/// time so the breath out sets off at the speed the breath in had.
fn breathed_out(local: f32) -> f32 {
    let mut size = SpringState {
        position: 1.,
        velocity: 0.,
    };
    for step in 0..(local / CHAIN_STEP).round() as usize {
        let target = match step as f32 * CHAIN_STEP < LEAVE_INHALE {
            true => LEAVE_SWELL,
            false => 0.,
        };
        pulled(&mut size, target, LEAVE_BREATH, 0.);
    }
    size.position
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A break from 2 to 12 seconds the song left at `position`, `cut` ago.
    fn left(position: Duration, cut: Duration) -> Interlude {
        Interlude {
            span: Duration::from_secs(2)..Duration::from_secs(12),
            outro: false,
            position,
            shown: Duration::from_secs(5),
            moving: true,
            cut: Some(cut),
        }
    }

    #[test]
    fn break_left_early_closes_at_once_and_in_one_go() {
        let end = Duration::from_secs(12);
        for position in [Duration::from_secs(7), end - DOTS_GONE - DOTS_LEAVE / 2] {
            let room: Vec<f32> = (0..=29)
                .map(|frame| left(position, Duration::from_millis(16 * frame)).open())
                .collect();
            assert!(room[1] < room[0], "the room waits before it closes");
            assert!(room.windows(2).all(|pair| pair[1] <= pair[0]));
            assert_eq!(room.last(), Some(&0.));
        }
    }

    #[test]
    fn break_left_while_closing_carries_on_from_where_it_was() {
        let position = Duration::from_secs(12) - Duration::from_millis(200);
        let playing = Interlude {
            cut: None,
            ..left(position, Duration::ZERO)
        };
        let cut = left(position, Duration::ZERO);
        assert!((playing.open() - cut.open()).abs() < 1e-3);
        assert!(playing.open() < 1.);
    }

    #[test]
    fn dots_after_the_last_line_stay_until_the_song_ends() {
        let outro = |position: Duration, cut: Option<Duration>| Interlude {
            outro: true,
            cut,
            ..left(position, Duration::ZERO)
        };
        let end = Duration::from_secs(12);
        for position in [end - DOTS_GONE, end] {
            let playing = outro(position, None);
            assert!(playing.open() > 0.99 && !playing.over());
        }
        // a seek away from them still sees them out
        assert!(outro(end, Some(DOTS_LEAVE + DOTS_GONE)).over());
    }
}
