//! The face a person wears while they have no picture: a smile on a disc in one of a few colours.

use gpui::prelude::*;
use gpui::{
    App, Bounds, LineCap, PathBuilder, PathStyle, Pixels, Point, StrokeOptions, StyleRefinement,
    Window, canvas, div, linear_color_stop, linear_gradient, point, px, rgb,
};

use crate::ground;

/// The colour of a disc at the top and at the bottom. A person keeps theirs whatever the theme is,
/// so these are literals and never theme tokens.
const DISCS: [(u32, u32); 8] = [
    (0xffc26b, 0xf0587a),
    (0x8fe3d0, 0x2b7fa8),
    (0xc4aeff, 0x6a4fd6),
    (0xffe0a8, 0xe0803a),
    (0xc2f08a, 0x3a9a6a),
    (0xffc0dc, 0xd64f94),
    (0xa8dcff, 0x3f6fe0),
    (0xffb8a0, 0xd4483f),
];
/// The eyes and the mouth, dark enough to stand on every disc.
const INK: u32 = 0x15131c;
/// How far from the middle an eye stands to the side and up, how tall and how thick it is, all as
/// parts of the disc.
const EYE: (f32, f32) = (0.125, 0.07);
const EYE_HEIGHT: f32 = 0.105;
const EYE_WIDTH: f32 = 0.07;
/// How far under the middle the mouth hangs from, how wide and deep the narrowest smile is and how
/// much each wider one adds, and the thickness of the line, all as parts of the disc.
const MOUTH: f32 = 0.05;
const SMILE: (f32, f32) = (0.115, 0.08);
const WIDER: (f32, f32) = (0.015, 0.014);
const LINE: f32 = 0.036;
/// The thinnest a line gets, so a face in a small row still smiles.
const THINNEST: Pixels = px(1.);
/// How far a head leans between two leans, in degrees, and how many of them there are.
const LEAN: f32 = 6.;
const LEANS: u32 = 7;
const SMILES: u32 = 4;

/// The face that stands in for the picture of someone called `name`. The name alone decides its
/// colour, how the head leans and how wide it smiles, so a person looks the same everywhere.
#[derive(IntoElement)]
pub(crate) struct Smiley {
    looks: Looks,
    size: Pixels,
    style: StyleRefinement,
}

impl Smiley {
    pub(crate) fn new(name: &str, size: Pixels) -> Self {
        Self {
            looks: Looks::of(name),
            size,
            style: StyleRefinement::default(),
        }
    }
}

impl Styled for Smiley {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Smiley {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self { looks, size, style } = self;
        let (top, bottom) = DISCS[looks.disc];
        let mut disc = div()
            .flex_none()
            .size(size)
            .rounded_full()
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(top), 0.),
                linear_color_stop(rgb(bottom), 1.),
            ))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| looks.paint(bounds, window),
                )
                .size_full(),
            );
        disc.style().refine(&style);
        disc
    }
}

/// What tells one face from another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Looks {
    disc: usize,
    /// How far the head leans to the right, in radians.
    lean: f32,
    /// How many steps wider than the narrowest the smile is.
    smile: f32,
}

impl Looks {
    /// Upper and lower case look the same, since services disagree about how they spell a name.
    fn of(name: &str) -> Self {
        let sum = ground::sum(&name.trim().to_lowercase());
        let lean = (sum >> 8) % LEANS;
        Self {
            disc: sum as usize % DISCS.len(),
            lean: ((lean as f32 - (LEANS / 2) as f32) * LEAN).to_radians(),
            smile: ((sum >> 16) % SMILES) as f32,
        }
    }

    fn paint(self, bounds: Bounds<Pixels>, window: &mut Window) {
        let size = bounds.size.width;
        let (sin, cos) = self.lean.sin_cos();
        let at = |x: f32, y: f32| -> Point<Pixels> {
            bounds.center() + point(size * (x * cos - y * sin), size * (x * sin + y * cos))
        };

        let (aside, up) = EYE;
        let half = (EYE_HEIGHT - EYE_WIDTH) / 2.;
        let mut eyes = line(size * EYE_WIDTH);
        for side in [-aside, aside] {
            eyes.move_to(at(side, -up - half));
            eyes.line_to(at(side, -up + half));
        }

        let wide = SMILE.0 + WIDER.0 * self.smile;
        let deep = SMILE.1 + WIDER.1 * self.smile;
        let mut mouth = line(size * LINE);
        mouth.move_to(at(-wide, MOUTH));
        // the curve passes halfway between its ends and its control point
        mouth.curve_to(at(wide, MOUTH), at(0., MOUTH + deep * 2.));

        for path in [eyes, mouth] {
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(INK));
            }
        }
    }
}

/// A line with round ends, `width` thick but never thinner than can be seen.
fn line(width: Pixels) -> PathBuilder {
    PathBuilder::stroke(width).with_style(PathStyle::Stroke(StrokeOptions {
        line_width: width.max(THINNEST) / px(1.),
        line_cap: LineCap::Round,
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The website draws the same people, so it pins the same faces.
    #[test]
    fn a_name_has_the_face_it_has_on_the_website() {
        let known = [
            ("nora", 3, -6., 3.),
            ("Nora", 3, -6., 3.),
            ("theo", 1, 12., 2.),
            ("june", 5, -18., 1.),
            ("milo", 6, 0., 2.),
            ("ada_lovelace", 7, 12., 3.),
            ("Рок", 0, -6., 0.),
        ];
        for (name, disc, lean, smile) in known {
            let lean = f32::to_radians(lean);
            assert_eq!(Looks::of(name), Looks { disc, lean, smile }, "{name}");
        }
    }
}
