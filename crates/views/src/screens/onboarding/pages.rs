//! The pages of the setup: a plateau with the words of the page over a surface in wide, soft steps. The
//! plateau holds the progress, the title, the text and the buttons in the same spots on every page,
//! and the picture of the page stands beside it. A window too narrow for both shows the plateau
//! alone.

use std::time::Instant;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{App, Context, Div, Entity, Pixels, Render, Task, Window, div, px};
use i18n::t;
use ui::ActiveTheme as _;

use super::bar::Bars;
use super::controls::{Controls, acts, button};
use super::features::Features;
use super::frame::Frame;
use super::gallery::Gallery;
use super::joining::Joining;
use super::lines::Lines;
use super::motion::{Moment, Motion};
use super::scenery::terraces;
use super::services::{Services, SignInNotes};
use super::words::{Voice, Words, quiet};
use super::{Flow, Step};

/// How many 120 Hz ticks pass between two frames while only the light drifts.
const IDLE: u32 = 4;
/// How tall the bars of the progress are.
const BAR: Pixels = px(5.);

/// The pages, drawn over the whole window and under its title bar.
pub(super) struct Pages {
    flow: Entity<Flow>,
    motion: Motion,
    gallery: Gallery,
    /// Since when the light drifts, and the wait for its next frame.
    started: Instant,
    tick: Option<Task<()>>,
}

impl Pages {
    pub(super) fn new(flow: Entity<Flow>, cx: &mut Context<Self>) -> Self {
        cx.observe(&flow, |_, _, cx| cx.notify()).detach();
        Self {
            motion: Motion::new(flow.read(cx).step),
            gallery: Gallery::new(),
            flow,
            started: Instant::now(),
            tick: None,
        }
    }

    /// Keeps the light drifting at a slow pace and answers for how many seconds it has.
    fn drift(&mut self, cx: &mut Context<Self>) -> f32 {
        if !ui::motion::animates(cx) {
            return 0.;
        }
        if self.tick.is_none() {
            let timer = crate::shared::animation::next(IDLE, cx);
            self.tick = Some(cx.spawn(async move |this, cx| {
                timer.await;
                this.update(cx, |this, cx| {
                    this.tick = None;
                    cx.notify();
                })
                .ok();
            }));
        }
        self.started.elapsed().as_secs_f32()
    }

    /// The words of `step` under its title.
    fn body(&self, step: Step, frame: Frame, cx: &mut Context<Self>) -> Div {
        let width = frame.inner(step);
        let column = div().flex().flex_col().gap_8();
        match step {
            Step::Service => column.child(Services::new(self.flow.read(cx).service.clone(), frame)),
            Step::Account => column
                .child(Lines::marked(
                    width,
                    [
                        ("icons/users-round.svg", "onboarding-account-friends"),
                        ("icons/monitor-speaker.svg", "onboarding-account-devices"),
                        ("icons/circle-user-round.svg", "onboarding-account-profile"),
                    ],
                ))
                .child(Joining::new(self.flow.clone(), width)),
            Step::Bar => column.child(Bars::new(self.flow.clone(), width)),
            Step::Panels => column
                .items_start()
                .child(Lines::numbered(
                    width,
                    [
                        "onboarding-panels-step-1",
                        "onboarding-panels-step-2",
                        "onboarding-panels-step-3",
                    ],
                ))
                .child(
                    button("onboarding-try", t!("onboarding-panels-try"), cx)
                        .secondary()
                        .on_click(acts(&self.flow, Flow::customize)),
                ),
            Step::Sessions => column.child(Lines::numbered(
                width,
                [
                    "onboarding-sessions-step-1",
                    "onboarding-sessions-step-2",
                    "onboarding-sessions-step-3",
                ],
            )),
            Step::More => {
                let pages = cx.entity();
                column.child(Features::new(self.gallery.feature(), width).on_pick(
                    move |feature, _, cx| {
                        pages.update(cx, |this, cx| {
                            this.gallery.pick(feature);
                            cx.notify();
                        });
                    },
                ))
            }
        }
    }

