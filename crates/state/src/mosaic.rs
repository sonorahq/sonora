use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use anyhow::{Context as _, Result, bail};
use futures::AsyncReadExt as _;
use gpui::http_client::{AsyncBody, HttpClient};
use gpui::{Context, Task};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use music::ItemId;
use tokio::sync::Semaphore;

pub(crate) const TILES: usize = 4;

const TILE: u32 = 256;
const SIDE: u32 = TILE * 2;
const COLUMNS: u32 = 2;

/// How long after the folder last changed a listing of it serves one batch only. A change in the
/// same tick as the listing leaves the folder's time as it was, and the coarsest filesystems keep
/// that time to two seconds.
const SETTLING: Duration = Duration::from_secs(2);

/// Limits concurrent full-size decodes to one. Cover downloads wait outside this limit.
static BUILDS: Semaphore = Semaphore::const_new(1);

/// The last listing worth keeping for the next batch.
static ON_DISK: Mutex<Option<Listing>> = Mutex::new(None);

/// Serializes mosaic writes and the removal of superseded files.
static WRITES: Mutex<()> = Mutex::new(());

/// In-flight mosaic work keyed by the playlist it serves.
pub(crate) type Tasks = HashMap<ItemId, Rc<Task<()>>>;

type Store<E> = fn(&mut E) -> &mut Tasks;
type Paint<E> = fn(&mut E, ItemId, u32, Vec<String>, &mut Context<E>);

/// A listing of the mosaic folder, which holds while the folder's time stays `modified`.
struct Listing {
    modified: SystemTime,
    cache: Arc<Cache>,
}

/// One look at the mosaic folder, shared across every lookup in a playlist batch.
pub(crate) struct Cache {
    folder: PathBuf,
    /// The names the folder held, or `None` when it could not be listed, so each lookup checks
    /// its own file instead.
    names: Option<HashSet<String>>,
}

impl Cache {
    pub(crate) fn cached(&self, id: &ItemId, stamp: u32) -> Option<String> {
        let name = name(id.as_str(), stamp);
        self.holds(&name).then(|| located(&self.folder.join(name)))
    }

    /// External covers are usable as supplied. Mosaic covers must still be on disk.
    pub(crate) fn available(&self, cover: &str) -> bool {
        let mosaic = cover
            .strip_prefix("file://")
            .map(Path::new)
            .and_then(|path| path.strip_prefix(&self.folder).ok());
        mosaic.is_none_or(|name| name.to_str().is_some_and(|name| self.holds(name)))
    }

    fn holds(&self, name: &str) -> bool {
        match &self.names {
            Some(names) => names.contains(name),
            None => self.folder.join(name).is_file(),
        }
    }
}

/// Checks the directory once for a batch and refreshes the listing when its entries change.
pub(crate) fn cache() -> Arc<Cache> {
    let mut held = ON_DISK.lock().unwrap_or_else(PoisonError::into_inner);
    look(folder(), &mut held, SystemTime::now())
}

/// Looks at `folder` at `now`, reusing the listing `held` while the folder's time still matches
/// it. A listing taken too soon after the folder changed to trust its time serves this batch
/// alone.
fn look(folder: &Path, held: &mut Option<Listing>, now: SystemTime) -> Arc<Cache> {
    let modified = match fs::metadata(folder).and_then(|info| info.modified()) {
        Ok(modified) => modified,
        Err(error) => return unlisted(folder, held, error),
    };
    if let Some(listing) = held.as_ref().filter(|listing| listing.modified == modified) {
        return listing.cache.clone();
    }
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return unlisted(folder, held, error),
    };
    let names = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    let cache = Arc::new(Cache {
        folder: folder.to_path_buf(),
        names: Some(names),
    });
    let settled = now
        .duration_since(modified)
        .is_ok_and(|age| age >= SETTLING);
    *held = settled.then(|| Listing {
        modified,
        cache: cache.clone(),
    });
    cache
}

/// The cache for a folder `error` kept from being listed: one holding nothing when the folder is
/// not there, and otherwise one that checks each file itself. Nothing is kept for next time.
fn unlisted(folder: &Path, held: &mut Option<Listing>, error: io::Error) -> Arc<Cache> {
    *held = None;
    let names = match error.kind() {
        io::ErrorKind::NotFound => Some(HashSet::new()),
        _ => {
            log::debug!("mosaic: cannot list the cache folder: {error}");
            None
        }
    };
    Arc::new(Cache {
        folder: folder.to_path_buf(),
        names,
    })
}

/// Fetches covers once for a group. A superseded row is skipped even if other rows in its
/// batch are still waiting for the result.
pub(crate) fn fetch_covers<E: 'static>(
    io: &crate::Io,
    client: Arc<dyn music::MusicApi>,
    wanted: Vec<(ItemId, u32)>,
    throttle: Option<&'static Semaphore>,
    store: Store<E>,
    apply: Paint<E>,
    cx: &mut Context<E>,
) -> Tasks {
    if wanted.is_empty() {
        return HashMap::new();
    }
    let ids: Vec<String> = wanted.iter().map(|(id, _)| id.to_string()).collect();
    let keys = wanted.clone();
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
    keys.into_iter().map(|(id, _)| (id, task.clone())).collect()
}

/// Builds artwork for a playlist after its cover URLs arrive.
pub(crate) fn paint<E: 'static>(
    io: &crate::Io,
    id: ItemId,
    stamp: u32,
    covers: Vec<String>,
    store: Store<E>,
    apply: fn(&mut E, &ItemId, String),
    cx: &mut Context<E>,
) -> Rc<Task<()>> {
    let http = cx.http_client();
    let built_for = id.clone();
    Rc::new_cyclic(|task| {
        let task = task.clone();
        io.load(
            async move { build(http, built_for.as_str(), stamp, covers).await },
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
        *ON_DISK.lock().unwrap_or_else(PoisonError::into_inner) = None;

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

    /// A mosaic deleted within the tick its folder was listed in leaves the folder's time as it
    /// was, and is still not found on the next look.
    #[cfg(unix)]
    #[test]
    fn a_mosaic_deleted_as_its_folder_is_listed_is_not_found_again() {
        let folder = tempfile::tempdir().unwrap();
        let mosaic = folder.path().join(name("playlist", 4));
        fs::write(&mosaic, b"png").unwrap();
        let changed = fs::metadata(folder.path()).unwrap().modified().unwrap();
        let mut held = None;
        let first = look(folder.path(), &mut held, changed);
        assert!(first.cached(&ItemId::provider("playlist"), 4).is_some());

        fs::remove_file(&mosaic).unwrap();
        let handle = fs::File::open(folder.path()).unwrap();
        handle.set_modified(changed).unwrap();
        let later = look(folder.path(), &mut held, changed + Duration::from_secs(60));
        assert_eq!(later.cached(&ItemId::provider("playlist"), 4), None);
    }

    /// A folder that is there but cannot be listed still finds the mosaics in it.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_listed_is_checked_file_by_file() {
        use std::os::unix::fs::PermissionsExt as _;

        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(name("playlist", 4)), b"png").unwrap();
        let mode = |mode| fs::set_permissions(folder.path(), fs::Permissions::from_mode(mode));
        mode(0o300).unwrap();
        let cache = look(folder.path(), &mut None, SystemTime::now());
        let found = cache.cached(&ItemId::provider("playlist"), 4);
        mode(0o700).unwrap();
        assert!(found.is_some());
    }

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
