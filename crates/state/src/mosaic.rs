use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use anyhow::{Context as _, Result, bail};
use futures::AsyncReadExt as _;
use gpui::http_client::{AsyncBody, HttpClient};
use gpui::{Context, Task};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use tokio::sync::Semaphore;

pub(crate) const TILES: usize = 4;

const TILE: u32 = 256;
const SIDE: u32 = TILE * 2;
const COLUMNS: u32 = 2;

/// Limits concurrent full-size decodes to one. Cover downloads wait outside this limit.
static BUILDS: Semaphore = Semaphore::const_new(1);

/// The last listing and the directory modification time that identifies it.
static ON_DISK: LazyLock<Mutex<Listing>> = LazyLock::new(|| Mutex::new(Listing::default()));

/// Serializes mosaic writes and the removal of superseded files.
static WRITES: Mutex<()> = Mutex::new(());

/// In-flight mosaic work keyed by the playlist it serves.
pub(crate) type Tasks = HashMap<String, Rc<Task<()>>>;

type Store<E> = fn(&mut E) -> &mut Tasks;
type Paint<E> = fn(&mut E, String, u32, Vec<String>, &mut Context<E>);

/// Directory timestamp and names from the last successful listing.
#[derive(Default)]
struct Listing {
    modified: Option<SystemTime>,
    cache: Arc<Cache>,
}

/// One listing of the mosaic directory, shared across every lookup in a playlist batch.
#[derive(Default)]
pub(crate) struct Cache {
    names: HashSet<String>,
}

impl Cache {
    pub(crate) fn cached(&self, id: &str, stamp: u32) -> Option<String> {
        let name = name(id, stamp);
        self.names
            .contains(&name)
            .then(|| located(&folder().join(name)))
    }

    /// External covers are usable as supplied. Mosaic covers must still be in the listing.
    pub(crate) fn available(&self, cover: &str) -> bool {
        let mosaic = cover
            .strip_prefix("file://")
            .map(Path::new)
            .and_then(|path| path.strip_prefix(folder()).ok());
        mosaic.is_none_or(|name| name.to_str().is_some_and(|name| self.names.contains(name)))
    }
}

/// Checks the directory once for a batch and refreshes the listing when its entries change.
pub(crate) fn cache() -> Arc<Cache> {
    let mut cached = ON_DISK.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = folder();
    let modified = fs::metadata(folder).and_then(|info| info.modified()).ok();
    if modified != cached.modified {
        *cached = match modified.and_then(|_| fs::read_dir(folder).ok()) {
            Some(entries) => Listing {
                modified,
                cache: Arc::new(Cache {
                    names: entries
                        .flatten()
                        .filter_map(|entry| entry.file_name().into_string().ok())
                        .collect(),
                }),
            },
            None => Listing::default(),
        };
    }
    cached.cache.clone()
}

/// Fetches covers once for a group. A superseded row is skipped even if other rows in its
/// batch are still waiting for the result.
pub(crate) fn fetch_covers<E: 'static>(
    io: &crate::Io,
    client: Arc<dyn music::MusicApi>,
    wanted: Vec<(String, u32)>,
    throttle: Option<&'static Semaphore>,
    store: Store<E>,
    apply: Paint<E>,
    cx: &mut Context<E>,
) -> Tasks {
    if wanted.is_empty() {
        return HashMap::new();
    }
    let ids: Vec<_> = wanted.iter().map(|(id, _)| id.clone()).collect();
    let keys = ids.clone();
    let task = Rc::new_cyclic(|batch| {
        let batch = batch.clone();
        io.load(
            async move {
                let _turn = match throttle {
                    Some(limit) => Some(limit.acquire().await?),
                    None => None,
                };
                Ok(client.playlist_cover_batch(&ids, TILES).await)
            },
            move |this, result, cx| {
                let Some(batch) = batch.upgrade() else { return };
                let mut covers = result
                    .unwrap_or_else(|error| {
                        log::warn!("mosaic: cannot read playlist covers: {error:#}");
                        Vec::new()
                    })
                    .into_iter();
                for (id, stamp) in wanted {
                    let result = covers.next();
                    let pending = store(this);
                    if !pending
                        .get(&id)
                        .is_some_and(|task| Rc::ptr_eq(task, &batch))
                    {
                        continue;
                    }
                    pending.remove(&id);
                    match result {
                        Some(Ok(covers)) => apply(this, id, stamp, covers, cx),
                        Some(Err(error)) => {
                            log::warn!("mosaic: cannot read playlist covers: {error:#}")
                        }
                        None => {}
                    }
                }
            },
            cx,
        )
    });
    keys.into_iter().map(|id| (id, task.clone())).collect()
}

