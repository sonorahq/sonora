//! The blurred copies of covers, drawn while a large cover still loads.

use super::cache::ArtworkKey;
use super::decode::scaled;
use fast_image_resize::FilterType;
use gpui::RenderImage;
use image::{DynamicImage, Frame, RgbaImage, imageops};
use std::collections::HashMap;
use std::sync::Arc;

const SOFT_SIGMA: f32 = 1.6;
/// The longest side a softened cover is blurred at. It only stands in, blurred, for a cover
/// still loading, so a copy this small drawn larger looks the same, and costs a fraction of
/// a full decode to blur, hold and upload.
const SOFT_EDGE: u32 = 256;

/// The covers a decoder thread is softening, each under the number of the job that brings it,
/// so each is softened once and a job a `clear` gave up on never settles a later one.
#[derive(Default)]
pub(super) struct Softening {
    jobs: HashMap<ArtworkKey, u64>,
    /// The number the last job started under, which a clear never takes back.
    last: u64,
}

impl Softening {
    /// Starts a job for `key` and returns its number, or `None` while one is already under way.
    pub(super) fn start(&mut self, key: &ArtworkKey) -> Option<u64> {
        if self.jobs.contains_key(key) {
            return None;
        }
        self.last += 1;
        self.jobs.insert(key.clone(), self.last);
        Some(self.last)
    }

    /// Whether `job` is the one `key` still waits for, which it then stops waiting for.
    pub(super) fn finish(&mut self, key: &ArtworkKey, job: u64) -> bool {
        let current = self.jobs.get(key) == Some(&job);
        if current {
            self.jobs.remove(key);
        }
        current
    }

    /// Gives up on every job under way, whatever they bring.
    pub(super) fn clear(&mut self) {
        self.jobs.clear();
    }
}

/// A softened copy of every frame of `image`, scaled down to `SOFT_EDGE` before it is blurred.
/// Runs on a decoder thread.
pub(super) fn blurred(image: &RenderImage) -> Option<Arc<RenderImage>> {
    let frames: Vec<Frame> = (0..image.frame_count())
        .filter_map(|index| {
            let size = image.size(index);
            let width = size.width.0.max(0) as u32;
            let height = size.height.0.max(0) as u32;
            let bytes = image.as_bytes(index)?.to_vec();
            let whole = RgbaImage::from_raw(width, height, bytes)?;

            Some(Frame::from_parts(
                imageops::fast_blur(&shrunk(whole, SOFT_EDGE), SOFT_SIGMA),
                0,
                0,
                image::Delay::from_saturating_duration(image.frame_duration(index)),
            ))
        })
        .collect();
    if frames.len() != image.frame_count() {
        return None;
    }

    Some(Arc::new(RenderImage::new(frames)))
}

/// `image` scaled down to fit `edge` on its longer side, or as it is when it already fits.
fn shrunk(image: RgbaImage, edge: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    let longer = width.max(height);
    if longer <= edge {
        return image;
    }
    let fit = |side: u32| ((u64::from(side) * u64::from(edge)) / u64::from(longer)).max(1) as u32;
    let whole = [0, 0, width, height];
    scaled(
        &DynamicImage::ImageRgba8(image),
        whole,
        fit(width),
        fit(height),
        FilterType::Bilinear,
    )
    .into_rgba8()
}

#[cfg(test)]
mod tests {
    use super::super::decode::Picture;
    use super::*;
    use gpui::Resource;
    use std::path::Path;

    /// A blur the cache gave up on in a clear, landing after a new one for the same cover
    /// started, neither stores its copy nor takes the new job's place.
    #[test]
    fn a_blur_given_up_in_a_clear_leaves_the_next_one_alone() {
        let cover = Resource::Path(Arc::from(Path::new("/cover.png")));
        let key: ArtworkKey = (Picture::Cover(cover), 64);
        let mut softening = Softening::default();
        let given_up = softening.start(&key).unwrap();
        assert_eq!(softening.start(&key), None);

        softening.clear();
        let current = softening.start(&key).unwrap();
        assert!(!softening.finish(&key, given_up));
        assert_eq!(softening.start(&key), None);
        assert!(softening.finish(&key, current));
        assert!(softening.start(&key).is_some());
    }
}
