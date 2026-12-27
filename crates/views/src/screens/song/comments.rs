//! The first comments on a song, as its page shows them ahead of the panel that lists them all.

use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, FontWeight, Pixels, SharedString, Window, div, relative};
use i18n::t;
use music::Comment;
use music::features::AccountPages;
use router::Link as _;
use state::{Shelf, SongDetail, Sonora};
use ui::{ActiveTheme as _, Button, SMALL_INSET, Skeleton, Text, clock, tabular};

use crate::chrome::comments::{age, hearted, inline, like_count};
use crate::chrome::jam;
use crate::shared::cells;
use crate::shared::shelves::PagedHead;
use crate::shared::text::short;

/// How many lines of a comment show on the page. The panel shows all of it.
const LINES: usize = 3;
/// How many comments stand in as skeletons while the first ones are read, and how much of the
/// column the name and the words of each take.
const PENDING: usize = 3;
const PENDING_NAME: f32 = 0.25;
const PENDING_WORDS: [f32; PENDING] = [0.6, 0.45, 0.7];
/// How much of its line a skeleton of text fills, as the letters of a line do.
const INK: f32 = 0.6;

type OnOpen = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OnMoment = Rc<dyn Fn(Duration, &mut App)>;

/// The first comments on a song: who wrote each, at which moment of the song and how long ago,
/// how many liked it and whether the song's artist did, and what it says. The button under them
/// opens the panel with all of them, where they are answered and liked.
#[derive(IntoElement)]
pub(crate) struct CommentsPreview {
    /// The comments, none of them while they are still being read and skeletons hold their
    /// place.
    comments: Vec<Comment>,
    /// How many comments the song has in all, once its provider counted them.
    total: Option<u64>,
    shelf: Shelf,
    on_open: Option<OnOpen>,
    on_moment: Option<OnMoment>,
}

impl CommentsPreview {
    /// The comments of the song `detail` has open, their skeletons while they are still being
    /// read, or `None` once it is known that nobody left one.
    pub(crate) fn of(detail: &SongDetail) -> Option<Self> {
        let comments = detail.comments();
        if comments.is_empty() && !detail.comments_loading() {
            return None;
        }
        Some(Self {
            comments: comments.to_vec(),
            total: None,
            shelf: Shelf::of_track(detail.id()?),
            on_open: None,
            on_moment: None,
        })
    }

    /// Says after the title how many comments the song has in all, `total`.
    pub(crate) fn total(mut self, total: Option<u64>) -> Self {
        self.total = total;
        self
    }

    /// Offers the button that shows every comment, which `on_open` does.
    pub(crate) fn on_open(
        mut self,
        on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Box::new(on_open));
        self
    }

    /// Makes the moment a comment was left at play the song from there, through `on_moment`.
    pub(crate) fn on_moment(mut self, on_moment: impl Fn(Duration, &mut App) + 'static) -> Self {
        self.on_moment = Some(Rc::new(on_moment));
        self
    }
}

impl RenderOnce for CommentsPreview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pages = Sonora::global(cx)
            .session
            .read(cx)
            .features_of(self.shelf)
            .has::<AccountPages>()
            .then_some(self.shelf);
        let count = self.comments.len();
        let pending = self.comments.is_empty();
        let small = cx.theme().metrics.control_small;
        let rows: Vec<AnyElement> = match pending {
            true => PENDING_WORDS
                .into_iter()
                .map(|words| pending_row(words, window, cx))
                .collect(),
            false => self
                .comments
                .iter()
                .enumerate()
                .map(|(index, comment)| {
                    row(comment, (index, count), pages, self.on_moment.clone(), cx)
                })
                .collect(),
        };

        div()
            .id("song-comments")
            .role(Role::Group)
            .aria_label(t!("comments-title"))
            .when_some(self.total, |this, total| {
                this.aria_description(t!("comments-count", count = total))
            })
            .flex()
            .flex_col()
            .min_w_0()
            .child(
                PagedHead::new("song-comments", t!("comments-title"))
                    .count(self.total.map(short))
                    .pb_3(),
            )
            .child(
                div()
                    .id("song-comments-list")
                    .role(Role::List)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(rows),
            )
            .when_some(self.on_open, |this, on_open| {
                // while the comments are read the button's room stands empty, so what follows
                // keeps its place once it comes
                let button = match pending {
                    true => div().h(small).into_any_element(),
                    false => Button::new("song-comments-all")
                        .label(t!("common-show-all"))
                        .trailing("icons/chevron-right.svg")
                        .small()
                        .ghost()
                        // the label lines up with the comments above rather than the
                        // button's edge
                        .ml(-SMALL_INSET)
                        .on_click(on_open)
                        .into_any_element(),
                };
                this.child(div().flex().pt_3().child(button))
            })
    }
}

