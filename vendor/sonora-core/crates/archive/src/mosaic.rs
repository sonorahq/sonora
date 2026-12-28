//! The cover of a playlist that has none: the covers of its first four albums side by side, kept in
//! the cache folder under the playlist and a stamp of what it held. The list of an artist's songs
//! gets one the same way, out of as many covers as differ.

use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use std::{fs, io};

use anyhow::{Context as _, Result, bail};
use futures::{StreamExt as _, stream};
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, RgbaImage};
use music::ItemId;
use tokio::sync::Semaphore;

/// How many covers a mosaic is made of.
pub const TILES: usize = 4;

const TILE: u32 = 256;
const SIDE: u32 = TILE * 2;

/// The most covers read in search of [`TILES`] that differ.
const TRIED: usize = 12;
/// The side covers are scaled down to for telling whether two are the same picture, and how far
/// their colours may be apart on average.
const GLANCE: u32 = 8;
const ALIKE: u32 = 6;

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

/// A listing of the mosaic folder, which holds while the folder's time stays `modified`.
struct Listing {
    modified: SystemTime,
    cache: Arc<Cache>,
}

/// One look at the mosaic folder, shared across every lookup in a playlist batch.
pub struct Cache {
    folder: PathBuf,
    /// The names the folder held, or `None` when it could not be listed, so each lookup checks
    /// its own file instead.
    names: Option<HashSet<String>>,
}

impl Cache {
    /// Where the mosaic of the playlist `id` with this `stamp` lies, when it was built before.
    pub fn cached(&self, id: &ItemId, stamp: u32) -> Option<String> {
        let name = name(id.as_str(), stamp);
        self.holds(&name).then(|| located(&self.folder.join(name)))
    }

    /// External covers are usable as supplied. Mosaic covers must still be on disk.
    pub fn available(&self, cover: &str) -> bool {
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
pub fn cache() -> Arc<Cache> {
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

/// Builds the mosaic of the playlist `id` out of its first covers and returns where it lies, as a
/// `file://` address. `fetch` reads one cover, through whatever client the app has.
pub async fn build<F>(
    id: &str,
    stamp: u32,
    covers: Vec<String>,
    fetch: impl Fn(String) -> F,
) -> Result<String>
where
    F: Future<Output = Result<Vec<u8>>>,
{
    if covers.len() < TILES {
        bail!("cannot build a mosaic from {} covers", covers.len());
    }

    let mut tiles = Vec::with_capacity(TILES);
    for url in covers.into_iter().take(TILES) {
        let bytes = fetch(url).await?;
        let _turn = BUILDS.acquire().await.context("cannot queue a mosaic")?;
        tiles.push(tokio::task::spawn_blocking(move || tile(&bytes)).await??);
    }

    let path = path(id, stamp);
    tokio::task::spawn_blocking(move || keep(&compose(&tiles), &path)).await?
}

/// The picture for the list `key` names: the first four of `covers` that look different, or fewer
/// when there are no more. Releases often share one picture under addresses of their own, so the
/// pictures are compared. A single one is not a mosaic, and its own address comes back. A cover that
/// cannot be read is passed over.
pub async fn collage<F>(
    key: &str,
    covers: Vec<String>,
    fetch: impl Fn(String) -> F,
) -> Result<String>
where
    F: Future<Output = Result<Vec<u8>>>,
{
    let mut hasher = DefaultHasher::new();
    covers.hash(&mut hasher);
    let path = path(key, hasher.finish() as u32);
    if path.is_file() {
        return Ok(located(&path));
    }

    let mut covers = pin!(
        stream::iter(covers.into_iter().take(TRIED))
            .map(|url| {
                let read = fetch(url.clone());
                async move { (url, read.await) }
            })
            .buffered(TILES)
    );
    let mut found: Vec<Tried> = Vec::new();
    while found.len() < TILES
        && let Some((url, read)) = covers.next().await
    {
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) => {
                log::debug!("mosaic: passing over a cover: {error:#}");
                continue;
            }
        };
        let _turn = BUILDS.acquire().await.context("cannot queue a mosaic")?;
        match tokio::task::spawn_blocking(move || Tried::read(url, &bytes)).await? {
            Ok(cover) if !found.iter().any(|held| held.alike(&cover)) => found.push(cover),
            Ok(_) => {}
            Err(error) => log::debug!("mosaic: passing over a cover: {error:#}"),
        }
    }
    match found.len() {
        0 => bail!("cannot read any of the covers"),
        1 => Ok(found.remove(0).url),
        _ => {
            tokio::task::spawn_blocking(move || {
                let tiles: Vec<RgbaImage> = found.into_iter().map(|cover| cover.picture).collect();
                keep(&compose(&tiles), &path)
            })
            .await?
        }
    }
}

/// Writes a mosaic to its place and returns that as an address.
fn keep(canvas: &RgbaImage, path: &Path) -> Result<String> {
    let _writing = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let parent = path.parent().context("cannot place the mosaic")?;
    fs::create_dir_all(parent).context("cannot create the mosaic cache")?;
    // A listing taken during the write must never see a half-written mosaic.
    let partial = path.with_extension("png.part");
    canvas
        .save_with_format(&partial, ImageFormat::Png)
        .context("cannot write the mosaic")?;
    fs::rename(&partial, path).context("cannot write the mosaic")?;
    forget_older(path);
    // A write in the same timestamp tick as the last listing leaves the folder time unchanged.
    *ON_DISK.lock().unwrap_or_else(PoisonError::into_inner) = None;

    Ok(located(path))
}

/// A cover read for a [`collage`].
struct Tried {
    url: String,
    picture: RgbaImage,
    /// The picture scaled down to [`GLANCE`].
    glance: RgbaImage,
}

impl Tried {
    fn read(url: String, bytes: &[u8]) -> Result<Self> {
        let cover = image::load_from_memory(bytes).context("cannot decode a cover")?;
        Ok(Self::of(url, &cover))
    }