    /// What stands on the plateau between the progress and the buttons.
    fn page(&self, moment: Moment, frame: Frame, cx: &mut Context<Self>) -> Div {
        let step = moment.spoken();
        let gap = match frame.grand {
            true => px(32.),
            false => px(24.),
        };
        let progress = match self.flow.read(cx).brief {
            true => Pixels::ZERO,
            false => BAR + gap,
        };
        let metrics = cx.theme().metrics;
        // the rows reach past the words, so what scrolls has to be as wide as they are
        let reach = metrics.pad * 2.;
        div()
            .absolute()
            .left(frame.inset() - reach)
            .top(frame.inset() + progress)
            .bottom(frame.inset() + metrics.field + gap * 0.6)
            .w(frame.inner(step) + reach * 2.)
            .flex()
            .flex_col()
            .gap(gap * 0.5)
            .child(
                div()
                    .id("onboarding-page")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(reach)
                    .flex()
                    .flex_col()
                    .gap(gap)
                    .child(moment.part(0, heading(step, frame, cx)))
                    .child(moment.part(1, self.body(step, frame, cx))),
            )
            .when(step == Step::Service, |this| {
                let notes = SignInNotes(self.flow.read(cx).service.clone());
                this.child(moment.part(2, div().px(reach).child(notes)))
            })
    }

    /// The buttons at the foot of the plateau, which only change places when they differ.
    fn controls(&self, moment: Moment, cx: &App) -> Div {
        let step = moment.spoken();
        let buttons = div().child(Controls::new(self.flow.clone(), step, cx));
        let flow = self.flow.read(cx);
        match moment.left {
            Some(left) if Controls::alike(flow, left, moment.step, cx) => buttons,
            _ => moment.part(2, buttons),
        }
    }
}

/// The title of `step` and the sentence under it.
fn heading(step: Step, frame: Frame, cx: &App) -> Div {
    let width = frame.inner(step);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
            div()
                .id("onboarding-title")
                .role(Role::Heading)
                .aria_label(step.title())
                .child(Words::new(step.title(), Voice::Title, width)),
        )
        .child(
            div()
                .text_color(quiet(cx))
                .child(Words::new(step.detail(), Voice::Lead, width)),
        )
}

/// Which page this is, as bars of which the current one is long.
fn progress(moment: Moment, frame: Frame, cx: &App) -> Div {
    let theme = cx.theme();
    let bars = div()
        .id("onboarding-progress")
        .role(Role::ProgressIndicator)
        .aria_label(t!(
            "onboarding-step",
            step = moment.step.index() + 1,
            total = Step::ALL.len()
        ))
        .absolute()
        .left(frame.inset())
        .top(frame.inset())
        .flex()
        .items_center()
        .gap_2()
        .children(Step::ALL.map(|step| {
            let near = moment.near(step);
            div()
                .h(BAR)
                .w(px(14.) + px(26.) * near)
                .rounded_full()
                .bg(theme.foreground.opacity(0.42 + 0.58 * near))
        }));
    // a blurred part shows only what lies inside its own box
    let bars = div().size_full().child(bars);
    match moment.dawning() {
        true => moment.part(0, bars),
        false => bars,
    }
}

impl Render for Pages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let time = self.drift(cx);
        let moment = self.motion.follow(self.flow.read(cx), window, cx);
        let frame = Frame::of(window);
        let plateau = frame.plateau(moment.seen(), moment.stretch);
        let picture = self.gallery.draw(moment, frame, window, cx);
        let brief = self.flow.read(cx).brief;
        div()
            .id("onboarding-terraces")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                moment
                    .surface(div().absolute().inset_0())
                    .child(terraces(plateau, moment, time, cx))
                    .children(picture),
            )
            // a page wider than the plateau is by now stays inside it
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(plateau.right())
                    .h_full()
                    .overflow_hidden()
                    .opacity(moment.settled())
                    .child(self.page(moment, frame, cx))
                    .when(!brief, |this| this.child(progress(moment, frame, cx)))
                    .child(
                        div()
                            .absolute()
                            .left(frame.inset())
                            .bottom(frame.inset())
                            .child(self.controls(moment, cx)),
                    ),
            )
    }
}
