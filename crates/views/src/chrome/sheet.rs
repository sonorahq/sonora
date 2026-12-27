use gpui::prelude::*;
use gpui::{
    App, BorderStyle, Bounds, Corners, Edges, Hsla, PathBuilder, Pixels, Point, Window, canvas,
    point, quad,
};
use ui::{ActiveTheme as _, glassy};

use super::Chrome;

/// The width of the sheet's edge, matching the sidebars' borders.
pub(crate) const SHEET_EDGE: Pixels = gpui::px(1.);
/// How many straight pieces the cut outside a corner's curve is made of.
const SEGMENTS: usize = 16;

/// Paints the chrome's colour outside each rounded corner of the sheet, so whatever the page
/// paints there is cut along the curve. Lay it over the page's content but under anything that
/// blurs its backdrop, such as a header's veil, which would otherwise read the unpainted window
/// past the curve and let a see-through window show through inside it. It fills the page and
/// takes its shape from `Chrome::sheet_shape` rather than the published sheet, so it can follow a
/// sliding sidebar frame by frame.
pub(crate) fn sheet_cuts(corners: Corners<Pixels>, cx: &App) -> impl IntoElement {
    let backing = cx.theme().sidebar;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| cut_corners(bounds, corners, backing, window),
    )
    .absolute()
    .inset_0()
}

/// Draws the sheet's edge, rounded wherever it meets the chrome. Lay it over the page as its
/// last child, filling it, with the same shape as its `sheet_cuts`.
pub(crate) fn sheet_edge(
    corners: Corners<Pixels>,
    edges: Edges<Pixels>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    // A glass pane catches the light along its edge, so the sheet's rim reads as a specular
    // hairline instead of a dark divider.
    let edge = match glassy(cx) {
        true => theme.foreground.opacity(0.24),
        false => theme.sidebar_border,
    };
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint_edge(bounds, corners, edges, edge, window),
    )
    .absolute()
    .inset_0()
}

/// The corners a page's own fill takes where it meets the sheet's top corners: the sheet's
/// radius less its edge, so the fill's curve runs along the inside of the edge's.
pub(crate) fn inner_corners(cx: &App) -> Corners<Pixels> {
    let corners = Chrome::sheet_corners(cx);
    Corners {
        top_left: (corners.top_left - SHEET_EDGE).max(Pixels::ZERO),
        top_right: (corners.top_right - SHEET_EDGE).max(Pixels::ZERO),
        ..Corners::default()
    }
}

/// Fills what lies outside the curve of each rounded corner with `backing`.
fn cut_corners(
    bounds: Bounds<Pixels>,
    corners: Corners<Pixels>,
    backing: Hsla,
    window: &mut Window,
) {
    for (corner, toward, radius) in [
        (bounds.origin, point(1f32, 1.), corners.top_left),
        (bounds.top_right(), point(-1., 1.), corners.top_right),
        (bounds.bottom_left(), point(1., -1.), corners.bottom_left),
        (bounds.bottom_right(), point(-1., -1.), corners.bottom_right),
    ] {
        if radius > Pixels::ZERO {
            cut(corner, toward, radius, backing, window);
        }
    }
}

fn paint_edge(
    bounds: Bounds<Pixels>,
    corners: Corners<Pixels>,
    edges: Edges<Pixels>,
    edge: Hsla,
    window: &mut Window,
) {
    let line = quad(
        bounds,
        corners,
        // Clear, but in the edge's own colour, so the border's inner antialiasing fades the edge
        // out instead of darkening it towards black, which made the curve look thinner and
        // dimmer than the straight edges it joins.
        edge.opacity(0.),
        edges,
        edge,
        BorderStyle::Solid,
    );
    window.paint_quad(line.corner_smoothing(1.));
}

/// Fills what lies outside the curve of the corner at `corner`, whose sheet opens towards
/// `toward` (1 or -1 on each axis). The cut runs along the middle of the edge, so the edge's own
/// antialiasing covers the cut's.
fn cut(
    corner: Point<Pixels>,
    toward: Point<f32>,
    radius: Pixels,
    backing: Hsla,
    window: &mut Window,
) {
    let middle = SHEET_EDGE / 2.;
    let mut curve: Vec<_> = ui::smooth_curve(radius - middle, SEGMENTS)
        .map(|(across, down)| {
            point(
                corner.x + (across + middle) * toward.x,
                corner.y + (down + middle) * toward.y,
            )
        })
        .collect();
    // A moving sidebar can end partway through a device pixel. Cover that entire
    // column, since rounding inward exposes a sliver of the page behind the cut.
    let scale = window.scale_factor();
    let x = (corner.x * toward.x * scale).floor() / scale * toward.x;
    let outer = point(x, corner.y);
    let (Some(low), Some(high)) = (curve.first().copied(), curve.last().copied()) else {
        return;
    };
    curve.extend([point(high.x, outer.y), outer, point(outer.x, low.y)]);
    let mut path = PathBuilder::fill();
    path.add_polygon(&curve, true);
    if let Ok(path) = path.build() {
        window.paint_path(path, backing);
    }
}
