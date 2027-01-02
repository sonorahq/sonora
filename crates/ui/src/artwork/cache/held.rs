//! The covers the cache holds, counted by size and by when each was last drawn. The cache sees
//! them only through [`Held`], so the count of bytes and the list of edges stay in step with them.

use super::ArtworkKey;
use crate::artwork::decode::{ANIMATED, Picture, WIDE};
use gpui::{ImageCacheError, ImageId, RenderImage, Window};
use std::collections::{HashMap, HashSet};
use std::ops::RangeBounds;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

/// What a load left behind.
pub(super) enum Cover {
    Drawable(Arc<RenderImage>),
    /// The load failed. It is `lost` when it was to bring back a cover the GPU lost, which gets
    /// one more try.
    Failed {
        error: ImageCacheError,
        lost: bool,
    },
}

impl Cover {
    /// The picture to draw, or the error of the load that was to bring it.
    pub(super) fn loaded(&self) -> Loaded {
        match self {
            Self::Drawable(image) => Ok(image.clone()),
            Self::Failed { error, .. } => Err(error.clone()),
        }
    }

    pub(super) fn image(&self) -> Option<&Arc<RenderImage>> {
        match self {
            Self::Drawable(image) => Some(image),
            Self::Failed { .. } => None,
        }
    }

    /// Whether the pixels were left to a GPU that `window` cannot draw them from.
    fn is_gone(&self, window: &Window) -> bool {
        self.image()
            .is_some_and(|image| window.image_is_lost(image))
    }

    fn is_among(&self, drawn: &HashSet<ImageId>) -> bool {
        self.image().is_some_and(|image| drawn.contains(&image.id))
    }
}

struct Cached {
    cover: Cover,
    /// What the pixels take, on the GPU alone as well.
    bytes: usize,
    used: Instant,
}

impl Cached {
    fn new(cover: Cover) -> Self {
        Self {
            bytes: cover.image().map_or(0, |image| image_bytes(image)),
            cover,
            used: Instant::now(),
        }
    }
}

/// How much [`Held::stale`] leaves in the cache.
pub(super) struct Keep<'a> {
    pub(super) bytes: usize,
    pub(super) items: usize,
    /// How long a cover stays once nothing draws it, even when there is room for it.
    pub(super) idle: Option<Duration>,
    /// How many of the covers drawn last stay in any case.
    pub(super) newest: usize,
    /// What is on screen, which always stays.
    pub(super) drawn: &'a HashSet<ImageId>,
}

/// The covers in the cache, with the edges each picture is held at listed apart, so a lookup by
/// picture alone reads its few entries rather than every one.
#[derive(Default)]
pub(super) struct Held {
    items: HashMap<ArtworkKey, Cached>,
    edges: HashMap<Picture, Vec<u32>>,
    bytes: usize,
}

impl Held {
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn bytes(&self) -> usize {
        self.bytes
    }

    pub(super) fn keys(&self) -> impl Iterator<Item = &ArtworkKey> {
        self.items.keys()
    }

    /// Whether any decode of `picture` is held, at whatever edge.
    pub(super) fn holds_cover(&self, picture: &Picture) -> bool {
        self.edges.contains_key(picture)
    }

    /// The cover at `key`, which `window` may be unable to draw. See [`Held::shown_by`].
    pub(super) fn get(&self, key: &ArtworkKey) -> Option<&Cover> {
        self.items.get(key).map(|cached| &cached.cover)
    }

    /// The cover at `key`, unless the GPU lost it for `window`.
    pub(super) fn shown_by(&self, key: &ArtworkKey, window: &Window) -> Option<&Cover> {
        self.get(key).filter(|cover| !cover.is_gone(window))
    }

    /// Counts the cover at `key` as drawn now.
    pub(super) fn touch(&mut self, key: &ArtworkKey) {
        if let Some(cached) = self.items.get_mut(key) {
            cached.used = Instant::now();
        }
    }

