//! The one cache every cover is drawn from: what loads, what is held and when it goes.
//!
//! A cover's pixels are freed first and the cover itself later. Once a frame drew it the GPU holds
//! the pixels too, so [`settle_artwork_cache`] frees the ones in memory. `views::Root` calls it a
//! few seconds after a page came up, and the cache does while covers pour in and on every sweep.
//! The covers nothing draws go when the cache outgrows its budget or on the sweep after they were
//! idle for `IDLE`, and [`on_covers_freed`] then lets the app return that memory to the system.

mod held;

use super::MAX_SAMPLE_EDGE;
use super::decode::{
    ArtworkResourceLoader, ArtworkSource, Decoded, PALETTE_EDGE, Picture, load_cover, resource,
};
use super::decoder::on_decoder;
use super::prefetch::{PREFETCH_REACH, note_missed, prefetching};
use super::soften::{Softening, blurred};
use crate::palette::CoverPalette;
use gpui::AppContext as _;
use gpui::{
    App, Entity, Global, ImageCache, ImageCacheError, ImageId, RenderImage, Resource, SharedString,
    Task, WeakEntity, Window,
};
use held::{Cover, Held, Keep, image_bytes};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What the cache trims back to at the least. The budget grows to one screenful of the
/// largest window a cover was drawn in, plus the `PREFETCH_REACH` laid out past both of its
/// edges, so a HiDPI grid never trims what it shows or is about to.
const CACHE_BYTES: usize = 16 * 1024 * 1024;
const CACHE_ITEMS: usize = 256;
/// How many times its budget the cache may grow to while a scroll pulls covers in, so turning
/// back finds them decoded. At 2560 by 1440 that is up to 59 MB, most of it on the GPU alone.
const CACHE_SLACK: usize = 2;
/// How many of the covers drawn last stay however long nothing draws them, about one page.
const KEEP_ITEMS: usize = 32;
/// How long any other cover stays once nothing draws it.
const IDLE: Duration = Duration::from_secs(30);
const ORPHAN: Duration = Duration::from_secs(20);
const SWEEP: Duration = Duration::from_secs(30);
/// How many softened covers are kept. Only the cover waiting on its large art is drawn
/// soft, so two cover the current track and a skip back.
const SOFT_ITEMS: usize = 2;
const SMALL_BYTES: usize = 64 * 1024;
const BIG_BYTES: usize = 256 * 1024;
const MAX_PENDING: usize = 8;
/// How many of the `MAX_PENDING` loads a prefetched cover may take, so a cover on screen always
/// finds a free one.
pub(super) const PREFETCH_PENDING: usize = MAX_PENDING / 2;
/// How many cover palettes are kept. Each one is two colours, so the map costs
/// nothing beside the frames, and holding them past an eviction is what keeps a
/// button its colour while its cover is decoded again.
const TINT_ITEMS: usize = 4096;

pub(super) type ArtworkKey = (Picture, u32);

thread_local! {
    /// Moves whenever covers leave the cache. See [`artwork_departures`].
    static DEPARTURES: Cell<u64> = const { Cell::new(0) };
}

/// A softened copy of a cover and when it was last drawn.
struct Soft {
    image: Arc<RenderImage>,
    used: Instant,
}

pub(super) struct ArtworkCache {
    held: Held,
    /// The bytes decoded since covers last gave their pixels to the GPU.
    fresh: usize,
    pending: HashMap<ArtworkKey, Instant>,
    soft: HashMap<ArtworkKey, Soft>,
    softening: Softening,
    /// The palette of every cover decoded this run, kept apart from the frames
    /// so an eviction never costs a button its colour.
    tints: HashMap<Picture, CoverPalette>,
    /// The size in bytes of the largest window a cover was drawn in, which sets the budget.
    screen: usize,
    /// Whether a trim waits for the frame being drawn to end.
    trimming: bool,
    /// Whether the sweep runs. It does only while it has something to do, so it never wakes an
    /// idle app, or one closed to the tray.
    sweeping: bool,
    freed: Option<Freed>,
    this: WeakEntity<Self>,
}

/// Runs after the cache dropped covers.
type Freed = Rc<dyn Fn(&mut App)>;

struct Installed(Entity<ArtworkCache>);

impl Global for Installed {}

