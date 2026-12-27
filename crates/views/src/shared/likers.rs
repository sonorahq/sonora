//! The line that says who of the people the listener follows liked a song: their faces
//! overlapping, then the names of the first of them and how many more liked it too.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Hsla, Pixels, SharedString, div, px};
use i18n::t;
use music::Contributor;
use router::Link;
use state::Shelf;
use ui::{ActiveTheme as _, Label, Perch, Text, Tipped as _};

use crate::chrome::jam;
use crate::shared::account::account_page;

/// How many faces the line stacks.
const FACES: usize = 3;
/// How large a face is beside the small text of the line.
const FACE: f32 = 1.75;
/// How much of a face the next one covers.
const OVERLAP: f32 = 0.3;
/// How many lines the names may wrap onto before they are cut short.
const LINES: usize = 2;
/// How thick the ring that parts one face from the one under it is.
const RING: Pixels = px(1.5);

/// Who of the people the listener follows liked a song, as a line of their faces and the names
/// of the first two, with how many more of them liked it. `ring` is the colour behind the line,
/// which parts the faces. A face opens that person's page where the provider of `shelf` keeps one.
/// `None` when none of them liked it.
pub(crate) fn liked_by(
    id: &'static str,
    likers: &[Contributor],
    shelf: Shelf,
    ring: Hsla,
    cx: &App,
) -> Option<AnyElement> {
    let theme = *cx.theme();
    let text = match likers {
        [] => return None,
        [first] => t!("likers-one", first = first.name.as_str()),
        [first, second] => t!(
            "likers-two",
            first = first.name.as_str(),
            second = second.name.as_str()
        ),
        [first, second, rest @ ..] => t!(
            "likers-more",
            first = first.name.as_str(),
            second = second.name.as_str(),
            others = rest.len()
        ),
    };
    let face = theme.text(Text::Small) * FACE;
    let faces = likers.iter().take(FACES).enumerate().map(|(index, liker)| {
        let name = SharedString::from(liker.name.clone());
        div()
            .id((id, index))
            .role(Role::Image)
            .aria_label(name.clone())
            .flex_none()
            .rounded_full()
            .border(RING)
            .border_color(ring)
            .when(index > 0, |this| this.ml(-face * OVERLAP))
            .tip_label(name, Perch::Above)
            .when_some(account_page(&liker.id, shelf, cx), Link::link)
            .child(jam::adder_face(liker, face))
    });
    Some(
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(div().flex().flex_none().items_center().children(faces))
            .child(
                // a narrow panel wraps the line rather than cut off how many others liked it
                Label::new(text)
                    .spoken(SharedString::from(format!("{id}-names")))
                    .min_w_0()
                    .line_clamp(LINES)
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground),
            )
            .into_any_element(),
    )
}
