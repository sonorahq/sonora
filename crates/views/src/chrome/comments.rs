//! The Comments panel of the right sidebar: what listeners said about the song playing, or one
//! whose page asked for them, newest first, and at its foot the ones left at a moment of the song
//! playing, popping up as playback passes them the way the provider's own player shows them.
//! `state::Comments` reads them, and this only draws them.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, Context, Corners, Entity, EventEmitter, Focusable as _, FontWeight,
    Hsla, ListAlignment, ListOffset, ListState, Pixels, Render, SharedString, SpringConfig,
    StyleRefinement, StyledText, Window, canvas, div, list, px, svg,
};
use i18n::t;
use music::{Comment, TrackId};
use router::{Destination, Link as _};
use state::{CommentsState, Playback, PlaybackState, Shelf, Sonora};
use ui::{
    ActiveTheme as _, Button, ClippedText, Dismiss, FORM_CONTEXT, FocusAfterFrame as _, Glass as _,
    Glowing as _, Input, Label, Perch, Scrollbar, Scroller, Skeleton, Smooth as _, Sprung, Submit,
    Text, Tipped as _, clock, ease_out_cubic, snapped, tabular,
};

use crate::chrome::{Chrome, PlayerBar, foot_fade, jam};
use crate::shared::account::account_page;
use crate::shared::confirm::{Confirm, Kind};
use crate::shared::likers::liked_by;
use crate::shared::text::short;

/// How long a comment playback passed stays up.
const LINGER: Duration = Duration::from_secs(5);
/// How long a comment takes to rise into place, and to fade away at the end.
const RISE: Duration = Duration::from_millis(280);
const FADE: Duration = Duration::from_millis(360);
/// How far below its place a comment comes in from.
const LIFT: Pixels = px(10.);
/// How long the comments stay up once the pointer leaves them.
const HELD: Duration = Duration::from_millis(1500);
/// How long a comment a pop brought into view stays lit, and how long it then takes to dim.
const LIT: Duration = Duration::from_millis(1000);
const DIM: Duration = Duration::from_millis(900);
/// How many comments stay up at once. A newer one sends the oldest away.
const SHOWN: usize = 3;
/// How much of the panel's height the comments that pop up may stand in, from its foot or from
/// the top of an island or bar that runs under it. One that would stand higher is not shown.
const REACH: f32 = 1. / 3.;
/// How often playback is checked for the comments it passed.
const BEAT: Duration = Duration::from_millis(150);
/// How often the moment at the field's end is brought in line with playback.
const MOMENT_BEAT: Duration = Duration::from_millis(250);
/// A move further than this between two checks is a seek, which passes no comment.
const JUMP: Duration = Duration::from_millis(1500);
/// How long a seek to a comment's moment may take to land before the pops stop waiting on it.
const LANDING: Duration = Duration::from_secs(2);
/// How much of the song a run of timed comments takes in from its first, so a dense stretch
/// does not flicker. What is up changes at most once a run, and only a run's first few come up.
const RUN: Duration = Duration::from_secs(2);
/// How many comments from the end of the list the next page is asked for.
const AHEAD: usize = 20;
/// How far past the list's edges comments are laid out unseen, so a scroll finds them ready.
const OVERDRAW: Pixels = px(400.);
/// How many rows stand in for the comments while the first page loads.
const PLACES: usize = 6;
/// How many lines of a comment that pops up show.
const POP_LINES: usize = 2;
/// How many lines of a comment in the list show until the listener asks for the rest.
const FOLD: usize = 4;
/// How big a reply's face is beside a comment's.
const REPLY_FACE: f32 = 0.75;
/// How thick the short rule before a thread's line is.
const RULE: Pixels = px(1.);
/// How big the face of an artist who liked a comment is beside the small text, and the heart on
/// it beside the face.
const HEARTED_FACE: f32 = 1.4;
const HEARTED_HEART: f32 = 0.6;
/// How much of the dot under the heart the heart fills.
const HEARTED_INK: f32 = 0.75;
/// The group a comment's row is, so what sits on it can follow it under the pointer.
const ROW: &str = "comment-row";
/// How the field glides up over an island that comes under the panel, and back down once it goes,
/// and how close it has to come to its place to count as there, in pixels.
const FOOT: SpringConfig = ui::spring(0.22, 0.);
const FOOT_REST: f32 = 0.5;

/// The panel: its title, the field the listener writes in, the comments, and the ones playback
/// passed popping up at its foot.
pub(crate) struct Comments {
    list: Entity<CommentList>,
    pops: Entity<Pops>,
    field: Entity<Input>,
    /// The comment the field answers, while the listener replies to one.
    replying: Option<Comment>,
    /// How many comments had been written when the field last emptied, so a new one empties it.
    posted: usize,
    /// Whether the field takes the focus on the next frame, after Reply was pressed.
    focusing: bool,
    /// How far above the panel's foot the field stands, on its way to where it rests.
    foot: Option<Sprung>,
    /// How tall the field and what stands over it were in the last frame.
    composed: Rc<Cell<Pixels>>,
    /// The song the comments are of, so a reply in progress goes with the song it answers.
    track: Option<TrackId>,
    /// Brings the moment at the field's end in line with playback, held only while it moves.
    moment: Option<gpui::Task<()>>,
}

/// What the list asks of the panel around it.
enum ListEvent {
    /// The listener pressed Reply on this comment.
    Reply(Comment),
    /// The listener played the song from the moment of this comment.
    Played(Comment),
}

/// What the pops ask of the panel around them.
enum PopEvent {
    /// The listener pressed the pop of this comment, to find it in the list.
    Reveal(String),
}

impl Comments {
    pub(crate) fn new(cx: &mut Context<Self>) -> Self {
        let thread = Sonora::global(cx).comments.clone();
        cx.observe(&thread, |this: &mut Self, thread, cx| {
            let thread = thread.read(cx);
            // a comment that went through empties the field, and a new song drops the reply
            let posted = thread.posted();
            let track = thread.track().cloned();
            // a reply goes with the song and the comment it answers, and its draft goes with it
            let gone = this
                .replying
                .as_ref()
                .is_some_and(|comment| !thread.holds(&comment.id));
            if posted != this.posted {
                this.posted = posted;
                this.replying = None;
                this.field.update(cx, |field, cx| {
                    field.set_text("", cx);
                    field.set_hint("comments-write-hint", cx);
                });
            }
            if track != this.track {
                this.track = track;
                if this.replying.is_some() {
                    this.drop_reply(cx);
                }
            } else if gone {
                this.drop_reply(cx);
            }
            this.show_moment(cx);
            cx.notify();
        })
        .detach();
        // the field says where a comment written now lands, which moves as the song plays
        let playback = Sonora::global(cx).playback.clone();
        cx.observe(&playback, |this, _, cx| this.show_moment(cx))
            .detach();
        let list = cx.new(CommentList::new);
        cx.subscribe(&list, |this, _, event: &ListEvent, cx| match event {
            // the comment pops up as if playback had just passed it
            ListEvent::Played(comment) => this
                .pops
                .update(cx, |pops, cx| pops.show(comment.clone(), cx)),
            ListEvent::Reply(comment) => {
                this.replying = Some(comment.clone());
                this.show_moment(cx);
                this.focusing = true;
                this.field
                    .update(cx, |field, cx| field.set_hint("comments-reply-hint", cx));
                cx.notify();
            }
        })
        .detach();
        let pops = cx.new(Pops::new);
        cx.subscribe(&pops, |this, _, event: &PopEvent, cx| match event {
            PopEvent::Reveal(comment) => this
                .list
                .update(cx, |list, cx| list.reveal(comment.clone(), cx)),
        })
        .detach();
        // the field floats over the list as frosted glass, the way the settings search does
        let field = cx.new(|cx| Input::new("comments-write-hint", cx).blurred());
        cx.observe(&field, |this: &mut Self, _, cx| {
            // the moment shows as soon as something is written, and goes with it
            this.show_moment(cx);
            cx.notify();
        })
        .detach();
        // the field rises over an island that comes under the panel
        let chrome = Chrome::entity(cx);
        cx.observe(&chrome, |_, _, cx| cx.notify()).detach();
        // the song's likes and reposts in the title take in the listener's own as they change
        let library = Sonora::global(cx).library.clone();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        let reposts = Sonora::global(cx).reposts.clone();
        cx.observe(&reposts, |_, _, cx| cx.notify()).detach();
        Self {
            list,
            pops,
            field,
            replying: None,
            posted: thread.read(cx).posted(),
            focusing: false,
            foot: None,
            composed: Rc::new(Cell::new(cx.theme().metrics.control)),
            track: thread.read(cx).track().cloned(),
            moment: None,
        }
    }

