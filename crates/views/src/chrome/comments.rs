//! The Comments panel of the right sidebar: what listeners said about the song playing, newest
//! first, and at its foot the ones left at a moment of the song, popping up as playback passes
//! them the way the provider's own player shows them. `state::Comments` reads them, and this
//! only draws them.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, Pixels, Render, ScrollHandle, SharedString,
    StyleRefinement, Window, div, linear_color_stop, linear_gradient, point, px,
};
use i18n::t;
use music::{Comment, TrackId};
use router::{Destination, Link as _};
use state::{CommentsState, Playback, Sonora};
use ui::{
    ActiveTheme as _, Button, Glowing as _, Scrollbar, Scroller, Skeleton, Text, clock, eyebrow,
    popover_surface, snapped, tabular, vacant,
};

use crate::chrome::{Chrome, jam};

/// How long a comment playback passed stays up.
const LINGER: Duration = Duration::from_secs(5);
/// How long a comment takes to rise into place, and to fade away at the end.
const RISE: Duration = Duration::from_millis(240);
const FADE: Duration = Duration::from_millis(360);
/// How far a comment rises as it comes in.
const LIFT: Pixels = px(10.);
/// How many comments stay up at once. A newer one sends the oldest away.
const SHOWN: usize = 3;
/// How often playback is checked for the comments it passed.
const BEAT: Duration = Duration::from_millis(150);
/// A move further than this between two checks is a seek, which passes no comment.
const JUMP: Duration = Duration::from_millis(1500);
/// How many rows from the end of the list the next page is asked for.
const AHEAD: f32 = 12.;
/// How many rows stand in for the comments while the first page loads.
const PLACES: usize = 6;
/// How many lines of a comment that pops up show.
const POP_LINES: usize = 3;

/// The panel: its title, the comments, and the ones playback passed popping up at its foot.
pub(crate) struct Comments {
    list: Entity<CommentList>,
    pops: Entity<Pops>,
}

impl Comments {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let thread = Sonora::global(cx).comments.clone();
        cx.observe(&thread, |_, _, cx| cx.notify()).detach();
        Self {
            list: cx.new(CommentList::new),
            pops: cx.new(Pops::new),
        }
    }
}

impl Render for Comments {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let thread = Sonora::global(cx).comments.read(cx);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .h(snapped(theme.metrics.header, window))
            // The title starts where the queue's section labels do.
            .pl_4()
            .pr_2()
            .child(eyebrow(t!("comments-title"), cx));
        let root = div()
            .id("comments")
            .role(Role::Complementary)
            .aria_label(t!("comments-title"))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(header);

        let empty = match thread.state() {
            CommentsState::Idle => Some(t!("comments-nothing")),
            CommentsState::Unsupported => Some(t!("comments-unsupported")),
            CommentsState::Failed(_) => Some(t!("comments-failed")),
            CommentsState::Ready if thread.comments().is_empty() => Some(t!("comments-empty")),
            CommentsState::Loading | CommentsState::Ready => None,
        };
        if let Some(empty) = empty {
            return root.child(
                vacant(empty.clone(), cx)
                    .id("comments-empty")
                    .role(Role::Label)
                    .aria_value(empty)
                    .flex_1(),
            );
        }
        if *thread.state() == CommentsState::Loading {
            return root.child(places(cx));
        }

        root.child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    self.list
                        .clone()
                        .cached(StyleRefinement::default().size_full()),
                )
                .child(self.pops.clone()),
        )
    }
}

/// The comments, newest first. It asks for the next page as the listener nears its end.
struct CommentList {
    scrollbar: Entity<Scrollbar>,
    playback: Entity<Playback>,
    /// The song the list shows, so a new one starts at the top.
    track: Option<TrackId>,
}

