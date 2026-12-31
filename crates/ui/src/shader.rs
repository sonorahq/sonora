//! Effects written once in WGSL under `crates/ui/shaders`. Each source defines only
//! `fn shade(input: ShaderInput) -> vec4<f32>`, and GPUI wraps it in its prelude and runs it on
//! wgpu directly and on Metal and DirectX through naga's translation.

use std::sync::OnceLock;
use std::time::Duration;

use gpui::prelude::*;
use gpui::{App, Bounds, Corners, Pixels, Shader, ShaderInstance, ShaderSource, Window, canvas};

use crate::lattice::LATTICE;
use crate::visualizer::{GLOW_LINE, LINE};
use crate::waves::WAVES;

/// How long after its window opens the effects start compiling, which leaves the processor to
/// the first screen.
const SETTLE: Duration = Duration::from_secs(1);

/// Compiles every effect for `window` in the background shortly after it opens. The first frame
/// that draws an effect otherwise compiles it, and the window stands still for as long.
pub fn prepare_effects(window: &mut Window, cx: &mut App) {
    let executor = cx.background_executor().clone();
    let registered = cx.background_spawn(async move {
        executor.timer(SETTLE).await;
        let effects = [&WAVES, &LINE.effect, &GLOW_LINE.effect, &LATTICE];
        effects
            .into_iter()
            .filter_map(Effect::shader)
            .collect::<Vec<_>>()
    });
    window
        .spawn(cx, async move |cx| {
            let shaders = registered.await;
            cx.update(|window, cx| window.prepare_shaders(&shaders, cx))
                .ok();
        })
        .detach();
}

/// One WGSL effect, validated and registered with GPUI the first time it paints. A source that
/// fails validation is logged by GPUI once and then paints nothing.
pub(crate) struct Effect {
    label: &'static str,
    wgsl: &'static str,
    shader: OnceLock<Option<Shader>>,
}

impl Effect {
    pub(crate) const fn new(label: &'static str, wgsl: &'static str) -> Self {
        Self {
            label,
            wgsl,
            shader: OnceLock::new(),
        }
    }

    fn shader(&self) -> Option<Shader> {
        *self
            .shader
            .get_or_init(|| Shader::new(ShaderSource::new(self.label, self.wgsl)).ok())
    }

    /// Whether the source passes GPUI's validation.
    #[cfg(test)]
    pub(crate) fn valid(&self) -> bool {
        self.shader().is_some()
    }

    /// A child that fills its positioned parent with one instance of the effect, rounded by
    /// `radius`. The effect animates only by the instance's time, so an animated owner requests
    /// its own frames.
    pub(crate) fn fill(
        &'static self,
        instance: ShaderInstance,
        radius: Pixels,
    ) -> impl IntoElement {
        self.fill_with(radius, move |_| instance)
    }

    /// Like `fill`, but builds the instance once the bounds are known, for an effect whose
    /// parameters are measured from the surface it paints, such as a pointer position.
    pub(crate) fn fill_with(
        &'static self,
        radius: Pixels,
        instance: impl FnOnce(Bounds<Pixels>) -> ShaderInstance + 'static,
    ) -> impl IntoElement {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                if let Some(shader) = self.shader() {
                    window.paint_shader(bounds, Corners::all(radius), &shader, instance(bounds));
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// Paints one instance of the effect over `bounds` with square corners, for an owner that
    /// places its instances itself.
    pub(crate) fn paint(
        &self,
        bounds: Bounds<Pixels>,
        instance: ShaderInstance,
        window: &mut Window,
    ) {
        if let Some(shader) = self.shader() {
            window.paint_shader(bounds, Corners::default(), &shader, instance);
        }
    }
}