    /// Shows at the field's end the moment a comment written now lands at, once there is
    /// something written: the moment playing, or the one of the comment a reply answers, which
    /// the reply goes to. While the moment moves with the song it is brought up to date every
    /// `MOMENT_BEAT`.
    fn show_moment(&mut self, cx: &mut Context<Self>) {
        let written = !self.field.read(cx).text().trim().is_empty();
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        let playback = sonora.playback.read(cx);
        // one on a song that does not play lands at its start
        let (at, moving) = match self.replying.as_ref().and_then(|comment| comment.at) {
            Some(at) => (at, false),
            None if thread.of_playing() => (
                playback.live_position(),
                thread.wanted() && *playback.state() == PlaybackState::Playing,
            ),
            None => (Duration::ZERO, false),
        };
        let moment = written.then(|| clock(at));
        self.field
            .update(cx, |field, cx| field.set_trailing(moment, cx));
        self.moment = (written && moving).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(MOMENT_BEAT).await;
                this.update(cx, |this, cx| this.show_moment(cx)).ok();
            })
        });
    }

    /// Where the field rests above the panel's foot: as far in from it as from the panel's
    /// sides, so it sits evenly in the window's corner, and as far again above an island or a
    /// translucent bar that runs under the panel.
    fn rest(window: &Window, cx: &App) -> Pixels {
        // the sides are the list's own inset, which the field keeps to line up with it
        let inset = window.rem_size() * 0.5;
        let under = Chrome::sidebar_bottom(cx);
        match (under > Pixels::ZERO, PlayerBar::floating(window, cx)) {
            (false, _) => inset,
            // the bar's height counts the clear space over the pill too
            (true, true) => under - PlayerBar::clear(cx) + inset,
            (true, false) => under + inset,
        }
    }

    /// The panel's title, and beside it how many comments the song has where its provider says.
    fn title(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let count = Sonora::global(cx).comments.read(cx).comment_count();
        div()
            .flex()
            .items_center()
            .gap_1p5()
            .min_w_0()
            .child(Label::new(t!("comments-title")).eyebrow())
            .children(count.map(|count| {
                div()
                    .id("comments-count")
                    .role(Role::Label)
                    .aria_label(t!("comments-count", count = count))
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(short(count))
            }))
    }

    /// How many listeners liked the song, as the heart that likes it, filled while the listener
    /// does. It shows only where the provider counts the song's likes.
    fn song_likes(&self, cx: &App) -> Option<AnyElement> {
        let theme = *cx.theme();
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        let likes = thread.likes(cx)?;
        let song = thread.song(cx)?;
        let library = sonora.library.clone();
        let liked = song
            .id
            .as_ref()
            .is_some_and(|id| library.read(cx).saved(id));
        let button = Button::new("comments-song-like")
            .icon(match liked {
                true => "icons/heart-filled.svg",
                false => "icons/heart.svg",
            })
            .label(short(likes))
            .name(t!("comments-likes", count = likes))
            .tooltip(match liked {
                true => "menu-remove-from-library",
                false => "menu-add-to-library",
            })
            .on_click(move |_, _, cx| {
                library.update(cx, |library, cx| library.toggle(song.clone(), cx));
            });
        Some(
            inline(button, cx)
                .when(liked, |this| this.tint(theme.primary))
                .into_any_element(),
        )
    }

    /// How many listeners reposted the song, as the button that reposts it where the listener
    /// can, lit while they have.
    fn song_reposts(&self, cx: &App) -> Option<AnyElement> {
        let theme = *cx.theme();
        let thread = Sonora::global(cx).comments.read(cx);
        let reposts = thread.reposts(cx)?;
        let reposted = thread.reposted(cx);
        let button = Button::new("comments-song-repost")
            .icon("icons/repost.svg")
            .label(short(reposts))
            .name(t!("comments-reposts", count = reposts))
            .tooltip(match reposted {
                true => "comments-unrepost",
                false => "comments-repost",
            })
            .disabled(!thread.can_repost(cx))
            .on_click(|_, _, cx| {
                let thread = Sonora::global(cx).comments.clone();
                thread.update(cx, |thread, cx| thread.repost(cx));
            });
        Some(
            inline(button, cx)
                .when(reposted, |this| this.tint(theme.primary))
                .into_any_element(),
        )
    }

    /// Sends what the field holds, as a reply when the listener is replying.
    fn send(&mut self, cx: &mut Context<Self>) {
        let body = self.field.read(cx).text().to_owned();
        let reply_to = self.replying.clone();
        Sonora::global(cx)
            .comments
            .clone()
            .update(cx, |thread, cx| thread.post(&body, reply_to.as_ref(), cx));
    }

    /// Gives up a reply whose song or comment went away, along with what was written for it,
    /// which would otherwise go out as a comment of its own.
    fn drop_reply(&mut self, cx: &mut Context<Self>) {
        self.field.update(cx, |field, cx| field.set_text("", cx));
        self.cancel_reply(cx);
    }

    fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        self.replying = None;
        self.show_moment(cx);
        self.field
            .update(cx, |field, cx| field.set_hint("comments-write-hint", cx));
        cx.notify();
    }

    /// The field the listener writes in, and above it who they answer while they reply.
    fn composer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focusing) {
            let field = self.field.read(cx).focus_handle(cx);
            field.focus_after_frame(window, cx);
        }
        let theme = *cx.theme();
        let thread = Sonora::global(cx).comments.read(cx);
        let (posting, refused) = (thread.posting(), thread.refused().is_some());
        let written = !self.field.read(cx).text().trim().is_empty();
        let replying = self.replying.as_ref().map(|comment| {
            let name = comment.author.name.as_str();
            // frosted as the field is, so it reads over the list blurring away under it, and as
            // wide as what it says
            div()
                .popover_surface(cx)
                .flex()
                .items_center()
                .gap_1()
                .self_start()
                .max_w_full()
                .min_w_0()
                .pl_2()
                .smooth(theme.radius)
                .border_1()
                .border_color(theme.border)
                .shadow_sm()
                .text_size(theme.text(Text::Small))
                .text_color(theme.muted_foreground)
                .child(div().min_w_0().child(ClippedText::new(
                    "replying",
                    t!("comments-replying", name = name),
                )))
                .child(
                    Button::new("comments-reply-cancel")
                        .ghost()
                        .small()
                        .icon("icons/x.svg")
                        .tooltip("comments-reply-cancel")
                        .on_click(cx.listener(|this, _, _, cx| this.cancel_reply(cx))),
                )
        });

        div()
            .key_context(FORM_CONTEXT)
            .on_action(cx.listener(|this, _: &Submit, _, cx| {
                cx.stop_propagation();
                this.send(cx);
            }))
            .on_action(cx.listener(|this, _: &Dismiss, _, cx| {
                if this.replying.is_some() {
                    cx.stop_propagation();
                    this.cancel_reply(cx);
                }
            }))
            .flex()
            .flex_col()
            .gap_1()
            .children(replying)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.field.clone()))
                    // the button only comes once there is something to send
                    .when(written, |this| {
                        this.child(
                            Button::new("comments-send")
                                .ghost()
                                .small()
                                .icon("icons/send.svg")
                                .tooltip("comments-send")
                                .disabled(posting)
                                .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                        )
                    }),
            )
            .when(refused, |this| {
                this.child(
                    div()
                        .id("comments-refused")
                        .role(Role::Alert)
                        .aria_label(t!("comments-post-failed"))
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.danger)
                        .child(t!("comments-post-failed")),
                )
            })
    }
}

