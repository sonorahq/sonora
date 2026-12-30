use gpui::prelude::*;
use gpui::{Corners, Div, Hsla, Pixels, Window, div};

use crate::{smoothstep, snapped};

/// How many strips the blur fades in through. They cost nothing beyond a quad each, so more of
/// them only make the crossfade smoother.
const STRIPS: usize = 64;
/// How steeply a steep haze rises from the clear edge, as the exponent in `1 - (1 - t)^RISE`.
const RISE: f32 = 2.5;
/// How many times lighter the blur under the band's own is, and how many times sooner it reaches
/// full strength. Mixing only the frame with one wide blur leaves its hard edges showing at partial
/// strength halfway up the band, so a light blur takes them off first.
const LIGHT: f32 = 3.;
/// How many blurs a [`deepening_veil`] stacks.
const DEPTHS: usize = 4;

/// Which side of a veil holds the full blur. The other one is clear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VeilEdge {
    Top,
    Bottom,
}

/// How a veil's haze grows from its clear edge to its full one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VeilRamp {
    /// Starts near zero, so no line shows where the blur begins, and reaches working strength
    /// within the first half of the band, for chrome that has to stay readable over it.
    Steep,
    /// Starts and settles flat along a smoothstep, so no part of the band reads as where the
    /// haze begins, for a band that only has to let content pass behind something.
    Gentle,
}

impl VeilRamp {
    /// How strong the haze is `across` the band, from 0 at the clear edge to 1 at the full one.
    pub fn at(self, across: f32) -> f32 {
        let across = across.clamp(0., 1.);
        match self {
            Self::Steep => 1. - (1. - across).powf(RISE),
            Self::Gentle => smoothstep(across),
        }
    }
}

/// Whether backdrop blurs are drawn at all. `SONORA_BLUR=0` turns them off for a renderer that
/// cannot afford them, and every haze falls back to its flat colour.
pub fn effects() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("SONORA_BLUR").as_deref() != Ok("0"))
}

/// A band that blurs what passes under it, at full strength along `edge` and fading to nothing
/// across `height` along `ramp`, so chrome floating over content stays readable without a hard
/// line where the treatment stops. It fills its parent, which has to be `height` tall and `relative`.
///
/// The haze is two columns of strips: a light blur that reaches full strength early, and the
/// band's own blur over it, so what passes under softens before it fades rather than showing its
/// hard edges through a partial mix. The renderer blurs a run of consecutive backdrops once and
/// honours each one's opacity, so each column costs one blur pass a frame. Interleaving anything
/// between the strips of a column splits it into a pass each, which lags. With effects off there
/// is no blur to fade and the band is the plain colour instead. The Blur UI setting never reaches
/// it: a band is there to keep what floats over it readable, not for the look of it.
///
/// The two of `corners` along `edge` round the band, so one lying under a rounded window or sheet
/// stops at its curve rather than blurring what a see-through corner lets show.
pub fn veil(
    edge: VeilEdge,
    ramp: VeilRamp,
    height: Pixels,
    blur: Pixels,
    background: Hsla,
    corners: Corners<Pixels>,
    window: &Window,
) -> Div {
    let light = move |held: f32| ramp.at(held * LIGHT);
    let full = move |held: f32| ramp.at(held);
    let columns: [(Pixels, &dyn Fn(f32) -> f32); 2] = [(blur / LIGHT, &light), (blur, &full)];
    strips(edge, 0., height, &columns, background, corners, window)
}

/// A band like [`veil`]'s whose blur itself grows from nothing at the clear edge to `blur`, where
/// `veil` mixes one wide blur ever more into the sharp picture. A bright shape standing half in
/// the band goes out of focus bit by bit rather than smearing into a glow around its sharp half.
/// The blur is whole over the `held` share of the band at its full edge.
///
/// It stacks [`DEPTHS`] blurs, each twice as wide as the one before and coming in whole before
/// the next is half there, so it costs that many blur passes a frame.
pub fn deepening_veil(
    edge: VeilEdge,
    held: f32,
    height: Pixels,
    blur: Pixels,
    background: Hsla,
    corners: Corners<Pixels>,
    window: &Window,
) -> Div {
    let held = held.clamp(0., 1.);
    let ramps: Vec<_> = (0..DEPTHS)
        .map(|depth| {
            move |across: f32| match held >= 1. {
                true => 1.,
                false => depth_at(depth, across / (1. - held)),
            }
        })
        .collect();
    let columns: Vec<(Pixels, &dyn Fn(f32) -> f32)> = ramps
        .iter()
        .enumerate()
        .map(|(depth, ramp)| {
            let blur = blur / 2_f32.powi((DEPTHS - 1 - depth) as i32);
            (blur, ramp as &dyn Fn(f32) -> f32)
        })
        .collect();
    strips(edge, held, height, &columns, background, corners, window)
}