/// Builds artwork for a playlist after its cover URLs arrive.
pub(crate) fn paint<E: 'static>(
    io: &crate::Io,
    id: String,
    stamp: u32,
    covers: Vec<String>,
    store: Store<E>,
    apply: fn(&mut E, &str, String),
    cx: &mut Context<E>,
) -> Rc<Task<()>> {
    let http = cx.http_client();
    let built_for = id.clone();
    Rc::new_cyclic(|task| {
        let task = task.clone();
        io.load(
            async move { build(http, &built_for, stamp, covers).await },
            move |this, result, cx| {
                let Some(task) = task.upgrade() else { return };
                let pending = store(this);
                if !pending
                    .get(&id)
                    .is_some_and(|active| Rc::ptr_eq(active, &task))
                {
                    return;
                }
                pending.remove(&id);
                match result {
                    Ok(cover) => {
                        apply(this, &id, cover);
                        cx.notify();
                    }
                    Err(error) => log::warn!("mosaic: cannot build playlist artwork: {error:#}"),
                }
            },
            cx,
        )
    })
}

fn folder() -> &'static Path {
    static PATH: LazyLock<PathBuf> = LazyLock::new(|| {
        dirs::cache_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("sonora")
            .join("mosaics")
    });
    PATH.as_path()
}

fn path(id: &str, stamp: u32) -> PathBuf {
    folder().join(name(id, stamp))
}

fn name(id: &str, stamp: u32) -> String {
    format!("{}-{stamp}.png", sanitised(id))
}

fn sanitised(id: &str) -> String {
    id.chars()
        .map(|letter| match letter.is_ascii_alphanumeric() {
            true => letter,
            false => '_',
        })
        .collect()
}

fn located(path: &Path) -> String {
    format!("file://{}", path.display())
}

pub(crate) async fn build(
    http: Arc<dyn HttpClient>,
    id: &str,
    stamp: u32,
    covers: Vec<String>,
) -> Result<String> {
    if covers.len() < TILES {
        bail!("cannot build a mosaic from {} covers", covers.len());
    }

    let mut tiles = Vec::with_capacity(TILES);
    for url in covers.iter().take(TILES) {
        let bytes = fetch(&http, url).await?;
        let _turn = BUILDS.acquire().await.context("cannot queue a mosaic")?;
        tiles.push(tokio::task::spawn_blocking(move || tile(&bytes)).await??);
    }

    let path = path(id, stamp);
    tokio::task::spawn_blocking(move || {
        let canvas = compose(&tiles);
        let _writing = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
        let parent = path.parent().context("cannot place the mosaic")?;
        fs::create_dir_all(parent).context("cannot create the mosaic cache")?;
        // A listing taken during the write must never see a half-written mosaic.
        let partial = path.with_extension("png.part");
        canvas
            .save_with_format(&partial, ImageFormat::Png)
            .context("cannot write the mosaic")?;
        fs::rename(&partial, &path).context("cannot write the mosaic")?;
        forget_older(&path);
        // A write in the same timestamp tick as the last listing leaves the folder time unchanged.
        *ON_DISK.lock().unwrap_or_else(PoisonError::into_inner) = Listing::default();

        Ok(located(&path))
    })
    .await?
}