impl CommentList {
    fn new(cx: &mut Context<Self>) -> Self {
        let me = cx.entity_id();
        let thread = Sonora::global(cx).comments.clone();
        cx.observe(&thread, |this: &mut Self, thread, cx| {
            let track = thread.read(cx).track().cloned();
            if track != this.track {
                this.track = track;
                this.scrollbar
                    .read(cx)
                    .scroll()
                    .set_offset(point(Pixels::ZERO, Pixels::ZERO));
            }
            cx.notify();
        })
        .detach();
        Self {
            scrollbar: cx.new(|_| Scrollbar::new(ScrollHandle::new()).watching(me)),
            playback: Sonora::global(cx).playback.clone(),
            track: thread.read(cx).track().cloned(),
        }
    }

    /// Asks for the next page once the listener scrolled within `AHEAD` rows of the end.
    fn read_ahead(&self, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let scroll = self.scrollbar.read(cx).scroll();
        let reach = scroll.max_offset().y;
        let left = reach + scroll.offset().y;
        if reach <= Pixels::ZERO || left > theme.metrics.row * AHEAD {
            return;
        }
        let thread = Sonora::global(cx).comments.clone();
        if !thread.read(cx).has_more() {
            return;
        }
        cx.defer(move |cx| thread.update(cx, |thread, cx| thread.more(cx)));
    }
}

impl Render for CommentList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.read_ahead(cx);
        let theme = *cx.theme();
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        // a commenter's page opens where the provider keeps one for every account
        let pages = thread.track().is_some_and(|track| {
            sonora
                .session
                .read(cx)
                .capabilities_of(state::Shelf::of_track(track))
                .profiles
        });
        let comments = thread.comments();
        let count = comments.len();
        let more = thread.has_more();
        let rows = comments
            .iter()
            .enumerate()
            .map(|(index, comment)| self.row(comment, index, count, pages, cx))
            .collect::<Vec<_>>();

        Scroller::new("comments-scroll", &self.scrollbar)
            .size_full()
            .bottom_inset(Chrome::bottom(cx))
            .child(
                div()
                    .id("comments-list")
                    .role(Role::List)
                    .aria_label(t!("comments-title"))
                    .flex()
                    .flex_col()
                    .px_2()
                    .pb_2()
                    .children(rows)
                    .when(more, |this| {
                        this.child(
                            div()
                                .flex()
                                .justify_center()
                                .py_2()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .child(t!("comments-loading")),
                        )
                    }),
            )
    }
}