/// The skeleton of one comment while the first ones are read: a face, a name and one line of
/// words filling `words` of the column, each as tall as the line it stands in for.
fn pending_row(words: f32, window: &Window, cx: &App) -> AnyElement {
    let theme = *cx.theme();
    let line = |size: Pixels, share: f32| {
        let tall = window
            .text_style()
            .line_height
            .to_pixels(size.into(), window.rem_size());
        div()
            .flex()
            .items_center()
            .h(window.pixel_snap(tall))
            .child(Skeleton::new().h(size * INK).w(relative(share)))
    };
    div()
        .flex()
        .gap_3()
        .min_w_0()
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
                .min_w_0()
                .gap_0p5()
                .child(line(theme.text(Text::Small), PENDING_NAME))
                .child(line(theme.text(Text::Body), words)),
        )
        .into_any_element()
}

/// One comment: the face and name of whoever wrote it, which open their page on the provider of
/// `pages`, the moment it was left at, how long ago, and the start of what it says.
fn row(
    comment: &Comment,
    (index, count): (usize, usize),
    pages: Option<Shelf>,
    on_moment: Option<OnMoment>,
    cx: &App,
) -> AnyElement {
    let theme = *cx.theme();
    let name = SharedString::from(comment.author.name.clone());
    let key = comment.id.as_str();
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
    let author = div()
        .id(SharedString::from(format!("song-comment-author-{key}")))
        .min_w_0()
        .font_weight(FontWeight::MEDIUM)
        .child(ui::ClippedText::new("name", name.clone()))
        .when_some(
            pages.filter(|_| !comment.author.id.is_empty()),
            |this, shelf| {
                this.role(Role::Link)
                    .aria_label(name.clone())
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .link(cells::account(comment.author.id.clone(), shelf, cx))
            },
        );
    let moment = comment.at.map(|at| {
        let time = clock(at);
        let id = SharedString::from(format!("song-comment-at-{key}"));
        match on_moment {
            Some(on_moment) => inline(
                Button::new(id)
                    .name(t!("comments-play-from", time = time.as_ref()))
                    .label(time)
                    .on_click(move |_, _, cx| on_moment(at, cx)),
                cx,
            )
            .into_any_element(),
            None => div()
                .flex_none()
                .font_features(tabular())
                .child(time)
                .into_any_element(),
        }
    });

    div()
        .id(SharedString::from(format!("song-comment-{key}")))
        .role(Role::ListItem)
        .aria_label(label)
        .aria_position_in_set(index + 1)
        .aria_size_of_set(count)
        .flex()
        .gap_3()
        .min_w_0()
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
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .text_size(theme.text(Text::Small))
                        .text_color(theme.muted_foreground)
                        .child(author.text_color(theme.foreground))
                        .children(moment)
                        .child(div().flex_none().child(age(comment.posted)))
                        .children(like_count(comment, cx))
                        .children(hearted(comment, theme.background, cx)),
                )
                .child(
                    div()
                        .min_w_0()
                        .line_clamp(LINES)
                        .text_ellipsis()
                        .child(SharedString::from(comment.body.clone())),
                ),
        )
        .into_any_element()
}