/// Decodes a cover and cuts it down to one tile, so the full-size frame is gone before the
/// next cover is fetched.
fn tile(bytes: &[u8]) -> Result<RgbaImage> {
    let cover = image::load_from_memory(bytes).context("cannot decode a cover")?;

    Ok(fill(cover))
}

/// A cover cropped and scaled to fill one tile.
fn fill(cover: DynamicImage) -> RgbaImage {
    cover
        .resize_to_fill(TILE, TILE, FilterType::Triangle)
        .into_rgba8()
}

/// Lays the tiles, each already [`TILE`] square, out two by two.
fn compose(tiles: &[RgbaImage]) -> RgbaImage {
    let mut canvas = RgbaImage::new(SIDE, SIDE);
    for (index, tile) in tiles.iter().take(TILES).enumerate() {
        let slot = index as u32;
        image::imageops::replace(
            &mut canvas,
            tile,
            i64::from(slot % COLUMNS * TILE),
            i64::from(slot / COLUMNS * TILE),
        );
    }

    canvas
}

async fn fetch(http: &Arc<dyn HttpClient>, url: &str) -> Result<Vec<u8>> {
    let mut response = http
        .get(url, AsyncBody::empty(), true)
        .await
        .context("cannot fetch a cover")?;
    if !response.status().is_success() {
        bail!("a cover request answered {}", response.status());
    }

    let mut bytes = Vec::new();
    response
        .body_mut()
        .read_to_end(&mut bytes)
        .await
        .context("cannot read a cover")?;

    Ok(bytes)
}

/// Removes the mosaics older stamps left for the playlist whose current mosaic is `kept`. A
/// sanitised id holds no `-`, so the text before the last one names the playlist.
fn forget_older(kept: &Path) {
    let playlist = |path: &Path| {
        let name = path.file_name()?.to_str()?;
        Some(name.rsplit_once('-')?.0.to_owned())
    };
    let (Some(folder), Some(id)) = (kept.parent(), playlist(kept)) else {
        return;
    };
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path != kept && playlist(&path).as_deref() == Some(id.as_str()) {
            let _ = fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_never_escapes_the_cache_directory() {
        let built = path("../../etc/passwd", 4);

        assert_eq!(
            built.file_name().and_then(|name| name.to_str()),
            Some("______etc_passwd-4.png")
        );
    }

    fn solid(red: u8, green: u8, blue: u8) -> DynamicImage {
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            600,
            600,
            image::Rgba([red, green, blue, 255]),
        ))
    }

    fn quarters() -> RgbaImage {
        compose(&[
            fill(solid(255, 0, 0)),
            fill(solid(0, 255, 0)),
            fill(solid(0, 0, 255)),
            fill(solid(255, 255, 0)),
        ])
    }

    #[test]
    fn every_pixel_of_a_mosaic_is_opaque() {
        let canvas = quarters();

        assert!(canvas.pixels().all(|pixel| pixel.0[3] == 255));
    }

    #[test]
    fn the_seam_leaves_no_gap_between_tiles() {
        let canvas = quarters();
        let last = TILE - 1;

        assert_eq!(canvas.get_pixel(last, 0).0, [255, 0, 0, 255]);
        assert_eq!(canvas.get_pixel(TILE, 0).0, [0, 255, 0, 255]);
        assert_eq!(canvas.get_pixel(0, last).0, [255, 0, 0, 255]);
        assert_eq!(canvas.get_pixel(0, TILE).0, [0, 0, 255, 255]);
    }

    #[test]
    fn each_tile_fills_its_own_quarter() {
        let canvas = quarters();
        let mid = TILE / 2;

        assert_eq!(canvas.get_pixel(mid, mid).0, [255, 0, 0, 255]);
        assert_eq!(canvas.get_pixel(TILE + mid, mid).0, [0, 255, 0, 255]);
        assert_eq!(canvas.get_pixel(mid, TILE + mid).0, [0, 0, 255, 255]);
        assert_eq!(
            canvas.get_pixel(TILE + mid, TILE + mid).0,
            [255, 255, 0, 255]
        );
    }
}
