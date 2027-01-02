//! Everything on the pages that moves. One spring travels between the pages, and the colours, the
//! light, the plateau, the picture and the progress all follow from where it stands. The words fade
//! from one page to the next, the plateau stretches over the window as the setup comes and goes,
//! and a setup that is up as Sonora starts comes out of a blur.

use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{App, Div, Pixels, SpringConfig, Window, px};
use ui::Sprung;

use super::glide::{Glide, part};
use super::{Flow, Step};

/// How the surface travels to the next page.
const TRAVEL: SpringConfig = ui::spring(0.45, 0.);
/// How long a page's words take to give way to the next ones.
const PASSAGE: Duration = Duration::from_millis(340);
/// The share of a passage in which the last words fade out. The next ones come in after it part by
/// part, each this much later than the one before, and take the length of `COMING`.
const LEAVING: f32 = 0.24;
const STAGGER: f32 = 0.1;
const COMING: f32 = 0.56;
/// How far words rise as they come in.
const RISE: Pixels = px(8.);
/// The part of the setup's way over the app in which it fades, the point from which its plateau
/// leaves the window's edges for its place, and the point from which the words come. The first two
/// overlap, so that no frame is empty.
pub(super) const FADE: f32 = 0.45;
const STRETCH: f32 = 0.3;
const SETTLED: f32 = 0.5;
/// How the plateau travels between the window's edges and its place. It comes to rest slowly, after
/// the setup has covered the app.
const PLATEAU: SpringConfig = ui::spring(0.55, 0.);
/// How near its end that travel counts as landed. It crosses most of the window, so a coarser end
/// would show as a jump.
const LANDED: f32 = 2e-4;
/// How long the setup takes to come out of a blur when Sonora starts with it.
const INTRO: Duration = Duration::from_millis(1000);
/// How long the intro waits after the first frame. The desktop is still opening the window in that
/// time and the app is still starting, so its beginning would be lost.
const HOLD: Duration = Duration::from_millis(300);
/// The share of the intro in which the surface fades in, the one in which it clears, and the point
/// from which the words come. They come one part after another, as on a change of page.
const DAWN: f32 = 0.4;
const CLEARED: f32 = 0.8;
const SPOKEN: f32 = 0.35;
/// How blurred the surface and the words are at first, and how much larger the surface is. The
/// larger surface keeps the soft edge of the blur outside the window.
const HAZE: Pixels = px(40.);
const WORD_HAZE: Pixels = px(14.);
const LOOM: f32 = 0.08;

/// The state of the motion between frames.
pub(super) struct Motion {
    shown: Step,
    /// The page before, while the words of the one now showing take over from it.
    left: Option<Step>,
    passage: Glide,
    /// Where the surface stands between the pages, as the index of a page.
    at: Sprung,
    /// How far the plateau is stretched over the whole window, `None` before the first frame.
    stretch: Option<Sprung>,
    /// When the first frame was drawn and how far the setup has come out of its blur since, `None`
    /// before that frame.
    intro: Option<(Instant, Glide)>,
}

impl Motion {
    /// The motion at rest on `step`.
    pub(super) fn new(step: Step) -> Self {
        Self {
            shown: step,
            left: None,
            passage: Glide::at(1.),
            at: Sprung::at(step.index() as f32),
            stretch: None,
            intro: None,
        }
    }

    /// Steps everything towards where `flow` stands and answers how this frame looks.
    pub(super) fn follow(&mut self, flow: &Flow, window: &Window, cx: &App) -> Moment {
        let (step, lift) = (flow.step, flow.lift);
        let turned = step != self.shown;
        // while the setup is still coming over the app nobody has seen the last page leave
        let fresh = turned && lift < STRETCH;
        if fresh {
            *self = Self {
                stretch: Some(Sprung::at(1.)),
                intro: self.intro,
                ..Self::new(step)
            };
        } else if turned {
            self.left = Some(self.shown);
            self.shown = step;
            self.passage = Glide::at(0.);
        }
        let at = self
            .at
            .follow(step.index() as f32, TRAVEL, 1e-3, window, cx);
        let stretch = self.follow_stretch(flow, window, cx);
        let intro = self.follow_intro(lift, window, cx);
        let passage = self.passage.follow(1., PASSAGE, window, cx);
        if passage == 1. {
            self.left = None;
        }
        // the words of the intro come the way they do on a change of page
        let (passage, haze) = match intro < 1. {
            true => (
                LEAVING + (1. - LEAVING) * part(intro, SPOKEN, 1.),
                WORD_HAZE,
            ),
            false => (passage, Pixels::ZERO),
        };
        Moment {
            step,
            left: self.left,
            fresh,
            at: at.clamp(0., (Step::ALL.len() - 1) as f32),
            stretch,
            lift,
            intro,
            passage,
            haze,
        }
    }