/// How much of the blur at `depth`, from 0 for the lightest, is there `across` a deepening band.
fn depth_at(depth: usize, across: f32) -> f32 {
    let step = 1. / (DEPTHS + 1) as f32;
    smoothstep(((across - step * depth as f32) / (step * 2.)).clamp(0., 1.))
}

/// The band behind [`veil`] and [`deepening_veil`]: a column of strips for each of `columns`, a
/// blur and how strong it is from 0 at the clear edge to 1 at the full one, laid in that order.
/// One strip covers the `held` share at the full edge.
fn strips(
    edge: VeilEdge,
    held: f32,
    height: Pixels,
    columns: &[(Pixels, &dyn Fn(f32) -> f32)],
    background: Hsla,
    corners: Corners<Pixels>,
    window: &Window,
) -> Div {
    let (lead, trail) = match edge {
        VeilEdge::Top => (corners.top_left, corners.top_right),
        VeilEdge::Bottom => (corners.bottom_left, corners.bottom_right),
    };
    let round = move |strip: Div| match edge {
        VeilEdge::Top => strip.rounded_tl(lead).rounded_tr(trail),
        VeilEdge::Bottom => strip.rounded_bl(lead).rounded_br(trail),
    };
    let radius = lead.max(trail);
    // Where the haze holds in full one strip does for all of it, and the rest share what is left.
    let held = height * held;
    let (from, to) = match edge {
        VeilEdge::Top => (held, height),
        VeilEdge::Bottom => (Pixels::ZERO, height - held),
    };
    let mut edges: Vec<Pixels> = (0..=STRIPS)
        .map(|slice| snapped(from + (to - from) * (slice as f32 / STRIPS as f32), window))
        .collect();
    if held > Pixels::ZERO {
        match edge {
            VeilEdge::Top => edges.insert(0, Pixels::ZERO),
            VeilEdge::Bottom => edges.push(snapped(height, window)),
        }
    }
    let end = edges[edges.len() - 1];
    // A strip clamps its radius to half its own height, so the strips along the edge merge
    // into one tall enough to carry the corner.
    if radius > Pixels::ZERO {
        let merged = snapped(radius * 2., window).min(end);
        match edge {
            VeilEdge::Top => {
                edges.retain(|at| *at == Pixels::ZERO || *at >= merged);
                edges.insert(1, merged);
            }
            VeilEdge::Bottom => {
                edges.retain(|at| *at <= end - merged || *at == end);
                edges.insert(edges.len() - 1, end - merged);
            }
        }
    }
    let rounded = match edge {
        VeilEdge::Top => 0,
        VeilEdge::Bottom => edges.len() - 2,
    };
    let column = |blur: Pixels, strength: &dyn Fn(f32) -> f32| {
        let strips = edges
            .windows(2)
            .enumerate()
            .filter_map(|(slice, span)| {
                let cut = span[1] - span[0];
                let across = (span[0] + cut / 2.) / height;
                let held = match edge {
                    VeilEdge::Top => 1. - across,
                    VeilEdge::Bottom => across,
                };
                (cut > Pixels::ZERO).then(|| {
                    div()
                        .flex_none()
                        .w_full()
                        .h(cut)
                        .when(slice == rounded, round)
                        .opacity(strength(held))
                        .backdrop_blur(blur)
                })
            })
            .collect::<Vec<_>>();
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .children(strips)
    };

    match effects() {
        true => div().absolute().inset_0().children(
            columns
                .iter()
                .map(|(blur, strength)| column(*blur, strength)),
        ),
        false => div().absolute().inset_0().map(round).bg(background),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deepening_band_never_mixes_a_wide_blur_into_a_sharp_picture() {
        for step in 0..=100 {
            let across = step as f32 / 100.;
            for depth in 1..DEPTHS {
                let under = depth_at(depth - 1, across);
                let over = depth_at(depth, across);
                assert!(over <= under);
                // a wider blur past its half finds the lighter one under it whole
                assert!(over <= 0.5 || under >= 0.999);
            }
        }
        assert_eq!(depth_at(0, 0.), 0.);
        assert_eq!(depth_at(DEPTHS - 1, 1.), 1.);
    }
}