impl ArtworkCache {
    fn new(this: WeakEntity<Self>) -> Self {
        Self {
            held: Held::default(),
            fresh: 0,
            pending: HashMap::new(),
            soft: HashMap::new(),
            softening: Softening::default(),
            tints: HashMap::new(),
            screen: 0,
            trimming: false,
            sweeping: false,
            freed: None,
            this,
        }
    }

    pub(super) fn entity(cx: &mut App) -> Entity<Self> {
        if cx.try_global::<Installed>().is_none() {
            let cache = cx.new(|cx| Self::new(cx.weak_entity()));
            cx.set_global(Installed(cache));
        }
        cx.global::<Installed>().0.clone()
    }

    fn insert(
        &mut self,
        resource: ArtworkKey,
        decoded: Result<Decoded, ImageCacheError>,
        cx: &mut App,
    ) {
        if let Ok(decoded) = &decoded
            && !self.tints.contains_key(&resource.0)
        {
            self.trim_tints();
            self.tints.insert(resource.0.clone(), decoded.palette);
        }
        let image = decoded.map(|decoded| decoded.image);
        self.fresh += image.as_ref().map_or(0, |image| image_bytes(image));
        // A cover is only loaded while it is held when the window that asked cannot draw it.
        match self.held.get(&resource).is_some() {
            true => {
                if let Some(lost) = self.held.replace_lost(resource, image) {
                    cx.drop_image(lost, None);
                }
            }
            false => self.held.insert(resource, image),
        }

        self.trim(cx);
        self.arm_sweep(cx);
    }

    /// Drops the palettes of covers no longer held, once the map has grown past
    /// its cap. Scrolling through more art than that pays one pass.
    fn trim_tints(&mut self) {
        if self.tints.len() < TINT_ITEMS {
            return;
        }
        let held = &self.held;
        self.tints.retain(|resource, _| held.holds_cover(resource));
    }