    /// Counts every cover in `drawn` as drawn now.
    pub(super) fn touch_all(&mut self, drawn: &HashSet<ImageId>) {
        let now = Instant::now();
        for cached in self.items.values_mut() {
            if cached.cover.is_among(drawn) {
                cached.used = now;
            }
        }
    }

    /// Puts what the first load of a cover brought into the cache. One loaded again belongs to
    /// [`Held::replace_lost`].
    pub(super) fn insert(&mut self, key: ArtworkKey, loaded: Loaded) {
        self.put(
            key,
            match loaded {
                Ok(image) => Cover::Drawable(image),
                Err(error) => Cover::Failed { error, lost: false },
            },
        );
    }

    /// Puts what loading a cover again brought in the place of the one the GPU lost, which it
    /// answers for the caller to free.
    pub(super) fn replace_lost(
        &mut self,
        key: ArtworkKey,
        loaded: Loaded,
    ) -> Option<Arc<RenderImage>> {
        let cover = match loaded {
            Ok(image) => Cover::Drawable(image),
            Err(error) => Cover::Failed { error, lost: true },
        };
        self.put(key, cover)?.image().cloned()
    }

    fn put(&mut self, key: ArtworkKey, cover: Cover) -> Option<Cover> {
        let cached = Cached::new(cover);
        self.bytes = self.bytes.saturating_add(cached.bytes);
        let (picture, edge) = key.clone();
        let Some(replaced) = self.items.insert(key, cached) else {
            self.edges.entry(picture).or_default().push(edge);
            return None;
        };
        self.bytes = self.bytes.saturating_sub(replaced.bytes);
        Some(replaced.cover)
    }

    pub(super) fn remove(&mut self, key: &ArtworkKey) -> Option<Cover> {
        let cached = self.items.remove(key)?;
        self.bytes = self.bytes.saturating_sub(cached.bytes);
        if let Some(edges) = self.edges.get_mut(&key.0) {
            edges.retain(|edge| *edge != key.1);
            if edges.is_empty() {
                self.edges.remove(&key.0);
            }
        }
        Some(cached.cover)
    }

    /// Swaps each picture for what `moved` answers, and leaves those it answers nothing for. The
    /// covers count as much as before, since the pixels only change their place.
    pub(super) fn swap(
        &mut self,
        mut moved: impl FnMut(&ArtworkKey, &RenderImage) -> Option<Arc<RenderImage>>,
    ) {
        for (key, cached) in &mut self.items {
            if let Cover::Drawable(image) = &mut cached.cover
                && let Some(swapped) = moved(key, image)
            {
                *image = swapped;
            }
        }
    }

