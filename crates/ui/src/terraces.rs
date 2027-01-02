use gpui::prelude::*;
use gpui::{App, Bounds, Hsla, Pixels, ShaderInstance, Window};

use crate::shader::Effect;

static TERRACES: Effect = Effect::new("sonora-terraces", include_str!("../shaders/terraces.wgsl"));

/// A plateau and the wide, soft terraces that fall away around it, under a low light in three related
/// colours. The plateau is even, since words go on it. It fills its positioned parent and is
/// opaque. An owner that springs the plateau, the light or the colours makes the terraces flow from
/// one arrangement to the next.
#[derive(IntoElement)]
pub struct Terraces {
    plateau: Bounds<Pixels>,
    corner: Pixels,
    colors: [Hsla; 3],
    ground: Hsla,
    light: f32,
    time: f32,
}

impl Terraces {
    /// Terraces around `plateau`, measured from the corner of the surface. The `colors` run from the
    /// deepest to the brightest.
    pub fn new(plateau: Bounds<Pixels>, colors: [Hsla; 3]) -> Self {
        Self {
            plateau,
            corner: Pixels::ZERO,
            colors,
            ground: Hsla::black(),
            light: 0.,
            time: 0.,
        }
    }

    /// How round the corners of the plateau are.
    pub fn corner(mut self, corner: Pixels) -> Self {
        self.corner = corner;
        self
    }

    /// The colour of the plateau. On a light one the terraces are tinted rather than lit.
    pub fn ground(mut self, ground: Hsla) -> Self {
        self.ground = ground;
        self
    }

    /// The angle the light falls from, in radians clockwise from the right.
    pub fn light(mut self, light: f32) -> Self {
        self.light = light;
        self
    }

    /// How many seconds the light has drifted. An animated owner advances it.
    pub fn time(mut self, time: f32) -> Self {
        self.time = time;
        self
    }
}

impl RenderOnce for Terraces {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let dark = f32::from(u8::from(self.ground.l < 0.5));
        let Bounds { origin, size } = self.plateau;
        let mut instance = ShaderInstance::at(self.time)
            .params(0, &[self.light, dark, self.corner.into()])
            .params(
                4,
                &[
                    origin.x.into(),
                    origin.y.into(),
                    size.width.into(),
                    size.height.into(),
                ],
            )
            .color(0, self.ground);
        for (index, color) in self.colors.into_iter().enumerate() {
            instance = instance.color(index + 1, color);
        }
        TERRACES.fill(instance, Pixels::ZERO)
    }
}