    /// Sweeps the cache every `SWEEP` while it holds or waits on anything, and stops once it is
    /// empty.
    fn arm_sweep(&mut self, cx: &mut App) {
        if self.sweeping {
            return;
        }
        self.sweeping = true;
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(SWEEP).await;
                let busy = this.update(cx, |this, cx| {
                    this.sweep(cx);
                    this.sweeping = this.busy();
                    this.sweeping
                });
                if !busy.unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Whether the cache holds or waits on anything a sweep could let go of.
    fn busy(&self) -> bool {
        !self.held.is_empty() || !self.pending.is_empty() || !self.soft.is_empty()
    }

    /// What the cache trims back to: `CACHE_BYTES`, or one screenful of the largest window and
    /// its prefetched reach when that is more.
    fn budget(&self) -> usize {
        let reach = (self.screen as f32 * PREFETCH_REACH * 2.) as usize;
        CACHE_BYTES.max(self.screen + reach)
    }

    /// Whether the cache holds more than it may.
    fn is_over(&self) -> bool {
        self.held.bytes() > self.budget() * CACHE_SLACK
            || self.held.len() > CACHE_ITEMS * CACHE_SLACK
    }

    /// Once enough was decoded, frees the pixels the GPU holds as well and lets go of the covers
    /// drawn longest ago until the cache is back inside its budget. It waits for the frame being
    /// drawn, since only a finished one tells which covers are on screen.
    fn trim(&mut self, cx: &mut App) {
        if self.trimming || !(self.is_over() || self.fresh > CACHE_BYTES) {
            return;
        }
        self.trimming = true;
        let this = self.this.clone();
        cx.defer(move |cx| {
            this.update(cx, |this, cx| {
                this.trimming = false;
                let drawn = this.settle(cx);
                if this.is_over() {
                    this.shrink(&drawn, None, 1, cx);
                }
            })
            .ok();
        });
    }

    /// Goes back to the budget, less what nothing drew for `idle`. The `newest` covers and those
    /// `drawn` stay.
    fn shrink(
        &mut self,
        drawn: &HashSet<ImageId>,
        idle: Option<Duration>,
        newest: usize,
        cx: &mut App,
    ) {
        let stale = self.held.stale(Keep {
            bytes: self.budget(),
            items: CACHE_ITEMS,
            idle,
            newest,
            drawn,
        });
        self.release(stale, cx);
    }

    /// Drops `covers`: their frames, their tiles in the GPU atlas and the copies the asset cache
    /// keeps. None of them may be on screen, since a view that replays asks for no cover and one
    /// that draws again would find its cover gone.
    fn release(&mut self, covers: Vec<ArtworkKey>, cx: &mut App) {
        if covers.is_empty() {
            return;
        }
        note_departure();
        for key in covers {
            let cover = self.held.remove(&key);
            forget_asset(&key, cx);
            if let Some(image) = cover.as_ref().and_then(Cover::image) {
                cx.drop_image(image.clone(), None);
            }
        }
        self.tell_freed(cx);
    }

    /// Runs what waits for covers to be freed.
    fn tell_freed(&self, cx: &mut App) {
        if let Some(freed) = self.freed.clone() {
            freed(cx);
        }
    }

    /// Lets go of every decoded cover and softened copy at once, keeping only the palettes, for
    /// an app with no window left to draw them in.
    fn clear(&mut self, cx: &mut App) {
        for key in std::mem::take(&mut self.pending).into_keys() {
            forget_asset(&key, cx);
        }
        for (key, soft) in std::mem::take(&mut self.soft) {
            self.drop_soft(&key, soft, cx);
        }
        self.softening.clear();
        self.release(self.held.keys().cloned().collect(), cx);
    }

    /// Frees a softened copy, unless it is the sharp cover that stood in for a failed blur and
    /// the cache still holds that one.
    fn drop_soft(&self, key: &ArtworkKey, soft: Soft, cx: &mut App) {
        let sharp = self.held.get(key).and_then(Cover::image);
        if sharp.is_none_or(|sharp| sharp.id != soft.image.id) {
            cx.drop_image(soft.image, None);
        }
    }

    /// Lets go of the covers that failed to load again after the GPU lost them, so they get one
    /// more try, since a computer that wakes up may have no network yet.
    fn retry_lost(&mut self, cx: &mut App) {
        let lost = self.held.lost();
        if !lost.is_empty() {
            self.release(lost, cx);
            cx.refresh_windows();
        }
    }

    /// Counts every cover the windows show as drawn now, since a view that replays asks for none
    /// of its covers, and frees the pixels of all the GPU holds as well. Answers what is on screen.
    fn settle(&mut self, cx: &mut App) -> HashSet<ImageId> {
        let drawn: HashSet<ImageId> = cx.drawn_images().into_iter().collect();
        self.fresh = 0;
        self.held.touch_all(&drawn);
        self.held.swap(|key, image| {
            let moved = cx.move_image_to_atlas(image)?;
            forget_asset(key, cx);
            Some(moved)
        });
        let now = Instant::now();
        for soft in self.soft.values_mut() {
            if drawn.contains(&soft.image.id) {
                soft.used = now;
            }
        }
        drawn
    }

    /// The softened copy of the cover at `resource` and `edge`, once one is made.
    pub(super) fn prepared(
        &mut self,
        resource: &Picture,
        edge: u32,
        soft: bool,
    ) -> Option<Arc<RenderImage>> {
        if !soft {
            return None;
        }
        let soft = self.soft.get_mut(&(resource.clone(), edge))?;
        soft.used = Instant::now();
        Some(soft.image.clone())
    }

    /// Returns the image to draw, or none while a decoder thread prepares its softened copy. A
    /// cover whose pixels only the GPU holds is loaded again to be softened.
    pub(super) fn prepare(
        &mut self,
        resource: &Picture,
        edge: u32,
        soft: bool,
        image: Arc<RenderImage>,
        cx: &mut App,
    ) -> Option<Arc<RenderImage>> {
        if !soft {
            return Some(image);
        }
        let key = (resource.clone(), edge);
        let job = self.softening.start(&key)?;
        let sharp = image.clone();
        let reload = match (resource, image.as_bytes(0)) {
            (Picture::Cover(cover), None) => Some(load_cover(cover.clone(), edge, cx)),
            _ => None,
        };
        let softening = async move {
            let image = match reload {
                Some(reload) => reload.await.ok()?.image,
                None => image,
            };
            on_decoder(move |_| blurred(&image)).await
        };
        let this = self.this.clone();
        cx.spawn(async move |cx| {
            let softened = softening.await.flatten().unwrap_or(sharp);
            this.update(cx, |this, cx| this.softened(key, job, softened, cx))
                .ok();
        })
        .detach();
        None
    }

    /// Stores the softened copy, or the sharp cover when the blur failed, and redraws if the
    /// cache still expects it from this `job`.
    fn softened(&mut self, key: ArtworkKey, job: u64, image: Arc<RenderImage>, cx: &mut App) {
        if !self.softening.finish(&key, job) {
            return;
        }
        if self.soft.len() >= SOFT_ITEMS {
            for (key, soft) in std::mem::take(&mut self.soft) {
                self.drop_soft(&key, soft, cx);
            }
        }
        cx.refresh_windows();
        self.soft.insert(
            key,
            Soft {
                image,
                used: Instant::now(),
            },
        );
        self.arm_sweep(cx);
    }

    fn sweep(&mut self, cx: &mut App) {
        if cx.windows().is_empty() {
            self.clear(cx);
            return;
        }
        let drawn = self.settle(cx);
        self.retry_lost(cx);
        let held = self.held.len();
        let abandoned: Vec<ArtworkKey> = self
            .pending
            .iter()
            .filter(|(_, started)| started.elapsed() > ORPHAN)
            .map(|(resource, _)| resource.clone())
            .collect();

        for key in &abandoned {
            self.pending.remove(key);
            forget_asset(key, cx);
        }

        self.shrink(&drawn, Some(IDLE), KEEP_ITEMS, cx);
        let faded: Vec<ArtworkKey> = self
            .soft
            .iter()
            .filter(|(_, soft)| soft.used.elapsed() > IDLE)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &faded {
            if let Some(soft) = self.soft.remove(key) {
                self.drop_soft(key, soft, cx);
            }
        }
        if !faded.is_empty() {
            self.tell_freed(cx);
        }

        let tiny = self.held.count(..SMALL_BYTES);
        let small = self.held.count(SMALL_BYTES..BIG_BYTES);
        let big = self.held.count(BIG_BYTES..);

        log::debug!(
            "artwork: {} held / {} KiB, dropped {}, abandoned {}, waiting {}, soft {}, sizes {tiny}/{small}/{big}",
            self.held.len(),
            self.held.bytes() / 1024,
            held - self.held.len(),
            abandoned.len(),
            self.pending.len(),
            self.soft.len()
        );
    }
}

impl ImageCache for ArtworkCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.load_at(&Picture::Cover(resource.clone()), 0, window, cx)
    }
}