impl CommentList {
    /// One comment: the face and name of whoever wrote it, the moment of the song it was left
    /// at, which plays the song from there, when it was written, and what it says.
    fn row(
        &self,
        comment: &Comment,
        index: usize,
        count: usize,
        pages: bool,
        cx: &App,
    ) -> AnyElement {
        let theme = *cx.theme();
        let name = SharedString::from(comment.author.name.clone());
        let label = match comment.at.map(clock) {
            Some(time) => t!(
                "comments-row-at",
                name = name.as_str(),
                time = time.as_ref(),
                text = comment.body.as_str()
            ),
            None => t!(
                "comments-row",
                name = name.as_str(),
                text = comment.body.as_str()
            ),
        };
        let written = age(comment.posted);
        let author = div()
            .id(("comment-author", index))
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .child(name.clone())
            .when(pages && !comment.author.id.is_empty(), |this| {
                this.role(Role::Link)
                    .aria_label(name.clone())
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .link(Destination::User(comment.author.id.clone().into()))
            });
        let moment = comment.at.map(|at| {
            let playback = self.playback.clone();
            let time = clock(at);
            // reads as the time beside the name, set like the player's clock, and only shows
            // it is a button under the pointer
            Button::new(("comment-at", index))
                .ghost()
                .small()
                .tint(theme.muted_foreground)
                .name(t!("comments-play-from", time = time.as_ref()))
                .label(time)
                .h_auto()
                .px_1()
                .py_0()
                .text_size(theme.text(Text::Small))
                .font_features(tabular())
                .on_click(move |_, _, cx| {
                    playback.update(cx, |playback, cx| playback.seek(at, cx));
                })
        });

        div()
            .id(SharedString::from(format!("comment-{}", comment.id)))
            .role(Role::ListItem)
            .aria_label(label)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .flex()
            .gap_3()
            .px_2()
            .py_2()
            .rounded(theme.radius)
            .child(div().flex_none().pt_0p5().child(jam::adder_face(
                &comment.author,
                theme.metrics.control_small,
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .min_w_0()
                            .text_size(theme.text(Text::Small))
                            .child(author)
                            .children(moment),
                    )
                    .child(
                        div()
                            .text_size(theme.text(Text::Label))
                            .text_color(theme.foreground)
                            .child(comment.body.clone()),
                    )
                    .when(!written.is_empty(), |this| {
                        this.child(
                            div()
                                .pt_0p5()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .child(written),
                        )
                    }),
            )
            .glowed(theme.secondary_hover)
            .into_any_element()
    }
}

/// A comment playback passed, up at the foot of the panel for a while.
struct Pop {
    comment: Comment,
    /// When it came up.
    born: Instant,
    /// When it is gone. A newer comment that sends it away brings this forward.
    ends: Instant,
    /// Tells apart two pops of the same comment, as when the listener plays a part again.
    key: usize,
}

/// The comments playback passed, popping up at the foot of the panel.
struct Pops {
    pops: Vec<Pop>,
    /// The song and the position the last check saw.
    track: Option<TrackId>,
    last: Duration,
    /// The key the next pop takes.
    next: usize,
    _beat: gpui::Task<()>,
}

impl Pops {
    fn new(cx: &mut Context<Self>) -> Self {
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                if this.update(cx, |this, cx| this.check(cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            pops: Vec::new(),
            track: None,
            last: Duration::ZERO,
            next: 0,
            _beat: beat,
        }
    }

    /// Puts up the timed comments playback passed since the last check, and lets the ones
    /// that have been up long enough go.
    fn check(&mut self, cx: &mut Context<Self>) {
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        if !thread.wanted() || *thread.state() != CommentsState::Ready {
            self.track = None;
            if !self.pops.is_empty() {
                self.pops.clear();
                cx.notify();
            }
            return;
        }
        let position = sonora.playback.read(cx).live_position();
        let track = thread.track().cloned();
        if track != self.track {
            self.track = track;
            self.last = position;
            self.pops.clear();
            cx.notify();
            return;
        }
        // a step back, or one far ahead, is a seek and passes nothing
        let passed: Vec<Comment> = match position.checked_sub(self.last) {
            Some(step) if !step.is_zero() && step <= JUMP => {
                let timed = thread.timed();
                let at = |comment: &Comment| comment.at.unwrap_or_default();
                let from = timed.partition_point(|comment| at(comment) <= self.last);
                let to = timed.partition_point(|comment| at(comment) <= position);
                // a crowd at one moment shows only its last few
                let passed = &timed[from..to];
                passed[passed.len().saturating_sub(SHOWN)..].to_vec()
            }
            _ => Vec::new(),
        };
        self.last = position;

        let now = Instant::now();
        let mut changed = !passed.is_empty();
        for comment in passed {
            self.pops.push(Pop {
                comment,
                born: now,
                ends: now + LINGER,
                key: self.next,
            });
            self.next += 1;
        }

        // past the few that stay up, one more may fade away; any older one goes at once
        let crowd = self.pops.len().saturating_sub(SHOWN);
        if crowd > 1 {
            self.pops.drain(..crowd - 1);
            changed = true;
        }
        if let Some(pop) = self.pops.first_mut().filter(|_| crowd > 0)
            && pop.ends > now + FADE
        {
            pop.ends = now + FADE;
            changed = true;
        }
        let before = self.pops.len();
        self.pops.retain(|pop| pop.ends > now);
        changed |= self.pops.len() != before;
        // one starting to fade needs the frames that fade it
        changed |= self.pops.iter().any(|pop| pop.ends <= now + FADE);
        if changed {
            cx.notify();
        }
    }
}

impl Render for Pops {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let still = cx.reduce_motion();
        let now = Instant::now();
        let mut moving = false;
        // the backdrop is as strong as the clearest comment on it
        let mut shown: f32 = 0.;
        let cards = self
            .pops
            .iter()
            .map(|pop| {
                let risen = (now.saturating_duration_since(pop.born).as_secs_f32()
                    / RISE.as_secs_f32())
                .min(1.);
                let left = (pop.ends.saturating_duration_since(now).as_secs_f32()
                    / FADE.as_secs_f32())
                .min(1.);
                moving |= risen < 1. || left < 1.;
                let eased = 1. - (1. - risen).powi(3);
                let (opacity, lift) = match still {
                    true => (left, Pixels::ZERO),
                    false => (eased.min(left), LIFT * (1. - eased)),
                };
                shown = shown.max(opacity);
                card(&pop.comment, pop.key, cx)
                    .relative()
                    .top(lift)
                    .opacity(opacity)
            })
            .collect::<Vec<_>>();
        if moving {
            window.request_animation_frame();
        }
        if cards.is_empty() {
            return div().into_any_element();
        }