impl gpui::EventEmitter<ListEvent> for CommentList {}

impl Render for Comments {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *cx.theme();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(snapped(theme.metrics.header, window))
            // The title starts where the queue's section labels do.
            .pl_4()
            .pr_2()
            .child(self.title(cx))
            .child(div().flex_1())
            .children(self.song_likes(cx))
            .children(self.song_reposts(cx));
        // a song other than the one playing, asked for from its page, says whose comments these
        // are
        let subject = {
            let thread = Sonora::global(cx).comments.read(cx);
            match thread.of_playing() {
                true => None,
                false => thread.song(cx).and_then(|song| subject(&song, cx)),
            }
        };
        let likers = {
            let thread = Sonora::global(cx).comments.read(cx);
            thread.track().and_then(|track| {
                liked_by(
                    "comments-likers",
                    thread.likers(),
                    Shelf::of_track(track),
                    theme.sidebar,
                    cx,
                )
            })
        };
        let root = div()
            .id("comments")
            .role(Role::Complementary)
            .aria_label(t!("comments-title"))
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .child(header)
            .children(subject)
            // who around the listener liked the song, under the title as the counts beside it
            .children(likers.map(|line| div().flex_none().pl_4().pr_2().pb_2().child(line)));

        let thread = Sonora::global(cx).comments.read(cx);
        let state = thread.state().clone();
        let empty = thread.comments().is_empty();
        let writable = state == CommentsState::Ready && thread.can_write(cx);
        // where whoever uploaded the song turned its comments off, the panel says so in place
        // of the field, or of the list when there is nothing in it
        let closed = state == CommentsState::Ready && thread.closed();
        let footed = writable || (closed && !empty);
        let vacancy = match state {
            CommentsState::Idle => Some(t!("comments-nothing")),
            CommentsState::Unsupported => Some(t!("comments-unsupported")),
            CommentsState::Failed(_) => Some(t!("comments-failed")),
            CommentsState::Ready if empty && closed => Some(t!("comments-closed")),
            CommentsState::Ready if empty => Some(t!("comments-empty")),
            CommentsState::Loading | CommentsState::Ready => None,
        };
        let content = match (vacancy, &state) {
            (Some(vacancy), _) => Label::new(vacancy)
                .vacant()
                .spoken("comments-empty")
                .flex_1()
                .into_any_element(),
            (None, CommentsState::Loading) => div()
                .flex_1()
                .min_h_0()
                .child(places(cx))
                .into_any_element(),
            (None, _) => self
                .list
                .clone()
                .cached(StyleRefinement::default().size_full())
                .into_any_element(),
        };

        // The field floats over the list at the panel's foot, gliding up over an island that
        // comes under the panel. The stretch it floats in, or a bar that runs under the panel
        // where nobody writes, is where the list blurs away and what it scrolls clear of.
        let pad = theme.metrics.pad;
        let rest = Self::rest(window, cx);
        let foot = match footed {
            true => {
                let target = rest / px(1.);
                let spring = self.foot.get_or_insert_with(|| Sprung::at(target));
                px(spring.follow(target, FOOT, FOOT_REST, window, cx))
            }
            false => {
                self.foot = None;
                Pixels::ZERO
            }
        };
        let composed = self.composed.get();
        let under = Chrome::sidebar_bottom(cx);
        let (zone, settled) = match footed {
            true => (foot + composed + pad, rest + composed + pad),
            false => (under, under),
        };
        let floating = self.pops.update(cx, |pops, cx| {
            pops.zone = zone;
            pops.below = match footed {
                true => zone,
                false => zone + pad,
            };
            pops.floating(Instant::now(), cx.reduce_motion())
        });
        self.list
            .update(cx, |list, cx| list.set_foot(settled, floating, cx));
        let composer = footed.then(|| {
            let measured = self.composed.clone();
            let me = cx.entity().downgrade();
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(foot)
                // inset as the list insets its comments, so the field lines up with them
                .px_2()
                .on_children_prepainted(move |bounds, window, _| {
                    let Some(height) = bounds.first().map(|it| it.size.height) else {
                        return;
                    };
                    if measured.replace(height) == height {
                        return;
                    }
                    let me = me.clone();
                    window.on_next_frame(move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                })
                .child(match writable {
                    true => self.composer(window, cx).into_any_element(),
                    // drawn as the field would be, frosted the same way, with nothing to write in
                    false => div()
                        .popover_surface(cx)
                        .id("comments-closed")
                        .role(Role::Label)
                        .aria_label(t!("comments-closed"))
                        .flex()
                        .items_center()
                        .h(theme.metrics.control)
                        .px_3()
                        .smooth(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .shadow_sm()
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.muted_foreground)
                        .child(t!("comments-closed"))
                        .into_any_element(),
                })
        });
        let body = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(content)
            // the blur at the foot and the comments playback passes, under the field
            .child(self.pops.clone())
            .children(composer);
        root.child(body)
    }
}

/// The comments in the order the provider ranks them, each with its replies under it. Only
/// the comments in sight are drawn, and the list asks for the next page as the listener nears
/// its end.
struct CommentList {
    scrollbar: Entity<Scrollbar>,
    playback: Entity<Playback>,
    /// The rows: one for each comment with its replies, then the foot of the list.
    rows: ListState,
    /// The song the list shows, so a new one starts at the top.
    track: Option<TrackId>,
    /// The comments the rows hold, by id, so only what changed is laid out again.
    ids: Vec<String>,
    /// The comment to scroll into view on the next frame.
    revealing: Option<String>,
    /// The comment a pop brought into view, lit for a moment from when it was asked for.
    lit: Option<(String, Instant)>,
    /// How far the list scrolls on past its last comment, clear of what floats at the foot.
    inset: Pixels,
    /// How tall what floats at the foot stands right now, which the comments fade out under.
    under: Pixels,
    /// The comments the listener opened in full, by id.
    unfolded: HashSet<String>,
    /// The comments that ran past `FOLD` lines when they were last laid out folded, by id, which
    /// offer to show the rest. Their text tells as it is laid out.
    long: Rc<RefCell<HashSet<String>>>,
}

/// What a row may offer, the same for every row of the song.
#[derive(Clone, Copy)]
struct Offers {
    /// The shelf whose provider the commenters are on, which may keep a page for each.
    shelf: Shelf,
    likes: bool,
    replies: bool,
    /// Whether a comment's moment plays the song from there, which only the song playing does.
    plays: bool,
}