impl ArtworkCache {
    fn reap_pending(&mut self, window: &mut Window, cx: &mut App) {
        let pending: Vec<ArtworkKey> = self.pending.keys().cloned().collect();
        for key in pending {
            let source = ArtworkSource {
                picture: key.0.clone(),
                edge: key.1,
            };
            let Some(value) = window.use_asset::<ArtworkResourceLoader>(&source, cx) else {
                continue;
            };
            self.pending.remove(&key);
            self.insert(key, value, cx);
        }
    }

    /// The cover at `edge`, or `None` while it loads, after which the view being drawn draws
    /// again.
    pub(super) fn load_at(
        &mut self,
        resource: &Picture,
        edge: u32,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = (resource.clone(), edge);
        self.held.touch(&key);
        if let Some(cover) = self.held.shown_by(&key, window) {
            return Some(cover.loaded());
        }
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let screen =
            (viewport.width.as_f32() * viewport.height.as_f32() * scale * scale) as usize * 4;
        self.screen = self.screen.max(screen);

        let room = match prefetching() {
            true => PREFETCH_PENDING,
            false => MAX_PENDING,
        };
        if !self.pending.contains_key(&key) && self.pending.len() >= room {
            self.reap_pending(window, cx);
            if self.pending.len() >= room {
                return None;
            }
        }

        let source = ArtworkSource {
            picture: resource.clone(),
            edge,
        };
        let Some(value) = window.use_asset::<ArtworkResourceLoader>(&source, cx) else {
            self.pending.insert(key, Instant::now());
            self.arm_sweep(cx);
            return None;
        };

        let image = value.clone().map(|decoded| decoded.image);
        self.pending.remove(&key);
        self.insert(key, value, cx);
        Some(image)
    }