    fn of(url: String, cover: &DynamicImage) -> Self {
        let picture = fill(cover, SIDE, SIDE);
        let glance = image::imageops::resize(&picture, GLANCE, GLANCE, FilterType::Triangle);
        Self {
            url,
            picture,
            glance,
        }
    }

    /// Whether two covers show the same picture, whatever their encoding.
    fn alike(&self, other: &Self) -> bool {
        let apart: u32 = self
            .glance
            .iter()
            .zip(other.glance.iter())
            .map(|(a, b)| u32::from(a.abs_diff(*b)))
            .sum();
        // the alpha channel of a cover never differs, so three of four values count
        apart < ALIKE * GLANCE * GLANCE * 3
    }
}

/// Decodes a cover and cuts it down to one tile, so the full-size frame is gone before the
/// next cover is fetched.
fn tile(bytes: &[u8]) -> Result<RgbaImage> {
    let cover = image::load_from_memory(bytes).context("cannot decode a cover")?;

    Ok(fill(&cover, TILE, TILE))
}

/// A cover cropped and scaled to fill a tile.
fn fill(cover: &DynamicImage, width: u32, height: u32) -> RgbaImage {
    cover
        .resize_to_fill(width, height, FilterType::Triangle)
        .into_rgba8()
}

/// Lays up to four covers out side by side over the whole square: four two by two, and of three or
/// two the ones that have no tile below them over the full height.
fn compose(tiles: &[RgbaImage]) -> RgbaImage {
    let mut canvas = RgbaImage::new(SIDE, SIDE);
    let places: &[(u32, u32, u32)] = match tiles.len() {
        0 | 1 => &[],
        2 => &[(0, 0, SIDE), (TILE, 0, SIDE)],
        3 => &[(0, 0, SIDE), (TILE, 0, TILE), (TILE, TILE, TILE)],
        _ => &[
            (0, 0, TILE),
            (TILE, 0, TILE),
            (0, TILE, TILE),
            (TILE, TILE, TILE),
        ],
    };
    for (tile, &(left, top, height)) in tiles.iter().zip(places) {
        let place = (i64::from(left), i64::from(top));
        if tile.dimensions() == (TILE, height) {
            image::imageops::replace(&mut canvas, tile, place.0, place.1);
            continue;
        }
        let tile = fill(&DynamicImage::ImageRgba8(tile.clone()), TILE, height);
        image::imageops::replace(&mut canvas, &tile, place.0, place.1);
    }

    canvas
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
            fill(&solid(255, 0, 0), TILE, TILE),
            fill(&solid(0, 255, 0), TILE, TILE),
            fill(&solid(0, 0, 255), TILE, TILE),
            fill(&solid(255, 255, 0), TILE, TILE),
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

    #[test]
    fn three_covers_leave_no_part_of_the_square_empty() {
        let covers = [(255, 0, 0), (0, 255, 0), (0, 0, 255)]
            .map(|(red, green, blue)| fill(&solid(red, green, blue), SIDE, SIDE));
        let canvas = compose(&covers);

        assert!(canvas.pixels().all(|pixel| pixel.0[3] == 255));
        assert_eq!(canvas.get_pixel(0, SIDE - 1).0, [255, 0, 0, 255]);
        assert_eq!(canvas.get_pixel(SIDE - 1, SIDE - 1).0, [0, 0, 255, 255]);
    }

    #[test]
    fn a_cover_encoded_again_is_the_same_picture() {
        let cover = |red| Tried::of(String::new(), &solid(red, 90, 40));

        assert!(cover(120).alike(&cover(123)));
        assert!(!cover(120).alike(&cover(200)));
    }
}