impl CommentList {
    fn new(cx: &mut Context<Self>) -> Self {
        let me = cx.entity_id();
        let thread = Sonora::global(cx).comments.clone();
        cx.observe(&thread, |this: &mut Self, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        // the foot of the list is a row of its own, so it scrolls clear of what floats there
        let rows = ListState::new(1, ListAlignment::Top, OVERDRAW);
        let mut list = Self {
            scrollbar: cx.new(|_| Scrollbar::list(rows.clone()).watching(me)),
            playback: Sonora::global(cx).playback.clone(),
            rows,
            track: None,
            ids: Vec::new(),
            revealing: None,
            lit: None,
            inset: Pixels::ZERO,
            under: Pixels::ZERO,
            unfolded: HashSet::new(),
            long: Rc::default(),
        };
        list.sync(cx);
        list
    }

    /// Brings the rows in line with the comments read: a new song starts over at the top, and
    /// otherwise only the rows that changed are laid out again, so a page read later, a comment
    /// the listener wrote and one they deleted leave the rest where they stand.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let thread = Sonora::global(cx).comments.read(cx);
        let track = thread.track().cloned();
        let ids: Vec<String> = thread
            .comments()
            .iter()
            .map(|comment| comment.id.clone())
            .collect();
        if track != self.track {
            // a comment a pop asked for on the song before is nowhere in this one
            self.revealing = None;
            self.lit = None;
            self.unfolded.clear();
            self.long.borrow_mut().clear();
            self.rows.reset(ids.len() + 1);
        } else {
            let held = &self.ids;
            let same = held
                .iter()
                .zip(&ids)
                .take_while(|(was, is)| was == is)
                .count();
            let tail = held.len().min(ids.len()) - same;
            let kept = held
                .iter()
                .rev()
                .zip(ids.iter().rev())
                .take(tail)
                .take_while(|(was, is)| was == is)
                .count();
            if same + kept != held.len() || same + kept != ids.len() {
                self.rows
                    .splice(same..held.len() - kept, ids.len() - same - kept);
            }
        }
        self.track = track;
        self.ids = ids;
    }

    /// Lets the list scroll `inset` on past its last comment, clear of what floats at the foot
    /// once it has come to rest, and fades the comments out under the `under` it stands now.
    fn set_foot(&mut self, inset: Pixels, under: Pixels, cx: &mut Context<Self>) {
        if (self.inset, self.under) != (inset, under) {
            (self.inset, self.under) = (inset, under);
            cx.notify();
        }
    }

    /// Scrolls `comment` into view and lights it for a moment, reading pages on until it is
    /// among them.
    fn reveal(&mut self, comment: String, cx: &mut Context<Self>) {
        self.revealing = Some(comment);
        cx.notify();
    }

    /// Glides the list so the comment asked for stands a third of the way down it, clear of
    /// what floats at its foot. One not read yet waits for the next page, which this asks for,
    /// and one the listing never reaches is let go.
    fn scroll_to_revealed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(comment) = self.revealing.take() else {
            return;
        };
        let thread = Sonora::global(cx).comments.clone();
        let Some(index) = thread
            .read(cx)
            .comments()
            .iter()
            .position(|it| it.id == comment)
        else {
            if thread.read(cx).has_more() {
                self.revealing = Some(comment);
                cx.defer(move |cx| thread.update(cx, |thread, cx| thread.more(cx)));
            }
            return;
        };
        self.lit = Some((comment, Instant::now()));
        // the list knows where a row starts only by going there, so it goes and comes back
        let from = self.rows.scroll_px_offset_for_scrollbar();
        self.rows.scroll_to(ListOffset {
            item_ix: index,
            offset_in_item: Pixels::ZERO,
        });
        let top = -self.rows.scroll_px_offset_for_scrollbar().y;
        self.rows.set_offset_from_scrollbar(from);
        let goal = (top - self.scrollbar.read(cx).viewport() / 3.).max(Pixels::ZERO);
        self.scrollbar.update(cx, |bar, _| bar.aim(-goal, window));
    }

    /// How strongly `comment` is lit, from 1 just after a pop brought it into view down to 0.
    fn lit(&self, comment: &str, now: Instant) -> f32 {
        let Some((_, since)) = self.lit.as_ref().filter(|(lit, _)| lit == comment) else {
            return 0.;
        };
        let dimming = now.saturating_duration_since(*since).saturating_sub(LIT);
        1. - ease_out_cubic(dimming.as_secs_f32() / DIM.as_secs_f32())
    }

    /// Asks for the next page once the listener scrolled within `AHEAD` comments of the end,
    /// which a short listing that fits without scrolling always is, so it finds out it has
    /// nothing more.
    fn read_ahead(&self, cx: &mut Context<Self>) {
        let top = self.rows.logical_scroll_top().item_ix;
        if top + AHEAD < self.ids.len() {
            return;
        }
        let thread = Sonora::global(cx).comments.clone();
        if !thread.read(cx).has_more() {
            return;
        }
        cx.defer(move |cx| thread.update(cx, |thread, cx| thread.more(cx)));
    }

    /// What a row may offer, the same for every row of the song.
    fn offers(cx: &App) -> Offers {
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        Offers {
            shelf: thread.track().map_or(Shelf::Streaming, Shelf::of_track),
            likes: thread.can_like(cx),
            replies: thread.can_write(cx),
            plays: thread.of_playing(),
        }
    }

    /// The row at `index`: a comment with its replies under it, or past the last comment the
    /// foot of the list, which says more are on their way and leaves the room that keeps the
    /// last comment clear of what floats at the panel's foot.
    fn item(&mut self, index: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let thread = Sonora::global(cx).comments.read(cx);
        let comments = thread.comments();
        let count = comments.len();
        let Some(comment) = comments.get(index).cloned() else {
            let more = thread.has_more();
            return div()
                .flex()
                .flex_col()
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
                })
                .child(div().h(theme.metrics.pad + self.inset))
                .into_any_element();
        };
        let offers = Self::offers(cx);
        let me = cx.entity();
        let lit = self.lit(&comment.id, Instant::now());
        let row = self.row(&comment, None, (index, count), offers, &me, cx);
        let row = match lit > 0. {
            true => div()
                .smooth(theme.radius)
                .bg(theme.secondary_hover.opacity(lit))
                .child(row)
                .into_any_element(),
            false => row,
        };
        div()
            .px_2()
            .child(self.threaded(row, &comment, offers, &me, cx))
            .into_any_element()
    }
}

impl Render for CommentList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.read_ahead(cx);
        self.scroll_to_revealed(window, cx);
        // the lit comment dims frame by frame, and is let go once it is dark
        if let Some((_, since)) = self.lit {
            match Instant::now().saturating_duration_since(since) < LIT + DIM {
                true => window.request_animation_frame(),
                false => self.lit = None,
            }
        }
        let metrics = cx.theme().metrics;
        Scroller::listing("comments-scroll", &self.scrollbar)
            .size_full()
            .bottom_inset(self.inset)
            // the comments melt away as they scroll up under the header, as the left sidebar's
            // rows do
            .fade_scrolled(metrics.inset)
            // and under what floats at the foot, as a settings page does under its search, over
            // a tail above it that shrinks away once the last comment rises clear of the field
            .fade_bottom(self.under)
            .fade_remaining(self.under + metrics.inset)
            .child(
                div()
                    .id("comments-list")
                    .role(Role::List)
                    .aria_label(t!("comments-title"))
                    .size_full()
                    .child(list(self.rows.clone(), cx.processor(Self::item)).size_full()),
            )
    }
}