    /// The picture held for `resource` at exactly `edge`, without loading it.
    pub(super) fn exact(
        &self,
        resource: &Picture,
        edge: u32,
        window: &Window,
    ) -> Option<Arc<RenderImage>> {
        let key = (resource.clone(), edge);
        self.held.shown_by(&key, window)?.image().cloned()
    }

    /// Whether `window` can draw a cover at `edge` without waiting on a load, counting a failed
    /// load, which draws the placeholder, and a stand-in at a nearby edge.
    pub(super) fn holds(&self, resource: &Picture, edge: u32, soft: bool, window: &Window) -> bool {
        let key = (resource.clone(), edge);
        match soft {
            true => {
                self.soft.contains_key(&key)
                    || matches!(self.held.get(&key), Some(Cover::Failed { .. }))
            }
            false => {
                self.held.shown_by(&key, window).is_some()
                    || self.held.stand_in(resource, edge, window).is_some()
            }
        }
    }

    /// The picture `window` draws a cover at `edge` from now, or none while it loads or after it
    /// failed.
    pub(super) fn drawn(
        &self,
        resource: &Picture,
        edge: u32,
        soft: bool,
        window: &Window,
    ) -> Option<&RenderImage> {
        let key = (resource.clone(), edge);
        if soft {
            return self.soft.get(&key).map(|soft| &*soft.image);
        }
        let cover = self.held.shown_by(&key, window).or_else(|| {
            let edge = self.held.stand_in(resource, edge, window)?;
            self.held.get(&(key.0, edge))
        })?;
        cover.image().map(|image| &**image)
    }

    /// The largest decode the cache holds of the same cover at no less than half of `edge`, to
    /// draw while the one at `edge` loads. A resize that moves a cover to the next edge step
    /// keeps it on screen instead of flashing the skeleton.
    pub(super) fn stand_in(
        &mut self,
        resource: &Picture,
        edge: u32,
        window: &Window,
    ) -> Option<Arc<RenderImage>> {
        let held = self.held.stand_in(resource, edge, window)?;
        let key = (resource.clone(), held);
        self.held.touch(&key);
        self.held.get(&key)?.image().cloned()
    }
}

/// Lets go of the copy of a cover the asset cache keeps, so it can load again.
fn forget_asset((picture, edge): &ArtworkKey, cx: &mut App) {
    cx.remove_asset::<ArtworkResourceLoader>(&ArtworkSource {
        picture: picture.clone(),
        edge: *edge,
    });
}

/// The palette of a cover the artwork cache has already decoded, or none while
/// it has not been drawn yet. Nothing is decoded here, so the colours land on
/// the frame the cover appears and never before it.
pub fn cover_palette(url: &str, cx: &App) -> Option<CoverPalette> {
    let installed = cx.try_global::<Installed>()?;
    let cover = Picture::Cover(resource(url.to_owned()));

    installed.0.read(cx).tints.get(&cover).copied()
}

/// The palette of the cover at `url` without keeping its pixels. A cover the cache has
/// drawn answers from its stored palette, and any other is decoded at `PALETTE_EDGE`,
/// which is plenty for a hue count and costs a fraction of the full-size frame.
pub(crate) fn sample_palette(url: SharedString, cx: &mut App) -> Task<CoverPalette> {
    if let Some(palette) = cover_palette(&url, cx) {
        return Task::ready(palette);
    }
    let load = load_cover(resource(url), PALETTE_EDGE, cx);

    cx.background_spawn(async move {
        load.await
            .map(|decoded| decoded.palette)
            .unwrap_or_default()
    })
}

pub fn artwork_usage(cx: &App) -> Option<(usize, usize)> {
    let installed = cx.try_global::<Installed>()?;
    let cache = installed.0.read(cx);
    let soft_bytes: usize = cache
        .soft
        .values()
        .map(|soft| image_bytes(&soft.image))
        .sum();
    Some((
        cache.held.len() + cache.soft.len(),
        cache.held.bytes() + soft_bytes,
    ))
}

/// Drops every decoded cover with its tiles in the GPU atlas, and every softened copy, keeping
/// only the cover palettes. For when the last window closes and Sonora stays in the tray: the
/// covers decode again from the disk cache when a window opens.
pub fn clear_artwork_cache(cx: &mut App) {
    let Some(installed) = cx.try_global::<Installed>() else {
        return;
    };
    let cache = installed.0.clone();
    cache.update(cx, |cache, cx| cache.clear(cx));
}