        // the list fades out under the comments, so none of its lines show between them
        let ground = theme.sidebar;
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .opacity(shown)
            .child(div().h(theme.metrics.row).bg(linear_gradient(
                180.,
                linear_color_stop(ground.opacity(0.), 0.),
                linear_color_stop(ground, 1.),
            )))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px(theme.metrics.pad)
                    .pb(Chrome::bottom(cx) + theme.metrics.pad)
                    .bg(ground)
                    .children(cards),
            )
            .into_any_element()
    }
}

/// A comment as it pops up: the face and name of whoever wrote it, the moment it was left at,
/// and the start of what it says.
fn card(comment: &Comment, key: usize, cx: &App) -> gpui::Stateful<gpui::Div> {
    let theme = cx.theme();
    let time = clock(comment.at.unwrap_or_default());
    let label = t!(
        "comments-row-at",
        name = comment.author.name.as_str(),
        time = time.as_ref(),
        text = comment.body.as_str()
    );
    popover_surface(div(), cx)
        .id(("comment-pop", key))
        .role(Role::Note)
        .aria_label(label)
        .flex()
        .gap_2()
        .p_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .shadow_lg()
        .child(div().flex_none().child(jam::adder_face(
            &comment.author,
            theme.metrics.control_small,
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .text_size(theme.text(Text::Small))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(comment.author.name.clone()),
                        )
                        .children(comment.at.map(|at| {
                            div()
                                .flex_none()
                                .font_features(tabular())
                                .text_color(theme.muted_foreground)
                                .child(clock(at))
                        })),
                )
                .child(
                    div()
                        .text_size(theme.text(Text::Label))
                        .line_clamp(POP_LINES)
                        .child(comment.body.clone()),
                ),
        )
}

/// Rows of placeholders where the comments go, while the first page loads.
fn places(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .gap_4()
        .px_4()
        .pt_2()
        .children((0..PLACES).map(|index| {
            div()
                .flex()
                .gap_3()
                .child(
                    Skeleton::new()
                        .circle()
                        .flex_none()
                        .size(theme.metrics.control_small),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap_2()
                        .child(Skeleton::new().h(theme.text(Text::Small)).w_1_3())
                        .child(
                            Skeleton::new()
                                .h(theme.text(Text::Label))
                                .w(match index % 3 {
                                    0 => gpui::relative(0.9),
                                    1 => gpui::relative(0.7),
                                    _ => gpui::relative(0.8),
                                }),
                        ),
                )
        }))
}

/// How long ago a comment was written, the way comment lists put it. A provider that only tells
/// the age roughly is shown no more precisely than it told it.
fn age(posted: Option<i64>) -> SharedString {
    let Some(posted) = posted else {
        return SharedString::default();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_secs());
    let minutes = (i64::try_from(now).unwrap_or(i64::MAX) - posted).max(0) / 60;
    let (hours, days) = (minutes / 60, minutes / (60 * 24));
    match () {
        _ if minutes == 0 => t!("date-just-now"),
        _ if hours == 0 => t!("comments-age-minutes", count = minutes),
        _ if days == 0 => t!("comments-age-hours", count = hours),
        _ if days < 7 => t!("comments-age-days", count = days),
        _ if days < 30 => t!("comments-age-weeks", count = days / 7),
        _ if days < 365 => t!("comments-age-months", count = days / 30),
        _ => t!("comments-age-years", count = days / 365),
    }
}
