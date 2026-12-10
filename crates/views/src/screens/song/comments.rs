//! The first comments on a song, as its page shows them ahead of the panel that lists them all.

use std::rc::Rc;
use std::time::Duration;

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, FontWeight, SharedString, Window, div};
use i18n::t;
use music::Comment;
use music::features::AccountPages;
use router::Link as _;
use state::{Shelf, SongDetail, Sonora};
use ui::{ActiveTheme as _, Button, SMALL_INSET, Text, clock, tabular};

use crate::chrome::comments::{age, hearted, inline, like_count};
use crate::chrome::jam;
use crate::shared::cells;
use crate::shared::shelves::PagedHead;
use crate::shared::text::short;

/// How many lines of a comment show on the page. The panel shows all of it.
const LINES: usize = 3;

type OnOpen = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type OnMoment = Rc<dyn Fn(Duration, &mut App)>;

/// The first comments on a song: who wrote each, at which moment of the song and how long ago,
/// how many liked it and whether the song's artist did, and what it says. The button under them
/// opens the panel with all of them, where they are answered and liked.
#[derive(IntoElement)]
pub(crate) struct CommentsPreview {
    comments: Vec<Comment>,
    /// How many comments the song has in all, once its provider counted them.
    total: Option<u64>,
    shelf: Shelf,
    on_open: Option<OnOpen>,
    on_moment: Option<OnMoment>,
}

impl CommentsPreview {
    /// The comments of the song `detail` has open, or `None` while nobody left one.
    pub(crate) fn of(detail: &SongDetail) -> Option<Self> {
        let comments = detail.comments();
        if comments.is_empty() {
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
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let pages = Sonora::global(cx)
            .session
            .read(cx)
            .features_of(self.shelf)
            .has::<AccountPages>()
            .then_some(self.shelf);
        let count = self.comments.len();
        let rows: Vec<AnyElement> = self
            .comments
            .iter()
            .enumerate()
            .map(|(index, comment)| row(comment, (index, count), pages, self.on_moment.clone(), cx))
            .collect();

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
                this.child(
                    div().flex().pt_3().child(
                        Button::new("song-comments-all")
                            .label(t!("common-show-all"))
                            .trailing("icons/chevron-right.svg")
                            .small()
                            .ghost()
                            // the label lines up with the comments above rather than the
                            // button's edge
                            .ml(-SMALL_INSET)
                            .on_click(on_open),
                    ),
                )
            })
    }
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
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .child(name.clone())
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