impl CommentList {
    /// One comment: the face and name of whoever wrote it, the moment of the song it was left
    /// at, which plays the song from there, what it says, when it was written, and the ways to
    /// answer and like it. A reply is drawn smaller, under the comment it answers.
    fn row(
        &self,
        comment: &Comment,
        answered: Option<&Comment>,
        (index, count): (usize, usize),
        offers: Offers,
        me: &Entity<Self>,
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
        let key = comment.id.as_str();
        let author = div()
            .id(SharedString::from(format!("comment-author-{key}")))
            .min_w_0()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.foreground)
            .child(ClippedText::new("name", name.clone()))
            .when_some(
                account_page(&comment.author.id, offers.shelf, cx),
                |this, page| {
                    this.aria_label(name.clone())
                        .hover(|style| style.underline())
                        .link(page)
                },
            );
        let moment = comment.at.map(|at| {
            let playback = self.playback.clone();
            let (me, played) = (me.clone(), comment.clone());
            let time = clock(at);
            // reads as the time beside the name, set like the player's clock, and only shows
            // it is a button under the pointer; on a song that does not play it is only the time
            let id = SharedString::from(format!("comment-at-{key}"));
            match offers.plays {
                true => inline(
                    Button::new(id)
                        .name(t!("comments-play-from", time = time.as_ref()))
                        .label(time)
                        .on_click(move |_, _, cx| {
                            playback.update(cx, |playback, cx| playback.seek(at, cx));
                            me.update(cx, |_, cx| cx.emit(ListEvent::Played(played.clone())));
                        }),
                    cx,
                )
                .into_any_element(),
                false => div()
                    .id(id)
                    .flex_none()
                    .px_1()
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .font_features(tabular())
                    .child(time)
                    .into_any_element(),
            }
        });
        let face = match answered {
            Some(_) => theme.metrics.control_small * REPLY_FACE,
            None => theme.metrics.control_small,
        };
        let body = self.body(comment, answered, me, cx);

