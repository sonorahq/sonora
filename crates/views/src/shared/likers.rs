//! The line that says who around the listener liked a song: their faces overlapping, then the
//! names of the first of them and how many others liked it too.

use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, App, Hsla, Pixels, SharedString, div, px};
use i18n::t;
use music::Contributor;
use router::Link as _;
use state::Shelf;
use ui::{ActiveTheme as _, Perch, Text, Tipped as _};

use crate::chrome::jam;
use crate::shared::cells;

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

/// Who around the listener liked a song, the ones they follow first, as a line of their faces
/// and the names of the first two, with how many others liked it. `likes` is how many liked it
/// in all, where the provider counts them, and `ring` the colour behind the line, which parts
/// the faces. A face opens that person's page on the provider of `shelf`. `None` when nobody
/// around the listener liked it.
pub(crate) fn liked_by(
    id: &'static str,
    likers: &[Contributor],
    likes: Option<u64>,
    shelf: Shelf,
    ring: Hsla,
    cx: &App,
) -> Option<AnyElement> {
    let first = likers.first()?;
    let theme = *cx.theme();
    let second = likers.get(1);
    let named = 1 + usize::from(second.is_some());
    let known = likers.len() as u64;
    let everyone = likes.map_or(known, |likes| likes.max(known));
    let others = everyone.saturating_sub(named as u64);
    let first_name = first.name.as_str();
    let text = match (second, others) {
        (None, 0) => t!("likers-one", first = first_name),
        (None, others) => t!("likers-one-more", first = first_name, others = others),
        (Some(second), 0) => t!(
            "likers-two",
            first = first_name,
            second = second.name.as_str()
        ),
        (Some(second), others) => t!(
            "likers-more",
            first = first_name,
            second = second.name.as_str(),
            others = others
        ),
    };
    let face = theme.text(Text::Small) * FACE;
    let faces = likers.iter().take(FACES).enumerate().map(|(index, liker)| {
        let name = SharedString::from(liker.name.clone());
        div()
            .id((id, index))
            .role(Role::Link)
            .aria_label(name.clone())
            .flex_none()
            .rounded_full()
            .border(RING)
            .border_color(ring)
            .when(index > 0, |this| this.ml(-face * OVERLAP))
            .cursor_pointer()
            .tip_label(name, Perch::Above)
            .link(cells::account(liker.id.clone(), shelf, cx))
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
                ui::spoken(SharedString::from(format!("{id}-names")), text)
                    .min_w_0()
                    .line_clamp(LINES)
                    .text_size(theme.text(Text::Small))
                    .text_color(theme.muted_foreground),
            )
            .into_any_element(),
    )
}