    /// Steps the plateau between the window's edges and its place. A setup that is up from the
    /// start has it in its place.
    fn follow_stretch(&mut self, flow: &Flow, window: &Window, cx: &App) -> f32 {
        let placed = flow.open && flow.lift >= STRETCH;
        self.stretch
            .get_or_insert_with(|| Sprung::at(1. - flow.lift.floor()))
            .follow(f32::from(u8::from(!placed)), PLATEAU, LANDED, window, cx)
            .clamp(0., 1.)
    }

    /// Steps the intro. Only a setup that is up as Sonora starts has one, since any other comes over
    /// the app.
    fn follow_intro(&mut self, lift: f32, window: &Window, cx: &App) -> f32 {
        let (since, intro) = self
            .intro
            .get_or_insert_with(|| (Instant::now(), Glide::at(1. - lift.floor())));
        if intro.level() == 0. && since.elapsed() < HOLD && !cx.reduce_motion() {
            window.request_animation_frame();
            return 0.;
        }
        intro.follow(1., INTRO, window, cx)
    }
}

/// How far everything has come in one frame.
#[derive(Clone, Copy)]
pub(super) struct Moment {
    /// The page the setup is on.
    pub(super) step: Step,
    /// The page before, while its words give way.
    pub(super) left: Option<Step>,
    /// Whether the setup jumped to its page in this frame, so nothing may travel there.
    pub(super) fresh: bool,
    /// Where the surface stands between the pages, as the index of a page.
    pub(super) at: f32,
    /// How far the plateau is stretched over the whole window, where it looks like the app's own page.
    pub(super) stretch: f32,
    lift: f32,
    intro: f32,
    passage: f32,
    /// How blurred a part is as it starts to come.
    haze: Pixels,
}

impl Moment {
    /// The page whose words show, which is the last one until they have faded out.
    pub(super) fn spoken(&self) -> Step {
        self.left
            .filter(|_| self.passage < LEAVING)
            .unwrap_or(self.step)
    }

    /// How near the surface is to `step`, which is 1 on it and 0 on every other page.
    pub(super) fn near(&self, step: Step) -> f32 {
        (1. - (self.at - step.index() as f32).abs()).clamp(0., 1.)
    }

    /// How far the pictures have come in, which is not at all on the first page.
    pub(super) fn seen(&self) -> f32 {
        1. - self.near(Step::Service)
    }

    /// How opaque the words stand while the setup comes over the app.
    pub(super) fn settled(&self) -> f32 {
        part(self.lift, SETTLED, 1.)
    }

    /// Whether the setup is still coming out of its blur.
    pub(super) fn dawning(&self) -> bool {
        self.intro < 1.
    }

    /// Puts `element` where its place in the order of the page has it by now. The first is 0.
    pub(super) fn part(&self, order: usize, element: Div) -> Div {
        if self.spoken() != self.step {
            return element.opacity(1. - part(self.passage, 0., LEAVING));
        }
        let from = LEAVING + STAGGER * order as f32;
        let come = ui::motion::ease_out_cubic(part(self.passage, from, from + COMING));
        element
            .relative()
            .top(RISE * (1. - come))
            .opacity(come)
            .map(|this| hazed(this, self.haze * (1. - come)))
    }

    /// Brings the surface with everything on it but the words out of the intro's blur.
    pub(super) fn surface(&self, element: Div) -> Div {
        let murk = 1. - ui::motion::ease_out_cubic(part(self.intro, 0., CLEARED));
        element
            .opacity(part(self.intro, 0., DAWN))
            .when(murk > 0. && ui::effects(), |this| {
                this.layer_scale(1. + LOOM * murk)
            })
            .map(|this| hazed(this, HAZE * murk))
    }
}

/// Blurs `element` by `haze`, unless blurs are off or it is as good as clear.
fn hazed(element: Div, haze: Pixels) -> Div {
    match haze > px(0.1) && ui::effects() {
        true => element.blur(haze),
        false => element,
    }
}
