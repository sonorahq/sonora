use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, ImageSource, ObjectFit, Pixels, RenderImage, SharedString, SpringConfig,
    Stateful, Window, div, img, px, relative, white,
};

use crate::artwork::{outline, plate_ground};
use crate::emphasis::{Emphasis, Emphasized as _};
use crate::ground::ASPECT;
use crate::metrics::Text;
use crate::motion::{Glowing as _, PRESS_SCALE_CARD, Pressing as _, Sprung, mix, spring};
use crate::smooth::Smooth as _;
use crate::theme::ActiveTheme as _;

/// How far the name stands in from the side and from the bottom, in shares of the plate's height.
const INSET: (f32, f32) = (14. / 112., 11. / 112.);
/// The name's line in shares of its size, and how many lines a long one takes.
const LEADING: f32 = 20. / 15.;
const LINES: usize = 2;
/// How white the name is over the ground, which is dark in the light theme too.
const NAME: f32 = 0.96;
/// How much white the pointer lays over a plate.
const LIT: f32 = 0.08;
/// How a ground that had to be waited for comes in.
const ARRIVAL: SpringConfig = spring(0.25, 0.);
const ARRIVED: f32 = 1e-3;

/// How a plate waits for its ground.
struct Seat {
    /// How much of the ground shows, which is all of it when it was there from the first frame.
    shown: Sprung,
    /// The width the plate last had, in device pixels, and the one its ground is drawn for. The
    /// ground stretches with a plate that is changing its width and is drawn anew once it rests.
    width: u32,
    drawn: u32,
}

/// How tall a plate `width` wide stands.
pub(crate) fn plate_height(width: Pixels) -> Pixels {
    width / ASPECT
}

/// The look of a card that is a name on a ground of its own, see [`Card::plate`].
pub(crate) struct Plate {
    pub(crate) id: ElementId,
    pub(crate) name: SharedString,
    /// The picture the name stands on. Without one it stands on the light of the name.
    pub(crate) cover: Option<String>,
    pub(crate) width: Pixels,
    /// Whether it opens something and so answers the pointer.
    pub(crate) pressable: bool,
}

impl Plate {
    /// Dresses `base`, whose mouse handlers are all in place already.
    pub(crate) fn dress(
        self,
        base: Stateful<Div>,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let Self {
            id,
            name,
            cover,
            width,
            pressable,
        } = self;
        let theme = *cx.theme();
        let height = plate_height(width);
        // A plate is as round as a cover of the same width.
        let corner = theme.cover_radius(width);
        let (ground, shown) = ground(&id, &name, cover.as_deref(), width, window, cx);

        let plate = base
            .relative()
            .flex_none()
            .w(width)
            .h(height)
            .smooth(corner)
            // Only until the ground covers it, or its colour would show round the corners.
            .when(shown < 1., |this| this.bg(theme.secondary))
            .children(ground.map(|ground| {
                img(ImageSource::Render(ground))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .object_fit(ObjectFit::Fill)
                    .smooth(corner)
                    .opacity(shown)
            }))
            .child(outline(corner, |_, _| true));
        let (plate, lit) = match pressable {
            true => plate.glow_level(&id, false, 1., window, cx),
            false => (plate, 0.),
        };
        let plate = plate
            .when(lit > 0., |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .smooth(corner)
                        .bg(white().opacity(LIT * lit)),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(height * INSET.0)
                    .right(height * INSET.0)
                    .bottom(height * INSET.1)
                    .line_clamp(LINES)
                    .text_ellipsis()
                    .text_size(theme.text(Text::Heading))
                    .line_height(relative(LEADING))
                    .emphasis(Emphasis::Title)
                    .text_color(mix(theme.foreground, white().opacity(NAME), shown))
                    .child(name),
            );
        match pressable {
            true => plate.pressing(&id, PRESS_SCALE_CARD, window, cx),
            false => plate,
        }
    }
}

/// The ground of a plate `width` wide and how much of it shows.
fn ground(
    id: &ElementId,
    name: &SharedString,
    cover: Option<&str>,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> (Option<Arc<RenderImage>>, f32) {
    let wide = ((width / px(1.)) * window.scale_factor()).round().max(1.) as u32;
    let key = ElementId::NamedChild(Arc::new(id.clone()), "ground".into());
    let mut fresh = false;
    let seat = window.use_keyed_state(key, cx, |_, _| {
        fresh = true;
        Seat {
            shown: Sprung::at(0.),
            width: wide,
            drawn: wide,
        }
    });
    let drawn = seat.update(cx, |seat, _| {
        match seat.width == wide {
            true => seat.drawn = wide,
            false => {
                seat.width = wide;
                window.request_animation_frame();
            }
        }
        seat.drawn
    });
    let ground = plate_ground(name, cover, drawn, window, cx);
    let shown = seat.update(cx, |seat, cx| {
        let there = f32::from(u8::from(ground.is_some()));
        if fresh {
            seat.shown.jump(there);
        }
        seat.shown.follow(there, ARRIVAL, ARRIVED, window, cx)
    });
    (ground, shown)
}

/// The ground of `name` cut to a square `side` wide, for a row, or an empty square while it is drawn.
pub(crate) fn plate_thumb(
    name: &SharedString,
    side: Pixels,
    corner: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let wide = ((side * ASPECT / px(1.)) * window.scale_factor())
        .ceil()
        .max(1.) as u32;
    let ground = plate_ground(name, None, wide, window, cx);
    div()
        .relative()
        .flex_none()
        .size(side)
        .when_some(ground, |this, ground| {
            this.child(
                img(ImageSource::Render(ground))
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .smooth(corner),
            )
            .child(outline(corner, |_, _| true))
        })
}