        div()
            .id(SharedString::from(format!("comment-{key}")))
            .role(Role::ListItem)
            .aria_label(label)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .flex()
            .gap_3()
            .px_2()
            .py_2()
            .smooth(theme.radius)
            .group(ROW)
            .child(
                div()
                    .flex_none()
                    .pt_0p5()
                    .child(jam::adder_face(&comment.author, face)),
            )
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
                            .when(comment.by_artist, |this| {
                                this.child(jam::badge(
                                    SharedString::from(format!("comment-artist-{key}")),
                                    t!("comments-artist"),
                                    &theme,
                                ))
                            })
                            .children(moment),
                    )
                    .child(body)
                    .child(self.meta(comment, offers, me, cx)),
            )
            .glowed(theme.secondary_hover)
            .into_any_element()
    }

    /// What a comment says, cut short at `FOLD` lines while it runs longer, with a button under
    /// it that shows the rest and folds it again.
    fn body(
        &self,
        comment: &Comment,
        answered: Option<&Comment>,
        me: &Entity<Self>,
        cx: &App,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let open = self.unfolded.contains(&comment.id);
        let long = open || self.long.borrow().contains(&comment.id);
        let text = StyledText::new(said(comment, answered));
        // whether the text runs past its lines shows only once it is laid out at the row's
        // width, so the button comes on the next frame, and goes again when a wider panel fits it
        let tell = {
            let (laid, long, id) = (text.layout().clone(), self.long.clone(), comment.id.clone());
            let me = me.downgrade();
            move |_: Vec<Bounds<Pixels>>, window: &mut Window, _: &mut App| {
                let changed = match laid.truncated() {
                    true => long.borrow_mut().insert(id.clone()),
                    false => long.borrow_mut().remove(&id),
                };
                if changed {
                    let me = me.clone();
                    window.on_next_frame(move |_, cx| {
                        me.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            }
        };
        let fold = long.then(|| {
            let (me, id) = (me.clone(), comment.id.clone());
            inline(
                Button::new(SharedString::from(format!("comment-fold-{}", comment.id)))
                    .label(match open {
                        true => t!("common-show-less"),
                        false => t!("comments-read-more"),
                    })
                    .expanded(open)
                    .on_click(move |_, _, cx| me.update(cx, |list, cx| list.fold(&id, cx))),
                cx,
            )
            // the word starts where the text above it does
            .ml_neg_1()
        });

        div()
            .flex()
            .flex_col()
            .items_start()
            .child(
                div()
                    .w_full()
                    .text_size(theme.text(Text::Label))
                    .text_color(theme.foreground)
                    .when(!open, |this| {
                        this.line_clamp(FOLD)
                            .text_ellipsis()
                            .on_children_prepainted(tell)
                    })
                    .child(text),
            )
            .children(fold)
    }

    /// Shows the whole of `comment`, or folds it back to its first lines.
    fn fold(&mut self, comment: &str, cx: &mut Context<Self>) {
        if !self.unfolded.remove(comment) {
            self.unfolded.insert(comment.to_owned());
        }
        cx.notify();
    }

    /// Under a comment's text: when it was written and the way to answer it, and its likes at
    /// the end, which a press likes where the provider lets the listener.
    fn meta(
        &self,
        comment: &Comment,
        offers: Offers,
        me: &Entity<Self>,
        cx: &App,
    ) -> impl IntoElement {
        let theme = *cx.theme();
        let key = comment.id.as_str();
        let written = age(comment.posted);
        let reply = offers.replies.then(|| {
            let answered = comment.clone();
            let me = me.clone();
            inline(
                Button::new(SharedString::from(format!("comment-reply-{key}")))
                    .label(t!("comments-reply"))
                    .on_click(move |_, _, cx| {
                        me.update(cx, |_, cx| cx.emit(ListEvent::Reply(answered.clone())));
                    }),
                cx,
            )
        });
        // a comment the listener wrote goes, once they say so, for everyone
        let thread = Sonora::global(cx).comments.read(cx);
        let delete = thread.wrote(comment, cx).then(|| {
            let id = comment.id.clone();
            inline(
                // a bin rather than a word, so the line keeps its room for the likes
                Button::new(SharedString::from(format!("comment-delete-{key}")))
                    .icon("icons/trash-2.svg")
                    .tooltip("comments-delete")
                    .on_click(move |_, _, cx| {
                        let id = id.clone();
                        Confirm::ask(
                            Kind::Comment,
                            move |cx| {
                                let thread = Sonora::global(cx).comments.clone();
                                thread.update(cx, |thread, cx| thread.delete(&id, cx));
                            },
                            cx,
                        );
                    }),
                cx,
            )
        });
        let likes = comment.likes.unwrap_or(0);
        let heart = match comment.liked {
            true => "icons/heart-filled.svg",
            false => "icons/heart.svg",
        };
        let shown = (likes > 0).then(|| short(likes));
        let like = match offers.likes {
            true => {
                let id = comment.id.clone();
                let name = match comment.liked {
                    true => t!("comments-unlike"),
                    false => t!("comments-like"),
                };
                Some(
                    inline(
                        Button::new(SharedString::from(format!("comment-like-{key}")))
                            .icon(heart)
                            .name(name)
                            .when_some(shown, |this, shown| this.label(shown))
                            .on_click(move |_, _, cx| {
                                let thread = Sonora::global(cx).comments.clone();
                                thread.update(cx, |thread, cx| thread.like(&id, cx));
                            }),
                        cx,
                    )
                    .when(comment.liked, |this| this.tint(theme.primary))
                    .into_any_element(),
                )
            }
            false => like_count(comment, cx),
        };

        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .text_size(theme.text(Text::Small))
            .text_color(theme.muted_foreground)
            .when(!written.is_empty(), |this| this.child(written))
            .children(reply)
            .children(delete)
            .child(div().flex_1())
            .children(hearted(comment, theme.sidebar, cx))
            .children(like)
    }

    /// A comment's row with its replies under it: a line that shows or hides them, and the
    /// replies themselves while they show.
    fn threaded(
        &self,
        row: AnyElement,
        comment: &Comment,
        offers: Offers,
        me: &Entity<Self>,
        cx: &App,
    ) -> AnyElement {
        let thread = Sonora::global(cx).comments.read(cx);
        let total = thread.reply_count(comment);
        if total == 0 {
            return row;
        }
        let open = thread.thread_open(&comment.id);
        let reading = thread.thread_reading(&comment.id);
        let more = thread.thread_has_more(comment);
        let replies: Vec<Comment> = match open {
            true => thread.replies(&comment.id).to_vec(),
            false => Vec::new(),
        };
        let shown = replies.len();
        let key = comment.id.as_str();
        let toggled = comment.clone();
        let toggle = inline(
            Button::new(SharedString::from(format!("comment-thread-{key}")))
                .label(match open {
                    true => t!("comments-replies-hide"),
                    false => t!("comments-replies", count = total),
                })
                .trailing(match open {
                    true => "icons/chevron-up.svg",
                    false => "icons/chevron-down.svg",
                })
                .expanded(open)
                .on_click(move |_, _, cx| {
                    let thread = Sonora::global(cx).comments.clone();
                    thread.update(cx, |thread, cx| thread.toggle_thread(&toggled, cx));
                }),
            cx,
        );
        let further = (open && more && !reading).then(|| {
            let id = comment.id.clone();
            inline(
                Button::new(SharedString::from(format!("comment-more-{key}")))
                    .label(t!("comments-replies-more"))
                    .on_click(move |_, _, cx| {
                        let thread = Sonora::global(cx).comments.clone();
                        thread.update(cx, |thread, cx| thread.more_replies(&id, cx));
                    }),
                cx,
            )
        });
        let rows = replies
            .iter()
            .enumerate()
            .map(|(index, reply)| self.row(reply, Some(comment), (index, shown), offers, me, cx))
            .collect::<Vec<_>>();
        let theme = *cx.theme();

        // the replies and the line under them start where the text of their comment does
        let under = div()
            .flex()
            .gap_3()
            .px_2()
            .child(div().flex_none().w(theme.metrics.control_small));
        div()
            .flex()
            .flex_col()
            .child(row)
            .child(
                under.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .when(!rows.is_empty(), |this| {
                            this.child(
                                div()
                                    .id(SharedString::from(format!("comment-replies-{key}")))
                                    .role(Role::List)
                                    .aria_label(t!("comments-replies", count = total))
                                    .flex()
                                    .flex_col()
                                    .children(rows),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pb_1()
                                .text_size(theme.text(Text::Small))
                                .text_color(theme.muted_foreground)
                                .child(
                                    div()
                                        .flex_none()
                                        .w(theme.metrics.control_small / 2.)
                                        .h(RULE)
                                        .bg(theme.border),
                                )
                                .child(toggle)
                                .children(further)
                                .when(reading, |this| this.child(t!("comments-loading-replies"))),
                        ),
                ),
            )
            .into_any_element()
    }
}

/// How many listeners liked the comment, as a heart and the count beside it, for where the
/// comment cannot be liked. `None` while nobody liked it.
pub(crate) fn like_count(comment: &Comment, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let likes = comment.likes.filter(|likes| *likes > 0)?;
    let heart = match comment.liked {
        true => "icons/heart-filled.svg",
        false => "icons/heart.svg",
    };
    Some(
        div()
            .id(SharedString::from(format!("comment-likes-{}", comment.id)))
            .role(Role::Label)
            .aria_label(t!("comments-likes", count = likes))
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_1()
            .font_features(tabular())
            .child(
                svg()
                    .path(icons::path(heart))
                    .size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground),
            )
            .child(short(likes))
            .into_any_element(),
    )
}

/// The face of the track's artist with a heart on it, when they liked the comment, named on
/// hover the way the provider's own player shows it. `ground` is the colour the comment stands
/// on, which the heart is cut out of the face with.
pub(crate) fn hearted(comment: &Comment, ground: Hsla, cx: &App) -> Option<impl IntoElement> {
    let artist = comment.artist_liked.as_ref()?;
    let theme = cx.theme();
    let name = t!("comments-liked-by", name = artist.name.as_str());
    let face = theme.text(Text::Small) * HEARTED_FACE;
    let dot = face * HEARTED_HEART;
    Some(
        div()
            .id(SharedString::from(format!(
                "comment-hearted-{}",
                comment.id
            )))
            .role(Role::Image)
            .aria_label(name.clone())
            .relative()
            .flex_none()
            .size(face)
            .child(jam::adder_face(artist, face))
            // the heart sits on the face's corner, on a dot of the row's own colour that turns
            // with the row under the pointer, so it reads over any face as a cut out of it
            .child(
                div()
                    .absolute()
                    .right(-dot / 4.)
                    .bottom(-dot / 4.)
                    .size(dot)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(ground)
                    .group_hover(ROW, |style| style.bg(theme.secondary_hover))
                    .child(
                        svg()
                            .size(dot * HEARTED_INK)
                            .path(icons::path("icons/heart-filled.svg"))
                            .text_color(theme.primary),
                    ),
            )
            .tip_label(name, Perch::Above),
    )
}

/// What a comment says, without the name a reply opens with when that only names whoever wrote
/// the comment it sits under.
fn said(comment: &Comment, answered: Option<&Comment>) -> SharedString {
    let body = comment.body.as_str();
    let rest = answered
        .and_then(|answered| answered.mention.as_deref())
        .and_then(|mention| body.strip_prefix(mention))
        .filter(|rest| rest.is_empty() || rest.starts_with([':', ' ', ',']))
        .map(|rest| rest.trim_start_matches([':', ',']).trim_start())
        .filter(|rest| !rest.is_empty());
    SharedString::from(rest.unwrap_or(body).to_owned())
}

/// Whose comments the panel shows while it shows a song other than the one playing: its title and
/// artists, which open its page.
fn subject(song: &music::Track, cx: &App) -> Option<AnyElement> {
    let theme = cx.theme();
    let id = song.id.as_ref()?;
    let named = SharedString::from(format!("{} · {}", song.name, song.artists));
    Some(
        div()
            .flex_none()
            .min_w_0()
            .pl_4()
            .pr_2()
            .pb_2()
            .child(
                div()
                    .id("comments-song")
                    .role(Role::Link)
                    .aria_label(named.clone())
                    .min_w_0()
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground)
                    .link(Destination::Song(id.to_string().into()))
                    .child(ClippedText::new("name", named)),
            )
            .into_any_element(),
    )
}

/// A button set as a word among the small muted text around it: no taller than that text, and
/// filled only under the pointer.
pub(crate) fn inline(button: Button, cx: &App) -> Button {
    let theme = cx.theme();
    button
        .ghost()
        .small()
        .tint(theme.muted_foreground)
        .h_auto()
        .px_1()
        .py_0()
        .text_size(theme.text(Text::Small))
        .font_features(tabular())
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
    /// Whether it has stood within the panel's lowest `REACH`, so being crowded out of it fades
    /// it away rather than dropping it before it ever shows.
    placed: bool,
}

/// The comments playback passed, popping up at the foot of the panel a run at a time, so every
/// pass through the song pops up the same ones. Pressing one finds it in the list, and nothing
/// changes while the pointer rests on them.
struct Pops {
    pops: Vec<Pop>,
    /// The song and the position the last check saw.
    track: Option<TrackId>,
    last: Duration,
    /// The key the next pop takes.
    next: usize,
    /// How tall each pop stood in the last frame, by key, which it grows to as it comes in.
    heights: Rc<RefCell<HashMap<usize, Pixels>>>,
    /// Whether the pointer rests on the pops.
    hovered: bool,
    /// How far above the panel's foot they stand, clear of what floats there.
    below: Pixels,
    /// How tall the stretch at the panel's foot is that the field floats in, or a bar that runs
    /// under the panel where nobody writes. The list blurs away under it.
    zone: Pixels,
    /// How tall the panel under the title stood in the last frame, whose lowest `REACH` the
    /// pops keep to.
    tall: Rc<Cell<Pixels>>,
    /// The moment the listener played the song from by pressing a comment's, and when, while
    /// the seek is on its way there. The pops of that moment are up already.
    landing: Option<(Duration, Instant)>,
    /// Where each run of the song's timed comments starts, and how many timed comments they
    /// were worked out from.
    runs: Vec<usize>,
    ran: (usize, usize),
    /// Checks playback for the comments it passes, held only while it can pass any.
    beat: Option<gpui::Task<()>>,
}

impl EventEmitter<PopEvent> for Pops {}

impl Pops {
    fn new(cx: &mut Context<Self>) -> Self {
        let sonora = Sonora::global(cx);
        let (thread, playback) = (sonora.comments.clone(), sonora.playback.clone());
        cx.observe(&thread, |this: &mut Self, _, cx| this.keep_up(cx))
            .detach();
        cx.observe(&playback, |this, _, cx| this.keep_up(cx))
            .detach();
        let mut this = Self {
            pops: Vec::new(),
            track: None,
            last: Duration::ZERO,
            next: 0,
            heights: Rc::default(),
            hovered: false,
            below: Pixels::ZERO,
            zone: Pixels::ZERO,
            tall: Rc::default(),
            landing: None,
            runs: Vec::new(),
            ran: (0, 0),
            beat: None,
        };
        // a song may be playing already, and then neither of the two notifies
        this.keep_up(cx);
        this
    }

    /// Checks playback every `BEAT` for as long as it can pass a comment or one is up, and once
    /// more after a change, so a seek, another song or the panel closing is taken in.
    fn keep_up(&mut self, cx: &mut Context<Self>) {
        if self.beat.is_some() {
            return;
        }
        self.beat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let going = this.update(cx, |this, cx| {
                    this.check(cx);
                    let going = this.passing(cx) || !this.pops.is_empty();
                    if !going {
                        this.beat = None;
                    }
                    going
                });
                if !going.unwrap_or(false) {
                    return;
                }
            }
        }));
    }

    /// Whether playback moves through a song whose comments the panel shows.
    fn passing(&self, cx: &App) -> bool {
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        thread.wanted()
            && thread.of_playing()
            && *thread.state() == CommentsState::Ready
            && *sonora.playback.read(cx).state() == PlaybackState::Playing
    }

    /// Puts up the run of the moment the listener played the song from by pressing `comment`'s,
    /// in place of whatever was up, the pressed one always among them. A seek passes no comment,
    /// so they would not come up otherwise.
    fn show(&mut self, comment: Comment, cx: &mut Context<Self>) {
        let Some(at) = comment.at else {
            return;
        };
        let now = Instant::now();
        let thread = Sonora::global(cx).comments.clone();
        // a check that has not seen this song yet would take the pops for the last one's, and
        // the runs of the last song are none of this one's
        let track = thread.read(cx).track().cloned();
        if track != self.track {
            self.track = track;
            self.runs.clear();
        }
        let timed = thread.read(cx).timed();
        self.chart(timed);
        let mut shown = match timed.iter().position(|it| it.id == comment.id) {
            Some(index) => {
                let run = self.runs.partition_point(|start| *start <= index) - 1;
                self.run(timed, run)
            }
            None => Vec::new(),
        };
        if shown.iter().all(|it| it.id != comment.id) {
            shown.truncate(SHOWN - 1);
            shown.push(comment);
            shown.sort_by_key(|it| it.at);
        }
        self.pops.clear();
        for comment in shown {
            self.put_up(comment, now);
        }
        self.landing = Some((at, now));
        cx.notify();
    }

    /// Works out where the runs of `timed` start, unless they are known for as many comments.
    /// A run takes in every comment within `RUN` of its first, and the next one starts at the
    /// first comment after it, so the runs depend on the comments alone.
    fn chart(&mut self, timed: &[Comment]) {
        // the listing changes, from the comments read so far to the ones the provider pins,
        // whenever its length or where it lies does
        let listing = (timed.as_ptr() as usize, timed.len());
        if self.ran == listing && !self.runs.is_empty() {
            return;
        }
        self.ran = listing;
        self.runs.clear();
        let mut opened: Option<Duration> = None;
        for (index, comment) in timed.iter().enumerate() {
            let at = comment.at.unwrap_or_default();
            if opened.is_none_or(|start| at >= start + RUN) {
                self.runs.push(index);
                opened = Some(at);
            }
        }
    }

    /// The comments the run `run` of `timed` pops up: its first few.
    fn run(&self, timed: &[Comment], run: usize) -> Vec<Comment> {
        let start = self.runs[run];
        let end = self.runs.get(run + 1).copied().unwrap_or(timed.len());
        timed[start..end].iter().take(SHOWN).cloned().collect()
    }

    /// Puts `comment` up at the foot of the others. One already up stays where it is, up for as
    /// long again, rather than coming up twice.
    fn put_up(&mut self, comment: Comment, now: Instant) {
        let up = self
            .pops
            .iter_mut()
            .find(|pop| pop.comment.id == comment.id && pop.ends > now + FADE);
        if let Some(pop) = up {
            pop.ends = pop.ends.max(now + LINGER);
            return;
        }
        self.pops.push(Pop {
            comment,
            born: now,
            ends: now + LINGER,
            key: self.next,
            placed: false,
        });
        self.next += 1;
    }

    /// Finds the comment of the pop `key` in the list, and lets the pop go.
    fn reveal(&mut self, key: usize, cx: &mut Context<Self>) {
        let now = Instant::now();
        let Some(pop) = self.pops.iter_mut().find(|pop| pop.key == key) else {
            return;
        };
        pop.ends = pop.ends.min(now + FADE);
        // a reply shows under the comment it answers
        let row = pop.comment.parent.clone();
        cx.emit(PopEvent::Reveal(
            row.unwrap_or_else(|| pop.comment.id.clone()),
        ));
        cx.notify();
    }

    /// How far each pop has come in and gone at `now`, as its opacity, how far it has risen and
    /// the room it takes, and whether any of them is still on its way. A newer one makes its
    /// room from nothing, pushing the ones above it up as it does, and an older one gives its
    /// room back as it fades, so none of them ever jumps.
    fn shapes(&self, now: Instant, still: bool) -> (Vec<(f32, f32, Pixels)>, bool) {
        let mut moving = false;
        let heights = self.heights.borrow();
        let shapes = self
            .pops
            .iter()
            .map(|pop| {
                let risen = (now.saturating_duration_since(pop.born).as_secs_f32()
                    / RISE.as_secs_f32())
                .min(1.);
                let left = (pop.ends.saturating_duration_since(now).as_secs_f32()
                    / FADE.as_secs_f32())
                .min(1.);
                let height = heights.get(&pop.key).copied();
                moving |= risen < 1. || left < 1. || height.is_none();
                let (risen, grown) = match still {
                    true => (1., 1.),
                    false => {
                        let eased = ease_out_cubic(risen);
                        (eased, eased.min(ease_out_cubic(left)))
                    }
                };
                // a comment shows only once it has made some room, so it never lies over the
                // one it pushes up, and never shows cut short
                let opacity = (risen * risen).min(left);
                (
                    opacity,
                    risen,
                    height.map_or(Pixels::ZERO, |height| height * grown),
                )
            })
            .collect();
        (shapes, moving)
    }

    /// How tall what floats at the panel's foot stands with pops `stack` tall over it: the
    /// field's stretch, or a bar that runs under the panel, and the pops over that.
    fn over(&self, stack: Pixels) -> Pixels {
        match stack > Pixels::ZERO {
            true => self.below + stack,
            false => self.zone,
        }
    }

    /// Lets go the pops that would stand above the lowest `REACH` of the panel the listener
    /// sees, over the `under` an island or a bar that runs under it takes, keeping the newest,
    /// which stands at the foot. One that was up fades away as a crowded out one does, and one
    /// that never stood within it goes before it shows. A pop not measured yet is judged once
    /// it is, and one on its way out already gives its room back.
    fn fit(&mut self, under: Pixels, now: Instant) {
        let tall = self.tall.get();
        if tall <= Pixels::ZERO {
            return;
        }
        let room = (tall - under) * REACH + under - self.below;
        let heights = self.heights.borrow();
        let mut stack = Pixels::ZERO;
        for pop in self.pops.iter_mut().rev() {
            if pop.ends <= now + FADE {
                continue;
            }
            let Some(height) = heights.get(&pop.key) else {
                continue;
            };
            stack += *height;
            match (stack <= room, pop.placed) {
                (true, _) => pop.placed = true,
                (false, true) => pop.ends = now + FADE,
                // one that goes unseen holds no room against those behind it
                (false, false) => {
                    pop.ends = now;
                    stack -= *height;
                }
            }
        }
        drop(heights);
        self.pops.retain(|pop| pop.ends > now);
    }

    /// How tall what floats at the panel's foot stands at `now`, for the list to fade out under.
    fn floating(&self, now: Instant, still: bool) -> Pixels {
        let (shapes, _) = self.shapes(now, still);
        self.over(shapes.iter().map(|(_, _, tall)| *tall).sum())
    }

    /// Puts up the timed comments playback passed since the last check, and lets the ones
    /// that have been up long enough go.
    fn check(&mut self, cx: &mut Context<Self>) {
        let sonora = Sonora::global(cx);
        let thread = sonora.comments.read(cx);
        // only the song playing has its comments pop up as it plays
        if !thread.wanted() || !thread.of_playing() || *thread.state() != CommentsState::Ready {
            self.track = None;
            self.runs.clear();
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
            self.runs.clear();
            cx.notify();
            return;
        }
        let now = Instant::now();
        let mut changed = false;
        let timed = thread.timed();
        self.chart(timed);
        let passed: Vec<Comment> = match self.landing {
            // the moment a pressed comment played the song from has its comments up already,
            // and until the seek lands, playback still reports where it was
            Some((target, since)) => {
                let landed = position.abs_diff(target) <= JUMP;
                if landed || now.duration_since(since) > LANDING {
                    self.landing = None;
                }
                Vec::new()
            }
            None => match (
                position.checked_sub(self.last),
                self.last.checked_sub(position),
            ) {
                // the runs playback came to the start of come up, the latest few at most
                (Some(step), _) if step <= JUMP => {
                    let at = |comment: &Comment| comment.at.unwrap_or_default();
                    let from = timed.partition_point(|comment| at(comment) <= self.last);
                    let to = timed.partition_point(|comment| at(comment) <= position);
                    let first = self.runs.partition_point(|start| *start < from);
                    let last = self.runs.partition_point(|start| *start < to);
                    let passed: Vec<Comment> =
                        (first..last).flat_map(|run| self.run(timed, run)).collect();
                    passed[passed.len().saturating_sub(SHOWN)..].to_vec()
                }
                // a small step back is the position settling between reports
                (None, Some(back)) if back <= JUMP => Vec::new(),
                // a seek leaves where playback was, and its comments go with it
                _ => {
                    for pop in &mut self.pops {
                        pop.ends = pop.ends.min(now + FADE);
                    }
                    changed = !self.pops.is_empty();
                    Vec::new()
                }
            },
        };
        self.last = position;

        // nothing changes under the pointer: a run that comes meanwhile is let go
        if !self.hovered {
            changed |= !passed.is_empty();
            for comment in passed {
                self.put_up(comment, now);
            }
        }

        // what the pointer rests on stays up, and goes a moment after it leaves
        if self.hovered {
            for pop in self.pops.iter_mut().filter(|pop| pop.ends > now + FADE) {
                pop.ends = pop.ends.max(now + HELD);
            }
        }

        // no more than a few stay up: the one a newer comment sends away fades, and any older
        // one goes at once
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
        self.heights
            .borrow_mut()
            .retain(|key, _| self.pops.iter().any(|pop| pop.key == *key));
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
        self.fit(Chrome::sidebar_bottom(cx), now);
        if self.pops.is_empty() {
            // the pops went, and with them the pointer resting on them
            self.hovered = false;
        }
        let (shapes, moving) = self.shapes(now, still);
        // how tall the comments stand together
        let stack: Pixels = shapes.iter().map(|(_, _, tall)| *tall).sum();
        let me = cx.entity().downgrade();
        // the newest stands at the foot, and each older one on the room of those after it
        let mut under = Pixels::ZERO;
        let mut slots = Vec::with_capacity(self.pops.len());
        for (pop, (opacity, risen, tall)) in self.pops.iter().zip(shapes).rev() {
            let key = pop.key;
            let measured = self.heights.clone();
            let me = me.clone();
            slots.push(
                div()
                    .absolute()
                    .left(theme.metrics.pad)
                    .right(theme.metrics.pad)
                    .bottom(under - LIFT * (1. - risen))
                    .on_children_prepainted(move |bounds, window, _| {
                        let Some(card) = bounds.first() else {
                            return;
                        };
                        let height = card.size.height;
                        if measured.borrow_mut().insert(key, height) == Some(height) {
                            return;
                        }
                        let me = me.clone();
                        window.on_next_frame(move |_, cx| {
                            me.update(cx, |_, cx| cx.notify()).ok();
                        });
                    })
                    .child(
                        div().pt_2().child(
                            card(&pop.comment, key, cx)
                                .opacity(opacity)
                                .cursor_pointer()
                                .hover(|style| style.border_color(theme.muted_foreground))
                                .on_click(cx.listener(move |this, _, _, cx| this.reveal(key, cx))),
                        ),
                    ),
            );
            under += tall;
        }
        // drawn oldest first, as they stack
        slots.reverse();
        if moving {
            window.request_animation_frame();
        }

        // The list blurs away under whatever floats at the foot: the field, or a bar that runs
        // under the panel, and the comments standing over them, growing and shrinking with
        // them. Above it the blur eases in over as much again as the field's stretch.
        let floating = self.over(stack);
        let lead = self.zone.max(theme.metrics.row);
        let band = (floating > Pixels::ZERO).then(|| {
            let corners = Corners {
                bottom_right: super::foot_radius(window, cx),
                ..Corners::default()
            };
            foot_fade(
                floating + lead,
                floating,
                theme.sidebar,
                corners,
                window,
                cx,
            )
        });
        // the panel's height, which a pop up fits to again as it changes
        let gauge = {
            let (tall, up) = (self.tall.clone(), !self.pops.is_empty());
            canvas(
                move |bounds, window, _| {
                    let height = bounds.size.height;
                    if tall.replace(height) != height && up {
                        window.on_next_frame(move |_, cx| {
                            me.update(cx, |_, cx| cx.notify()).ok();
                        });
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
        };
        div()
            .absolute()
            .inset_0()
            .child(gauge)
            .children(band)
            .child(
                div()
                    .id("comment-pops")
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(self.below)
                    .h(stack)
                    // the list under them takes the wheel, but no press meant for a comment
                    .block_mouse_except_scroll()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        this.hovered = *hovered;
                        cx.notify();
                    }))
                    .children(slots),
            )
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
    div()
        .popover_surface(cx)
        .id(("comment-pop", key))
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .gap_2()
        .p_2()
        .smooth(theme.radius)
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
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(ClippedText::new("name", comment.author.name.clone())),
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
                        .text_ellipsis()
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
pub(crate) fn age(posted: Option<i64>) -> SharedString {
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