    /// The covers that failed to load again after the GPU lost them.
    pub(super) fn lost(&self) -> Vec<ArtworkKey> {
        self.items
            .iter()
            .filter(|(_, cached)| matches!(cached.cover, Cover::Failed { lost: true, .. }))
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The edge of the largest decode of `picture` that `window` can draw and that can stand in
    /// for one at `edge`.
    pub(super) fn stand_in(&self, picture: &Picture, edge: u32, window: &Window) -> Option<u32> {
        self.edges
            .get(picture)?
            .iter()
            .copied()
            .filter(|held| {
                near(*held, edge)
                    && self
                        .shown_by(&(picture.clone(), *held), window)
                        .is_some_and(|cover| cover.image().is_some())
            })
            .max()
    }

    /// The covers to let go, the one drawn longest ago first, until what is left fits `keep`.
    /// It is the only judge of what goes, so nothing on screen is ever dropped.
    pub(super) fn stale(&self, keep: Keep) -> Vec<ArtworkKey> {
        let mut ages: Vec<(&ArtworkKey, &Cached)> = self.items.iter().collect();
        ages.sort_unstable_by_key(|(_, cached)| cached.used);
        let (mut bytes, mut items) = (self.bytes, ages.len());
        ages.truncate(items.saturating_sub(keep.newest));

        let mut stale = Vec::new();
        for (key, cached) in ages {
            let idle = keep.idle.is_some_and(|idle| cached.used.elapsed() > idle);
            if !idle && bytes <= keep.bytes && items <= keep.items {
                break;
            }
            if cached.cover.is_among(keep.drawn) {
                continue;
            }
            stale.push(key.clone());
            bytes = bytes.saturating_sub(cached.bytes);
            items -= 1;
        }
        stale
    }

    pub(super) fn count(&self, range: impl RangeBounds<usize>) -> usize {
        self.items
            .values()
            .filter(|cached| range.contains(&cached.bytes))
            .count()
    }
}

/// Whether a decode at `held` may stand in for one at `edge`: the same shape, square or wide,
/// and the same still or animated mode, at no less than half the size.
fn near(held: u32, edge: u32) -> bool {
    let flags = WIDE | ANIMATED;
    held & flags == edge & flags && held & !flags >= (edge & !flags) / 2
}

pub(super) fn image_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .filter_map(|frame| image.as_bytes(frame))
        .fold(0, |bytes, frame| bytes.saturating_add(frame.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Resource;
    use image::{Frame, RgbaImage};

    /// A still decode never stands in for an animated one, or the other way around.
    #[test]
    fn animation_sets_decodes_apart_from_stills() {
        assert!(!near(64 | ANIMATED, 64));
        assert!(!near(64, 64 | ANIMATED));
        assert!(near(128 | ANIMATED, 64 | ANIMATED));
    }

    /// What a cover of the tests takes.
    const COVER: usize = 4 * 4 * 4;

    fn key(index: u32) -> ArtworkKey {
        let url = format!("https://covers.test/{index}.jpg");
        (Picture::Cover(Resource::Uri(url.into())), 64)
    }

    /// Five covers, the first drawn 50 seconds ago and each later one ten seconds after it, with
    /// the ids of their pictures.
    fn five() -> (Held, Vec<ImageId>) {
        let mut held = Held::default();
        let ids = (0..5)
            .map(|index| {
                let image = Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(4, 4))]));
                let id = image.id;
                held.insert(key(index), Ok(image));
                let age = Duration::from_secs(50 - 10 * u64::from(index));
                held.items.get_mut(&key(index)).unwrap().used = Instant::now() - age;
                id
            })
            .collect();
        (held, ids)
    }

    #[test]
    fn the_covers_drawn_longest_ago_go_until_the_rest_fits() {
        let (held, _) = five();
        let nothing = HashSet::new();
        let roomy = || Keep {
            bytes: usize::MAX,
            items: usize::MAX,
            idle: None,
            newest: 1,
            drawn: &nothing,
        };
        assert!(held.stale(roomy()).is_empty());
        let bytes = COVER * 3;
        assert_eq!(held.stale(Keep { bytes, ..roomy() }), [key(0), key(1)]);
        assert_eq!(
            held.stale(Keep {
                items: 4,
                ..roomy()
            }),
            [key(0)]
        );
        let idle = Some(Duration::from_secs(25));
        assert_eq!(
            held.stale(Keep { idle, ..roomy() }),
            [key(0), key(1), key(2)]
        );
        let kept = Keep {
            idle,
            newest: 4,
            ..roomy()
        };
        assert_eq!(held.stale(kept), [key(0)]);
    }

    /// Whatever draws a cover without asking for it, as a replayed view does, would be left with
    /// a hole, so not even a cache far past its budget lets it go.
    #[test]
    fn a_cover_on_screen_is_never_let_go() {
        let (held, ids) = five();
        let drawn = HashSet::from([ids[0], ids[2]]);
        let keep = Keep {
            bytes: 0,
            items: 0,
            idle: Some(Duration::ZERO),
            newest: 0,
            drawn: &drawn,
        };
        assert_eq!(held.stale(keep), [key(1), key(3), key(4)]);
    }
}
