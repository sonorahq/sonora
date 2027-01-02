use std::sync::Arc;

use gpui::prelude::*;
use gpui::{App, Bounds, Corners, Pixels, RenderImage, SharedString, Window, canvas, point, size};

use crate::artwork::Artwork;
use crate::metrics::snapped;

/// How gpui is told to ease a corner the way [`Smooth`](crate::Smooth) does.
const SQUIRCLE: f32 = 1.;

/// A wide picture that covers its box and shows the part of it that was chosen, as the
/// banner of a profile does. It draws nothing until a coarse version of the picture is there, so
/// whatever stands in for it lies beneath.
#[derive(IntoElement)]
pub struct Panorama {
    url: SharedString,
    width: Pixels,
    height: Pixels,
    place: f32,
    corners: Corners<Pixels>,
}

impl Panorama {
    pub fn new(url: impl Into<SharedString>, width: Pixels, height: Pixels) -> Self {
        Self {
            url: url.into(),
            width,
            height,
            place: 0.5,
            corners: Corners::default(),
        }
    }

    /// Loads the picture at `url` ahead. While a view calls this on every draw, a [`Panorama`] of it
    /// shows a coarse version at once.
    pub fn prepare(url: &str, window: &mut Window, cx: &mut App) {
        Artwork::prepare_wide(url, window, cx);
    }

    /// Which part of a picture that is larger than the box shows, from 0 for its top or left to 1
    /// for its bottom or right.
    pub fn place(mut self, place: f32) -> Self {
        self.place = place.clamp(0., 1.);
        self
    }

    /// Rounds each corner on its own, for a picture that fills only the top of a card.
    pub fn corners(mut self, corners: Corners<Pixels>) -> Self {
        self.corners = corners;
        self
    }
}

impl RenderOnce for Panorama {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            url,
            width,
            height,
            place,
            corners,
        } = self;
        let (width, height) = (snapped(width, window), snapped(height, window));
        let image = Artwork::panorama(&url, width, window, cx)
            .or_else(|| Artwork::sketch(&url, window, cx));
        laid(image, width, height, place, corners)
    }
}

/// The reeded glass that stands in for the banner of a person who has none, as the website draws it.
/// It has the colour of their picture, and is grey without one or when the picture is grey. Like
/// [`Panorama`] it draws nothing until it is ready.
#[derive(IntoElement)]
pub struct ReededGlass {
    name: SharedString,
    face: Option<SharedString>,
    width: Pixels,
    height: Pixels,
    corners: Corners<Pixels>,
}

impl ReededGlass {
    /// The glass of the person called `name` with the picture at the address `face`.
    pub fn new(
        name: impl Into<SharedString>,
        face: Option<impl Into<SharedString>>,
        width: Pixels,
        height: Pixels,
    ) -> Self {
        Self {
            name: name.into(),
            face: face.map(Into::into),
            width,
            height,
            corners: Corners::default(),
        }
    }

    /// Rounds each corner on its own, for a glass that fills only the top of a card.
    pub fn corners(mut self, corners: Corners<Pixels>) -> Self {
        self.corners = corners;
        self
    }
}

impl RenderOnce for ReededGlass {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (width, height) = (snapped(self.width, window), snapped(self.height, window));
        let area = size(width, height);
        let image = Artwork::glass(&self.name, self.face.as_deref(), area, window, cx);
        laid(image, width, height, 0.5, self.corners)
    }
}

/// A box that `image` covers with its part at `place`.
fn laid(
    image: Option<Arc<RenderImage>>,
    width: Pixels,
    height: Pixels,
    place: f32,
    corners: Corners<Pixels>,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Some(image) = image else {
                return;
            };
            let whole = image.size(0).map(|side| i32::from(side) as f32);
            let picture = covering(bounds, whole.width / whole.height, place);
            if let Err(error) =
                window.paint_smooth_image(bounds, picture, corners, SQUIRCLE, image, 0, false)
            {
                log::debug!("panorama: cannot draw a picture: {error:#}");
            }
        },
    )
    .flex_none()
    .w(width)
    .h(height)
}

/// Where a picture `aspect` times as wide as tall lies to cover `bounds` with the part at `place`.
fn covering(bounds: Bounds<Pixels>, aspect: f32, place: f32) -> Bounds<Pixels> {
    let width = bounds.size.width.max(bounds.size.height * aspect);
    let height = width / aspect;
    let left = (bounds.size.width - width) * 0.5;
    let top = (bounds.size.height - height) * place;
    Bounds::new(bounds.origin + point(left, top), size(width, height))
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    #[test]
    fn the_chosen_part_of_a_picture_covers_the_box() {
        let bounds = Bounds::new(point(px(10.), px(10.)), size(px(300.), px(100.)));
        for (aspect, place) in [(1., 0.), (1.6, 1.), (3., 0.4), (8., 0.4)] {
            let picture = covering(bounds, aspect, place);
            assert!(picture.left() <= bounds.left() && picture.right() >= bounds.right());
            assert!(picture.top() <= bounds.top() && picture.bottom() >= bounds.bottom());
        }
        assert_eq!(covering(bounds, 1., 0.).top(), bounds.top());
        assert_eq!(covering(bounds, 1., 1.).bottom(), bounds.bottom());
    }
}
