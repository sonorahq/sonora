//! The surface behind the pages: a plateau for the words, and wide, soft terraces that fall away
//! around it in the colours of the page.

use gpui::{App, Bounds, Hsla, Pixels, hsla};
use ui::{ActiveTheme as _, Terraces};

use super::Step;
use super::motion::Moment;

/// The corners of the plateau, in the corners the theme gives a button.
const CORNER: f32 = 4.;
/// The colours of the terraces for each page, from the deepest to the brightest as hue, saturation
/// and lightness. They go from a night sea to a dawn.
const COLORS: [[(f32, f32, f32); 3]; Step::ALL.len()] = [
    [(0.59, 0.46, 0.11), (0.56, 0.42, 0.18), (0.51, 0.34, 0.26)],
    [(0.63, 0.44, 0.12), (0.60, 0.42, 0.20), (0.56, 0.38, 0.29)],
    [
        (0.655, 0.41, 0.125),
        (0.635, 0.39, 0.205),
        (0.64, 0.35, 0.3),
    ],
    [(0.68, 0.38, 0.13), (0.67, 0.36, 0.21), (0.72, 0.32, 0.31)],
    [(0.79, 0.32, 0.12), (0.85, 0.30, 0.19), (0.92, 0.32, 0.30)],
    [(0.96, 0.32, 0.12), (0.01, 0.33, 0.19), (0.05, 0.38, 0.29)],
];
/// Where the light stands for each page, in radians clockwise from the right.
const LIGHTS: [f32; Step::ALL.len()] = [-0.62, -0.9, -1.05, -1.2, -0.7, -1.0];

/// The surface around `plateau`, with its colours and its light between those of the two pages the
/// `moment` is between. The light has drifted for `time` seconds.
pub(super) fn terraces(plateau: Bounds<Pixels>, moment: Moment, time: f32, cx: &App) -> Terraces {
    let theme = cx.theme();
    let last = moment.at as usize;
    let next = (last + 1).min(COLORS.len() - 1);
    let share = moment.at.fract();
    // on a light ground the deep colours would turn to grey, so all of them stand higher
    let dark = theme.background.l < 0.5;
    let color = |(hue, saturation, lightness): (f32, f32, f32)| match dark {
        true => hsla(hue, saturation, lightness, 1.),
        false => hsla(hue, saturation, 0.72 + lightness * 0.45, 1.),
    };
    let colors = std::array::from_fn(|at| {
        ui::motion::mix(color(COLORS[last][at]), color(COLORS[next][at]), share)
    });
    Terraces::new(plateau, colors)
        .corner(theme.radius * CORNER * (1. - moment.stretch))
        .ground(Hsla {
            a: 1.,
            ..theme.background
        })
        .light(LIGHTS[last] + (LIGHTS[next] - LIGHTS[last]) * share)
        .time(time)
}
