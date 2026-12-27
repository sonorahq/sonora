use std::f32::consts::FRAC_1_SQRT_2;

use gpui::{Pixels, Styled};

/// How much further along each edge a smooth corner starts than a round one, as a share of its
/// radius. It is the reach gpui draws a fully smoothed corner with.
const REACH: f32 = 0.528_665;

/// Corners that ease into the edges beside them instead of turning into an arc at once.
///
/// Every rounded rectangle takes its radius from here rather than from `rounded`, so that shapes
/// laid over one another share one curve. The radius stays the size the corner has to the eye, and
/// a corner that fills half of its element is a true arc, so capsules and circles stay what they
/// are. The window's own corners, and whatever fills them, keep `rounded`, since the compositor
/// cuts those along an arc.
pub trait Smooth: Styled + Sized {
    fn smooth(self, radius: Pixels) -> Self {
        self.rounded(radius).squircle()
    }

    fn smooth_t(self, radius: Pixels) -> Self {
        self.rounded_t(radius).squircle()
    }

    fn smooth_b(self, radius: Pixels) -> Self {
        self.rounded_b(radius).squircle()
    }

    fn smooth_l(self, radius: Pixels) -> Self {
        self.rounded_l(radius).squircle()
    }

    fn smooth_r(self, radius: Pixels) -> Self {
        self.rounded_r(radius).squircle()
    }

    fn smooth_tl(self, radius: Pixels) -> Self {
        self.rounded_tl(radius).squircle()
    }

    fn smooth_tr(self, radius: Pixels) -> Self {
        self.rounded_tr(radius).squircle()
    }

    fn smooth_bl(self, radius: Pixels) -> Self {
        self.rounded_bl(radius).squircle()
    }

    fn smooth_br(self, radius: Pixels) -> Self {
        self.rounded_br(radius).squircle()
    }
}

impl<E: Styled> Smooth for E {}

/// The outline of a smooth corner of `radius` for a shape drawn as a path, in `segments` straight
/// pieces. Each point says how far it stands from the corner along the one edge and along the
/// other, from where the curve leaves the second edge to where it meets the first. The shape has
/// to have room for the whole curve, which `gpui` would otherwise tighten.
pub fn smooth_curve(
    radius: Pixels,
    segments: usize,
) -> impl DoubleEndedIterator<Item = (Pixels, Pixels)> {
    let extent = radius * (1. + REACH);
    let inset = (1. - FRAC_1_SQRT_2) / (1. + REACH);
    let power = -2. * (1. - inset).log2();
    let stand = move |share: f32| extent * (1. - share.max(0.).powf(power));

    (0..=segments).map(move |step| {
        let angle = std::f32::consts::FRAC_PI_2 * step as f32 / segments as f32;
        (stand(angle.cos()), stand(angle.sin()))
    })
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn a_smooth_curve_starts_past_the_radius_and_crosses_the_diagonal_with_the_arc() {
        let radius = px(20.);
        let points: Vec<_> = smooth_curve(radius, 16).collect();
        let near = |a: Pixels, b: Pixels| (a - b).abs() < px(0.01);

        let (first, middle, last) = (points[0], points[8], points[16]);
        assert!(near(first.0, Pixels::ZERO) && near(first.1, radius * (1. + REACH)));
        assert!(near(last.1, Pixels::ZERO) && near(last.0, radius * (1. + REACH)));
        assert!(near(middle.0, radius * (1. - FRAC_1_SQRT_2)) && near(middle.0, middle.1));
    }
}