/// Frees the pixels of the covers on screen, which the GPU holds as well. The cache does this now
/// and then by itself, so call it only when a page has just come to rest.
pub fn settle_artwork_cache(cx: &mut App) {
    let Some(installed) = cx.try_global::<Installed>() else {
        return;
    };
    let cache = installed.0.clone();
    cache.update(cx, |cache, cx| cache.settle(cx));
}

/// Sets what runs each time the cache dropped covers, for the app to give their memory back to
/// the system. The call must not reach into the cache.
pub fn on_covers_freed(cx: &mut App, freed: impl Fn(&mut App) + 'static) {
    ArtworkCache::entity(cx).update(cx, |cache, _| cache.freed = Some(Rc::new(freed)));
}

/// The ground of the plate called `name`, on the picture at `cover` when it has one, for drawing
/// `width` pixels wide. Until that width is drawn it answers one of about the same size to stretch,
/// and nothing when there is none.
pub(crate) fn plate_ground(
    name: &SharedString,
    cover: Option<&str>,
    width: u32,
    window: &mut Window,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    let picture = Picture::Ground {
        name: name.clone(),
        cover: cover.map(|cover| resource(cover.to_owned())),
    };
    let width = width.clamp(1, MAX_SAMPLE_EDGE);
    let cache = ArtworkCache::entity(cx);
    cache.update(cx, |cache, cx| {
        match cache.load_at(&picture, width, window, cx) {
            Some(drawn) => drawn.ok(),
            None => {
                if prefetching() {
                    note_missed(&picture, width);
                }
                cache.stand_in(&picture, width, window)
            }
        }
    })
}

/// Counts the times covers left the cache. A prefetch that found every cover ready finds them
/// ready again until it moves.
pub(crate) fn artwork_departures() -> u64 {
    DEPARTURES.get()
}

fn note_departure() {
    DEPARTURES.set(DEPARTURES.get().wrapping_add(1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::prelude::*;
    use gpui::{img, px};
    use image::{Frame, RgbaImage};

    struct Shown(Arc<RenderImage>);

    impl gpui::Render for Shown {
        fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
            img(self.0.clone()).size(px(16.))
        }
    }

    /// A cover only the GPU holds is no cover to a window that cannot draw from there, and a load
    /// that fails to bring it back gets exactly one more.
    #[gpui::test]
    fn a_cover_the_gpu_lost_counts_as_missing(cx: &mut gpui::TestAppContext) {
        let picture = Picture::Cover(resource("https://covers.test/lost.jpg"));
        let key = (picture.clone(), 64);
        let image = Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(16, 16))]));
        let cache = cx.update(ArtworkCache::entity);
        cx.update(|cx| {
            cache.update(cx, |cache, cx| {
                let decoded = Decoded {
                    image: image.clone(),
                    palette: CoverPalette::default(),
                };
                cache.insert(key.clone(), Ok(decoded), cx);
            });
        });
        let shown = |window: &mut Window, cx: &mut App| {
            let cache = cache.read(cx);
            [
                cache.holds(&picture, 64, false, window),
                cache.holds(&picture, 128, false, window),
                cache.drawn(&picture, 64, false, window).is_some(),
            ]
        };

        let first = cx.add_window(|_, _| Shown(image.clone()));
        cx.run_until_parked();
        cx.update(settle_artwork_cache);
        assert_eq!(
            first.update(cx, |_, window, cx| shown(window, cx)).unwrap(),
            [true; 3]
        );
        drop(image);
        let other = Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(1, 1))]));
        let second = cx.add_window(|_, _| Shown(other));
        assert_eq!(
            second
                .update(cx, |_, window, cx| shown(window, cx))
                .unwrap(),
            [false; 3]
        );

        let fail = |cx: &mut gpui::TestAppContext| {
            cx.update(|cx| {
                cache.update(cx, |cache, cx| {
                    let offline = ImageCacheError::Asset("offline".into());
                    cache.insert(key.clone(), Err(offline), cx);
                    cache.retry_lost(cx);
                    cache.held.get(&key).is_some()
                })
            })
        };
        assert!(!fail(cx), "the failed load is let go for another");
        assert!(fail(cx), "the second failure stays");
    }
}
