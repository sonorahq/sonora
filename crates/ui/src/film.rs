//! Plays an animated WebP that ships with the app, such as a recording of the app itself.
//!
//! `img` keeps every frame of an animation decoded and uploaded, which for a recording of a few
//! seconds is over a gigabyte. [`Film`] decodes a frame shortly before it is due and lets go of it
//! once the next one shows.

use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::prelude::*;
use gpui::{
    App, Context, ElementId, ImageSource, ObjectFit, Pixels, RenderImage, StyleRefinement, Task,
    Window, div, img,
};
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder as _, Frame, ImageError};

use crate::artwork::bgra;
use crate::smooth::Smooth as _;

/// How many frames wait decoded for their turn.
const AHEAD: usize = 2;
/// How far a film may fall behind before it goes on from where it is instead of catching up.
const LATE: Duration = Duration::from_millis(250);

/// A recording that plays over and over for as long as it is drawn, and starts over when it comes
/// back. It covers the box its caller gives it. Under reduced motion it shows a single frame.
#[derive(IntoElement)]
pub struct Film {
    id: ElementId,
    webp: &'static [u8],
    still: usize,
    radius: Pixels,
    style: StyleRefinement,
}

impl Film {
    pub fn new(id: impl Into<ElementId>, webp: &'static [u8]) -> Self {
        Self {
            id: id.into(),
            webp,
            still: 0,
            radius: Pixels::ZERO,
            style: StyleRefinement::default(),
        }
    }

    /// The number of the frame that stands for the whole film under reduced motion. All frames before it
    /// are decoded first, so an early one shows sooner.
    pub fn still(mut self, frame: usize) -> Self {
        self.still = frame;
        self
    }

    pub fn corner_radius(mut self, radius: Pixels) -> Self {
        self.radius = radius;
        self
    }
}

impl Styled for Film {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Film {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            id,
            webp,
            still,
            radius,
            style,
        } = self;
        let reel = window.use_keyed_state(id, cx, |_, cx| Reel::new(webp, still, cx));
        let shown = reel.read(cx).shown.clone();
        let mut film = div().when_some(shown, |this, frame| {
            this.child(
                img(ImageSource::Render(frame))
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .smooth(radius),
            )
        });
        film.style().refine(&style);
        film
    }
}

/// The running part of a film: the frame on screen and the task that brings the next one.
struct Reel {
    shown: Option<Arc<RenderImage>>,
    /// The frame before, kept until the next one so nothing on screen still draws it.
    spent: Option<Arc<RenderImage>>,
    _playing: Task<()>,
}

impl Reel {
    fn new(webp: &'static [u8], still: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|film, cx| {
            for frame in [film.shown.take(), film.spent.take()].into_iter().flatten() {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        let moving = !cx.reduce_motion();
        let mut frames = decoded(webp, if moving { None } else { Some(still) });
        let playing = cx.spawn(async move |film, cx| {
            let mut due = Instant::now();
            while let Some((frame, lasts)) = frames.next().await {
                let now = Instant::now();
                match due.checked_duration_since(now) {
                    Some(early) => cx.background_executor().timer(early).await,
                    None if now - due > LATE => due = now,
                    None => {}
                }
                due += lasts;
                if film.update(cx, |film, cx| film.show(frame, cx)).is_err() {
                    return;
                }
            }
        });
        Self {
            shown: None,
            spent: None,
            _playing: playing,
        }
    }

    fn show(&mut self, frame: Arc<RenderImage>, cx: &mut Context<Self>) {
        let before = self.shown.replace(frame);
        if let Some(old) = std::mem::replace(&mut self.spent, before) {
            cx.drop_image(old, None);
        }
        cx.notify();
    }
}

/// Decodes `webp` on a thread of its own, which waits while enough frames are ready and ends once
/// nobody takes them. With `only` it hands out that single frame.
fn decoded(
    webp: &'static [u8],
    only: Option<usize>,
) -> mpsc::Receiver<(Arc<RenderImage>, Duration)> {
    let (mut sender, receiver) = mpsc::channel(AHEAD);
    let started = std::thread::Builder::new()
        .name("film".into())
        .spawn(move || {
            let mut send = |frame: Frame| {
                let lasts = Duration::from(frame.delay());
                let mut pixels = frame.into_buffer();
                bgra(&mut pixels);
                let image = Arc::new(RenderImage::new(vec![Frame::new(pixels)]));
                futures::executor::block_on(futures::SinkExt::send(&mut sender, (image, lasts)))
                    .is_ok()
            };
            let mut round = || -> Result<bool, ImageError> {
                let mut frames = WebPDecoder::new(Cursor::new(webp))?.into_frames();
                if let Some(only) = only {
                    if let Some(frame) = frames.nth(only) {
                        send(frame?);
                    }
                    return Ok(false);
                }
                let mut any = false;
                for frame in frames {
                    any = send(frame?);
                    if !any {
                        break;
                    }
                }
                Ok(any)
            };
            loop {
                match round() {
                    Ok(true) => {}
                    Ok(false) => return,
                    Err(error) => {
                        log::warn!("film: cannot decode a recording: {error}");
                        return;
                    }
                }
            }
        });
    if let Err(error) = started {
        log::warn!("film: cannot start a decoder: {error}");
    }
    receiver
}
