use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::Metadata;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use music::progress;
use music::{
    Album, ItemId, ReleaseDate, ReleaseType, SavedArtist, ScanDepth, ScanReport, Track, TrackId,
};

use super::index::{Changes, Index, Remembered};
use super::remote;
use super::wire::{self, Tagged};

const SEPARATORS: [char; 8] = ['-', '–', '—', '.', '_', '·', ':', ' '];

/// How many threads read tags at once. Past this a spinning disk seeks more than it reads.
const MAX_READERS: usize = 8;
/// Working buffer for exact file fingerprints, independent of the size of a music file.
const HASH_BUFFER: usize = 64 * 1024;
/// How much a fingerprint reads at each of the start, the middle and the end of a file.
const SAMPLE: u64 = 64 * 1024;
/// Opens a fingerprint taken from samples, so it is never mistaken for a whole-file hash that an
/// older index holds.
const SAMPLED: &str = "sampled:";
/// How far, in nanoseconds, a moved file's modification time may stray from the one the index
/// holds, which covers a filesystem that keeps it to the two seconds FAT does.
const MOVED_CLOCK: u64 = 2_000_000_000;
/// How often a scan that changed nothing still looks for covers gone out of use. A song opened
/// from outside the library leaves its cover behind without any scan changing.
const IDLE_SWEEP: Duration = Duration::from_secs(24 * 60 * 60);

const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "m4a", "mp4", "aac", "ogg", "oga", "opus", "wav", "aiff", "aif", "aifc", "wv",
    "ape", "webm", "mka",
];

#[derive(Default)]
pub struct Scanned {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<SavedArtist>,
    pub portraits: HashMap<String, String>,
    pub banners: HashMap<String, String>,
    pub report: ScanReport,
}

/// One file the walk turned up. A file in a folder whose time has not moved is taken on trust:
/// its time and size come from the index and it is never stat'd, let alone opened.
pub(super) struct Found {
    pub path: PathBuf,
    pub mtime: i64,
    pub size: u64,
    /// Whether the index already holds the tags for exactly this time and size.
    pub known: bool,
}

/// One folder the walk entered, with the time it was listed at.
pub(super) struct Folder {
    pub path: PathBuf,
    pub mtime: i64,
    /// Whether the index was trusted for its contents, which also settles its art.
    pub known: bool,
    /// The files in it named like album art, a portrait or a banner. Only a folder listed from
    /// disk has them.
    pub images: Vec<PathBuf>,
}

/// One track as this scan has it, beside what the index should record for its file.
pub(super) struct Reading {
    pub path: PathBuf,
    pub mtime: i64,
    pub size: u64,
    /// The track and album tags, kept so dating and labelling an album never reopens a file.
    pub tagged: Tagged,
    /// Whether the file was opened this time round, so its row has to be written back.
    pub fresh: bool,
}

/// What a folder answered about its album art and an artist portrait and banner.
pub(super) struct Look {
    pub path: PathBuf,
    pub mtime: i64,
    pub cover: Option<String>,
    pub portrait: Option<String>,
    pub banner: Option<String>,
    pub fresh: bool,
}

/// Scans every root and merges the results into one library: tracks are collected from all
/// roots before albums/artists are grouped, so the same artist or album spread across more
/// than one folder still merges into a single entry, seamlessly.
///
/// Only what changed is read. The index holds every file's time, size and tags, and every
/// folder's time, so a folder that has not been touched is listed from memory and the files in
/// it are never opened. A folder's time moves when an entry is added, removed or renamed, so an
/// edit in place hides from it: Sonora's own tag editor drops the file it wrote from the index,
/// and a `Changed` scan trusts no folder, which is what makes it thorough.
#[cfg(test)]
pub fn scan(roots: &[PathBuf], cache_dir: &Path, index: &Index) -> Scanned {
    let _scan = index.scanning();
    scan_running(roots, cache_dir, index, progress::start(), ScanDepth::Quick)
}

/// Runs only the worker reserved by the current folder request and serializes index commits.
/// A `Refresh` settles into `Changed` or `Quick` here, by whether any root is on network storage.
pub fn reserved(
    roots: &[PathBuf],
    cache_dir: &Path,
    index: &Index,
    ticket: progress::Ticket,
    depth: ScanDepth,
) -> Option<Scanned> {
    let _scan = index.scanning();
    let progress = progress::begin(ticket)?;
    let depth = match depth {
        ScanDepth::Refresh if remote::any(roots) => ScanDepth::Quick,
        ScanDepth::Refresh => ScanDepth::Changed,
        depth => depth,
    };
    let scanned = scan_running(roots, cache_dir, index, progress, depth);
    ticket.live().then_some(scanned)
}

/// Walks and commits under the index's scan lock; cancellation never applies a partial catalogue.
/// `depth` is already settled, so a `Refresh` here counts as `Quick`.
fn scan_running(
    roots: &[PathBuf],
    cache_dir: &Path,
    index: &Index,
    progress: progress::Scan,
    depth: ScanDepth,
) -> Scanned {
    let started = std::time::Instant::now();
    let mut scanned = Scanned::default();
    let mut remembered = index.load();
    if depth >= ScanDepth::Changed {
        remembered.distrust();
    }
    let reread = depth == ScanDepth::Full;

    let mut files = Vec::new();
    let mut folders = Vec::new();
    let mut reached = Vec::new();
    let mut unavailable = Vec::new();
    for root in roots {
        reached.push(root.clone());
        walk(
            root,
            &remembered,
            &mut files,
            &mut folders,
            &progress,
            &mut unavailable,
        );
    }
    let failed = |path: &Path| {
        unavailable
            .iter()
            .any(|(folder, _)| path.starts_with(folder))
    };
    files.retain(|file| !failed(&file.path));
    folders.retain(|folder| !failed(&folder.path));
    let found = files.len();
    // Every folder is looked at again for an artist portrait, so the count covers both passes
    // and the percentage does not sit at full while the second one runs.
    progress.found(found + folders.len());
    let walked = started.elapsed();
    if !progress.live() {
        return scanned;
    }

    let issues = Mutex::new(Vec::new());
    let mut readings = read_tags(
        &files,
        &remembered,
        roots,
        cache_dir,
        &progress,
        &issues,
        reread,
    );
    for (path, known) in remembered.files.iter().filter(|(path, _)| failed(path)) {
        let mut tagged = known.tagged.clone();
        tagged.track.playable = false;
        readings.push(Reading {
            path: path.clone(),
            mtime: known.mtime,
            size: known.size,
            tagged,
            fresh: false,
        });
    }
    readings.sort_by(|a, b| a.path.cmp(&b.path));
    let read = started.elapsed();
    if !progress.live() {
        return scanned;
    }

    let mut looks = look_at_folders(&folders, &remembered, &readings, &progress);
    for (path, seen) in remembered.folders.iter().filter(|(path, _)| failed(path)) {
        looks.push(Look {
            path: path.clone(),
            mtime: seen.mtime,
            cover: seen.cover.clone(),
            portrait: seen.portrait.clone(),
            banner: seen.banner.clone(),
            fresh: false,
        });
    }
    looks.sort_by(|a, b| a.path.cmp(&b.path));
    if !progress.live() {
        return scanned;
    }

    scanned.report.moved = moved_files(&remembered, &readings, &reached, &progress);
    let by_id: HashMap<&TrackId, &Track> = readings
        .iter()
        .filter_map(|reading| Some((reading.tagged.track.id.as_ref()?, &reading.tagged.track)))
        .collect();
    let existing_albums: HashSet<&str> = readings
        .iter()
        .filter_map(|reading| reading.tagged.track.album_id.as_ref().map(ItemId::as_str))
        .collect();
    let mut albums: HashMap<String, HashSet<String>> = HashMap::new();
    for (from_track, to_track) in &scanned.report.moved {
        let previous =
            wire::path_from_track_id(from_track).and_then(|path| remembered.files.get(path));
        if let (Some(previous), Some(current)) =
            (previous, by_id.get(&TrackId::from(to_track.as_str())))
            && let (Some(from), Some(to)) = (&previous.tagged.track.album_id, &current.album_id)
            && from != to
            && !existing_albums.contains(from.as_str())
        {
            scanned
                .report
                .album_move_paths
                .entry(from.to_string())
                .or_default()
                .push(from_track.clone());
            albums
                .entry(from.to_string())
                .or_default()
                .insert(to.to_string());
        }
    }
    scanned.report.moved_albums = albums
        .into_iter()
        .filter_map(|(from, to)| {
            (to.len() == 1).then(|| (from, to.into_iter().next().expect("one album")))
        })
        .collect();
    scanned.report.issues = unavailable.into_iter().map(|(_, issue)| issue).collect();
    let issues = issues
        .into_inner()
        .unwrap_or_else(|error| error.into_inner());
    let failed_files: Vec<PathBuf> = issues.iter().map(|(path, _)| path.clone()).collect();
    scanned
        .report
        .issues
        .extend(issues.into_iter().map(|(_, issue)| issue));
    let changes = Changes::between(&remembered, &readings, &looks, &reached);
    hang_folder_art(&mut readings, &looks, cache_dir);
    let opened = readings.iter().filter(|reading| reading.fresh).count();
    (scanned.portraits, scanned.banners) = name_artist_art(&looks, &readings);
    let parsed: Vec<Tagged> = readings.into_iter().map(|reading| reading.tagged).collect();
    scanned.albums = group_albums(&parsed, &looks);
    scanned.artists = group_artists(&parsed, &scanned.portraits, &scanned.albums);
    scanned.tracks = parsed.into_iter().map(|tagged| tagged.track).collect();
    music::share_text(&mut scanned.tracks);
    if !progress.live() {
        return Scanned::default();
    }
    match index.keep_moves(&mut scanned.report) {
        Ok(()) => {
            index.save(&changes);
            index.retry(&failed_files);
            // a cover stops being used when a file changed or left, or ages out of a song's
            // use from outside the library, which changes nothing here
            if !changes.is_empty() || index.sweep_due(IDLE_SWEEP) {
                let elsewhere = remembered
                    .files
                    .iter()
                    .filter(|(path, _)| !reached.iter().any(|root| path.starts_with(root)))
                    .filter_map(|(_, known)| known.tagged.track.cover.as_deref());
                let held = scanned
                    .tracks
                    .iter()
                    .filter_map(|track| track.cover.as_deref());
                wire::forget_unused_covers(cache_dir, held.chain(elsewhere));
            }
        }
        Err(error) => scanned
            .report
            .issues
            .push(format!("cannot save file moves: {error:#}")),
    }

    log::debug!(
        "local: scanned {found} files and {} folders in {}ms \
         ({}ms walking, {}ms reading {opened} changed tags, {}ms portraits), \
         {} tracks over {} albums",
        folders.len(),
        started.elapsed().as_millis(),
        walked.as_millis(),
        (read - walked).as_millis(),
        (started.elapsed() - read).as_millis(),
        scanned.tracks.len(),
        scanned.albums.len()
    );
    scanned
}

/// Reads the tags of every file the index does not already hold, or of every file with `reread`.
/// Each one is a file open and a tag parse, as much waiting on the disk as parsing, which is why
/// it is spread over threads.
fn read_tags(
    files: &[Found],
    remembered: &Remembered,
    roots: &[PathBuf],
    cache_dir: &Path,
    progress: &progress::Scan,
    issues: &Mutex<Vec<(PathBuf, String)>>,
    reread: bool,
) -> Vec<Reading> {
    spread(files, progress, |found| {
        let mut reading = match found.known && !reread {
            true => remembered.files.get(&found.path).map(|known| Reading {
                path: found.path.clone(),
                mtime: found.mtime,
                size: found.size,
                tagged: known.tagged.clone(),
                fresh: false,
            }),
            false => read_one(&found.path, roots, cache_dir).map(|mut tagged| {
                // The fingerprint reads the file's contents, so an unchanged file keeps its own.
                if found.known {
                    tagged.fingerprint = remembered
                        .files
                        .get(&found.path)
                        .and_then(|known| known.tagged.fingerprint.clone());
                }
                Reading {
                    path: found.path.clone(),
                    mtime: found.mtime,
                    size: found.size,
                    tagged,
                    fresh: true,
                }
            }),
        };
        if reading.is_none() {
            issues
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push((
                    found.path.clone(),
                    format!("cannot read audio file {}", found.path.display()),
                ));
            reading = remembered.files.get(&found.path).map(|known| {
                let mut tagged = known.tagged.clone();
                tagged.track.playable = false;
                Reading {
                    path: found.path.clone(),
                    mtime: known.mtime,
                    size: known.size,
                    tagged,
                    fresh: false,
                }
            });
        }
        if let Some(reading) = reading.as_mut()
            && reading.tagged.fingerprint.is_none()
            && reading.tagged.track.playable
        {
            match fingerprint(&reading.path) {
                Ok(hash) => {
                    reading.tagged.fingerprint = Some(hash);
                    reading.fresh = true;
                }
                Err(error) => {
                    issues
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .push((
                            reading.path.clone(),
                            format!("cannot read {}: {error}", reading.path.display()),
                        ));
                    reading.tagged.track.playable = false;
                    reading.fresh = false;
                }
            }
        }
        progress.read();
        reading
    })
}

/// One file's tags, with the folders above it standing in for whatever the tag does not say.
fn read_one(path: &Path, roots: &[PathBuf], cache_dir: &Path) -> Option<Tagged> {
    let artist_hint = path
        .parent()
        .and_then(Path::parent)
        .filter(|dir| roots.iter().any(|root| dir.starts_with(root)))
        .map(folder_name);
    let (album_hint, _) = path
        .parent()
        .map(|dir| dated(&folder_name(dir)))
        .unwrap_or_default();
    let album_hint = (!album_hint.is_empty()).then_some(album_hint);

    wire::track_from_file(
        path,
        artist_hint.as_deref(),
        album_hint.as_deref(),
        cache_dir,
    )
    .filter(|tagged| tagged.readable)
}

/// Runs `work` over every item, a contiguous chunk to a thread, and returns what it kept in the
/// order it was given. Order is what the album grouping, the songs list and the first portrait
/// found all go by, so the chunks are joined in turn rather than raced together.
fn spread<T, R>(
    items: &[T],
    progress: &progress::Scan,
    work: impl Fn(&T) -> Option<R> + Sync,
) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    let threads = std::thread::available_parallelism()
        .map_or(4, std::num::NonZero::get)
        .min(MAX_READERS);
    let chunk = items.len().div_ceil(threads).max(1);

    std::thread::scope(|scope| {
        let workers: Vec<_> = items
            .chunks(chunk)
            .map(|chunk| {
                scope.spawn(|| {
                    chunk
                        .iter()
                        .take_while(|_| progress.live())
                        .filter_map(&work)
                        .collect::<Vec<_>>()
                })
            })
            .collect();

        workers
            .into_iter()
            .filter_map(|worker| worker.join().ok())
            .flatten()
            .collect()
    })
}

/// Settles every folder's album art and, for a folder named after an artist, its portrait and
/// banner. A folder the index was trusted for answers from the index. The rest answer from the
/// images the walk saw while listing them, so this touches no disk. A folder matching no artist is
/// recorded without either, so a folder that only becomes an artist's later needs a `Changed` scan.
fn look_at_folders(
    folders: &[Folder],
    remembered: &Remembered,
    readings: &[Reading],
    progress: &progress::Scan,
) -> Vec<Look> {
    let named: HashSet<String> = readings
        .iter()
        .flat_map(|reading| reading.tagged.track.artist_refs.iter())
        .map(|artist| wire::artist_id(&artist.name))
        .collect();

    folders
        .iter()
        .map(|folder| {
            let known = folder
                .known
                .then(|| remembered.folders.get(&folder.path))
                .flatten();
            let (cover, portrait, banner) = match known {
                Some(seen) => (
                    seen.cover.clone(),
                    seen.portrait.clone(),
                    seen.banner.clone(),
                ),
                None => {
                    let artist = named.contains(&wire::artist_id(&folder_name(&folder.path)));
                    (
                        wire::cover_among(&folder.images),
                        artist
                            .then(|| wire::portrait_among(&folder.images))
                            .flatten(),
                        artist.then(|| wire::banner_among(&folder.images)).flatten(),
                    )
                }
            };
            progress.read();
            Look {
                path: folder.path.clone(),
                mtime: folder.mtime,
                cover,
                portrait,
                banner,
                fresh: known.is_none(),
            }
        })
        .collect()
}

/// Gives every track without a picture of its own the art of its folder, or of the album folder
/// above a disc folder. This runs on every scan rather than once per file, because adding or
/// renaming a cover moves the folder's time but not the time of the tracks in it.
fn hang_folder_art(readings: &mut [Reading], looks: &[Look], cache_dir: &Path) {
    let art = folder_art(looks);
    for reading in readings {
        let track = &mut reading.tagged.track;
        if track
            .cover
            .as_deref()
            .is_some_and(|cover| wire::is_embedded(cover, cache_dir))
        {
            continue;
        }
        let album = wire::album_folder(&reading.path);
        track.cover = reading
            .path
            .parent()
            .and_then(|dir| art.get(dir))
            .or_else(|| art.get(album))
            .map(|cover| cover.as_str().into());
    }
}

/// Each folder that has album art, keyed by the folder. Built from the looks the scan already has,
/// so it costs no disk access.
fn folder_art(looks: &[Look]) -> HashMap<&Path, &String> {
    looks
        .iter()
        .filter_map(|look| Some((look.path.as_path(), look.cover.as_ref()?)))
        .collect()
}

/// Files each portrait and banner under the artist its folder is named after, first one in walk
/// order.
fn name_artist_art(
    looks: &[Look],
    readings: &[Reading],
) -> (HashMap<String, String>, HashMap<String, String>) {
    let artists: HashSet<String> = readings
        .iter()
        .flat_map(|reading| reading.tagged.track.artist_refs.iter())
        .map(|artist| wire::artist_id(&artist.name))
        .collect();

    let mut portraits = HashMap::new();
    let mut banners = HashMap::new();
    for look in looks {
        if look.portrait.is_none() && look.banner.is_none() {
            continue;
        }
        let artist = wire::artist_id(&folder_name(&look.path));
        if !artists.contains(&artist) {
            continue;
        }
        if let Some(portrait) = &look.portrait {
            portraits
                .entry(artist.clone())
                .or_insert_with(|| portrait.clone());
        }
        if let Some(banner) = &look.banner {
            banners.entry(artist).or_insert_with(|| banner.clone());
        }
    }
    (portraits, banners)
}

/// Groups tracks into albums by the id each one carries, in scan order. An album is credited to
/// the first album artist its tags name, or to the artists all of its tracks share, and takes the
/// first release type and label any of its tracks names. Its art is the album folder's own cover
/// when there is one, so a single with different art in the first track does not replace it.
fn group_albums(parsed: &[Tagged], looks: &[Look]) -> Vec<Album> {
    let art = folder_art(looks);
    let mut order: Vec<&str> = Vec::new();
    let mut groups: HashMap<&str, Vec<usize>> = HashMap::new();

    for (index, tagged) in parsed.iter().enumerate() {
        let Some(id) = tagged.track.album_id.as_ref().map(ItemId::as_str) else {
            continue;
        };
        if !groups.contains_key(id) {
            order.push(id);
        }
        groups.entry(id).or_default().push(index);
    }

    order
        .into_iter()
        .filter_map(|id| {
            let indices = groups.get(&id)?;
            let mut tracks: Vec<Track> = indices.iter().map(|&i| parsed[i].track.clone()).collect();
            tracks.sort_by_key(|track| (track.disc_number, track.track_number, track.name.clone()));

            let album_artists = indices
                .iter()
                .map(|&i| &parsed[i].album_artists)
                .find(|artists| !artists.is_empty())
                .cloned()
                .unwrap_or_else(|| wire::shared_artists(&tracks));
            let name = tracks[0].album.clone();
            let date = album_date(indices, parsed);
            let release = indices
                .iter()
                .find_map(|&i| parsed[i].release)
                .unwrap_or(ReleaseType::Album);
            let label = indices
                .iter()
                .map(|&i| &parsed[i].label)
                .find(|label| !label.is_empty())
                .cloned()
                .unwrap_or_default();
            // The folder is the one the album's first track plays from, with a disc folder such
            // as `CD1` standing for the album folder above it.
            let folder_cover = tracks[0]
                .id
                .as_ref()
                .and_then(TrackId::local)
                .and_then(|path| art.get(wire::album_folder(path)))
                .map(|cover| (*cover).clone());

            let mut album =
                wire::album_from_tracks(id, &name, &album_artists, &tracks, date, release, label);
            // The album folder's own cover replaces the art the first track brought with it.
            if let Some(cover) = folder_cover {
                album.cover_large = Some(cover.clone());
                album.cover = Some(cover);
            }
            Some(album)
        })
        .collect()
}

/// The date an album is released on: the first date any of its tracks carries, to the day when
/// the tags give one, and the year in its folder's name when none of them does. The dates come
/// from the scan's own reads, so dating an album of a hundred tracks costs nothing on top.
fn album_date(indices: &[usize], parsed: &[Tagged]) -> Option<ReleaseDate> {
    indices
        .iter()
        .find_map(|&i| parsed[i].track.release_date)
        .or_else(|| {
            parsed[indices[0]]
                .track
                .id
                .as_ref()
                .and_then(TrackId::local)
                .and_then(Path::parent)
                .and_then(|dir| dated(&folder_name(dir)).1)
                .and_then(|year| ReleaseDate::from_parts(year, 0, 0))
        })
}

/// Groups track credits by artist id, keeping the first spelling and best available cover.
fn group_artists(
    parsed: &[Tagged],
    portraits: &HashMap<String, String>,
    albums: &[Album],
) -> Vec<SavedArtist> {
    let mut order: Vec<ItemId> = Vec::new();
    let mut groups: HashMap<ItemId, Vec<usize>> = HashMap::new();

    for (index, tagged) in parsed.iter().enumerate() {
        let track = &tagged.track;
        for artist_ref in track.artist_refs.iter() {
            let id = artist_ref
                .id
                .clone()
                .unwrap_or_else(|| ItemId::local(wire::artist_id(&artist_ref.name)));
            if !groups.contains_key(&id) {
                order.push(id.clone());
            }
            groups.entry(id).or_default().push(index);
        }
    }

    // The first album that credits each artist, found in one pass rather than once per artist.
    let mut credited: HashMap<&str, &Album> = HashMap::new();
    for album in albums {
        for artist in &album.artist_refs {
            if let Some(id) = artist.id.as_ref().map(ItemId::as_str) {
                credited.entry(id).or_insert(album);
            }
        }
    }

    order
        .into_iter()
        .filter_map(|id| {
            let indices = groups.get(&id)?;
            let name = indices.iter().find_map(|&i| {
                parsed[i].track.artist_refs.iter().find_map(|artist_ref| {
                    (artist_ref.id.as_ref() == Some(&id)).then(|| artist_ref.name.clone())
                })
            })?;
            let cover = portraits
                .get(id.as_str())
                .cloned()
                .or_else(|| credited.get(id.as_str())?.cover.clone())
                .or_else(|| {
                    indices
                        .iter()
                        .find_map(|&i| parsed[i].track.cover.as_deref().map(str::to_owned))
                });
            Some(SavedArtist {
                id,
                name,
                cover,
                added_at: indices
                    .iter()
                    .filter_map(|&i| parsed[i].track.added_at)
                    .max(),
            })
        })
        .collect()
}

/// Collects audio files and portrait folders in sorted order. The index supplies the listing
/// for an unchanged folder, and only files with unreadable index rows need a stat in that folder.
fn walk(
    dir: &Path,
    remembered: &Remembered,
    files: &mut Vec<Found>,
    folders: &mut Vec<Folder>,
    progress: &progress::Scan,
    unavailable: &mut Vec<(PathBuf, String)>,
) {
    let Some(mtime) = std::fs::metadata(dir)
        .ok()
        .and_then(|info| folder_stamp(&info))
    else {
        unavailable.push((
            dir.to_path_buf(),
            format!("cannot access folder {}", dir.display()),
        ));
        return;
    };
    // A folder the index still holds as it is gets listed from memory.
    let known = remembered.unchanged(dir, mtime);
    let listing = match known {
        true => listable(dir).map(|()| None),
        false => std::fs::read_dir(dir).map(Some),
    };
    let listing = match listing {
        Ok(listing) => listing,
        Err(error) => {
            unavailable.push((
                dir.to_path_buf(),
                format!("cannot read folder {}: {error}", dir.display()),
            ));
            return;
        }
    };
    let at = folders.len();
    folders.push(Folder {
        path: dir.to_path_buf(),
        mtime,
        known,
        images: Vec::new(),
    });

    match listing {
        None => {
            let Some(children) = remembered.children(dir) else {
                return;
            };
            for path in &children.files {
                if !is_audio_file(path) {
                    continue;
                }
                let found = match remembered.files.get(path) {
                    Some(known) => Found {
                        path: path.clone(),
                        mtime: known.mtime,
                        size: known.size,
                        known: true,
                    },
                    None => {
                        let Some((mtime, size)) = stat(path) else {
                            unavailable.push((
                                path.clone(),
                                format!("cannot access file {}", path.display()),
                            ));
                            continue;
                        };
                        Found {
                            path: path.clone(),
                            mtime,
                            size,
                            known: false,
                        }
                    }
                };
                files.push(found);
            }
            for child in &children.folders {
                if !progress.live() {
                    return;
                }
                walk(child, remembered, files, folders, progress, unavailable);
            }
        }
        Some(listing) => {
            let read = match listing.collect::<Result<Vec<_>, _>>() {
                Ok(read) => read,
                Err(error) => {
                    unavailable.push((
                        dir.to_path_buf(),
                        format!("cannot read folder {}: {error}", dir.display()),
                    ));
                    return;
                }
            };
            let mut here: Vec<(PathBuf, bool)> = read
                .into_iter()
                .map(|entry| {
                    let path = entry.path();
                    let folder = is_folder(&entry, &path);
                    (path, folder)
                })
                .collect();
            here.sort();
            folders[at].images = here
                .iter()
                .filter(|(path, folder)| !folder && path.file_name().is_some_and(wire::is_art))
                .map(|(path, _)| path.clone())
                .collect();
            for (path, folder) in here {
                if !progress.live() {
                    return;
                }
                if folder {
                    walk(&path, remembered, files, folders, progress, unavailable);
                } else if is_audio_file(&path) {
                    let Some((mtime, size)) = stat(&path) else {
                        unavailable.push((
                            path.clone(),
                            format!("cannot access file {}", path.display()),
                        ));
                        continue;
                    };
                    let known = remembered
                        .files
                        .get(&path)
                        .is_some_and(|known| known.mtime == mtime && known.size == size);
                    files.push(Found {
                        path,
                        mtime,
                        size,
                        known,
                    });
                }
            }
        }
    }
    progress.walking(files.len() + folders.len());
}

/// Whether a listed entry is a folder, without a stat where the listing already said so. A
/// share charges for every stat, and a big library has one entry per track; a symlink is the one
/// case that still has to be followed to find out.
pub(super) fn is_folder(entry: &std::fs::DirEntry, path: &Path) -> bool {
    match entry.file_type() {
        Ok(kind) if !kind.is_symlink() => kind.is_dir(),
        _ => path.is_dir(),
    }
}

/// Modification time at filesystem precision and file size. Keeping subsecond precision makes
/// an immediate rescan notice a rename or edit made in the same second as the preceding scan.
fn stat(path: &Path) -> Option<(i64, u64)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((modified(&metadata)?, metadata.len()))
}

fn modified(metadata: &Metadata) -> Option<i64> {
    let mtime = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    i64::try_from(mtime).ok()
}

/// Detects Unix permission changes using the same metadata read that checks the folder.
#[cfg(unix)]
fn folder_stamp(metadata: &Metadata) -> Option<i64> {
    use std::os::unix::fs::MetadataExt as _;

    metadata
        .ctime()
        .checked_mul(1_000_000_000)?
        .checked_add(metadata.ctime_nsec())
}

/// Uses the directory modification time on platforms without a metadata change time.
#[cfg(not(unix))]
fn folder_stamp(metadata: &Metadata) -> Option<i64> {
    modified(metadata)
}

/// Whether a folder the index holds as it is can still be listed. On Unix taking listing away
/// moves the folder's stamp, so it is never opened for this.
#[cfg(unix)]
fn listable(_dir: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Whether a folder the index holds as it is can still be listed. A change of its ACL moves no
/// time here, so the folder is opened, though its listing is not read.
#[cfg(not(unix))]
fn listable(dir: &Path) -> std::io::Result<()> {
    std::fs::read_dir(dir).map(drop)
}

fn dated(name: &str) -> (String, Option<i32>) {
    let name = name.trim();
    if let Some(dated) = leading_year(name) {
        return dated;
    }
    if let Some(dated) = trailing_year(name) {
        return dated;
    }
    if let Some(dated) = trailing_plain_year(name) {
        return dated;
    }

    (name.to_owned(), None)
}

fn plausible(year: i32) -> bool {
    (1000..=2999).contains(&year)
}

fn leading_year(name: &str) -> Option<(String, Option<i32>)> {
    let (open, rest) = match name.strip_prefix(['[', '(']) {
        Some(rest) => (true, rest),
        None => (false, name),
    };
    let (digits, rest) = rest
        .split_at_checked(4)
        .filter(|(_, rest)| !rest.starts_with(|letter: char| letter.is_ascii_digit()))?;
    let year = digits.parse::<i32>().ok().filter(|year| plausible(*year))?;
    let rest = match open {
        true => rest.strip_prefix([']', ')'])?,
        false => rest,
    };
    let rest = rest.trim_start_matches(SEPARATORS).trim();
    match rest.is_empty() {
        true => None,
        false => Some((rest.to_owned(), Some(year))),
    }
}

fn trailing_year(name: &str) -> Option<(String, Option<i32>)> {
    let rest = name.strip_suffix([']', ')'])?;
    let cut = rest.len().checked_sub(4)?;
    let (rest, digits) = rest.split_at_checked(cut)?;
    let year = digits.parse::<i32>().ok().filter(|year| plausible(*year))?;
    let rest = rest.strip_suffix(['[', '('])?.trim();
    match rest.is_empty() {
        true => None,
        false => Some((rest.to_owned(), Some(year))),
    }
}

fn trailing_plain_year(name: &str) -> Option<(String, Option<i32>)> {
    let cut = name.len().checked_sub(4)?;
    let (rest, digits) = name.split_at_checked(cut)?;
    let year = digits.parse::<i32>().ok().filter(|year| plausible(*year))?;
    let rest = rest.trim_end_matches(SEPARATORS).trim();
    match rest.is_empty() {
        true => None,
        false => Some((rest.to_owned(), Some(year))),
    }
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

/// Whether the walk takes this file as music. A macOS resource fork beside a real file carries
/// the same extension and none of its audio, so it never counts.
pub(super) fn is_audio_file(path: &Path) -> bool {
    if path
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
    {
        return false;
    }

    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            AUDIO_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str())
        })
}

/// Hashes the file length and 64 KiB each from the start, middle and end to match moves.
/// Files up to three samples long are hashed whole.
fn fingerprint(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    digest.update(&length.to_le_bytes());
    let mut buffer = [0u8; SAMPLE as usize];
    let spans = match length <= 3 * SAMPLE {
        true => vec![(0, length)],
        false => vec![
            (0, SAMPLE),
            (length / 2 - SAMPLE / 2, SAMPLE),
            (length - SAMPLE, SAMPLE),
        ],
    };
    for (start, span) in spans {
        file.seek(SeekFrom::Start(start))?;
        let mut left = span;
        while left > 0 {
            let wanted = SAMPLE.min(left) as usize;
            let read = file.read(&mut buffer[..wanted])?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
            left -= read as u64;
        }
    }
    Ok(hex(SAMPLED, digest.finish().as_ref()))
}

/// Hashes a whole file, the way an index from before sampled fingerprints recorded it. Only a
/// new file as long as a missing one with such a fingerprint is read for this.
fn whole_fingerprint(path: &Path, progress: &progress::Scan) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buffer = [0u8; HASH_BUFFER];
    loop {
        if !progress.live() {
            return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
        }
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        digest.update(&buffer[..read]);
    }
    Ok(hex("", digest.finish().as_ref()))
}

/// `bytes` in lowercase hex after `prefix`, written into one string.
fn hex(prefix: &str, bytes: &[u8]) -> String {
    let mut text = String::with_capacity(prefix.len() + bytes.len() * 2);
    text.push_str(prefix);
    for byte in bytes {
        write!(text, "{byte:02x}").ok();
    }
    text
}

/// Matches a missing indexed file only to one new file with the same fingerprint in the scanned
/// roots. A missing file an older index fingerprinted whole is matched by a whole-file hash of the
/// new files exactly as long as it, so moves are still found across the change of fingerprint.
///
/// A sampled fingerprint leaves most of a file unread, so two edits of one recording can share
/// it. Such a match also needs the modification time the index holds, which a rename keeps and
/// so do the copies of `mv`, `cp -p` and file managers, but a file written anew does not.
fn moved_files(
    remembered: &Remembered,
    readings: &[Reading],
    roots: &[PathBuf],
    progress: &progress::Scan,
) -> Vec<(String, String)> {
    let here: HashSet<&Path> = readings
        .iter()
        .map(|reading| reading.path.as_path())
        .collect();
    let mut old: HashMap<&str, Vec<(&Path, i64)>> = HashMap::new();
    let mut whole: HashSet<u64> = HashSet::new();
    for (path, known) in &remembered.files {
        if !here.contains(path.as_path())
            && roots.iter().any(|root| path.starts_with(root))
            && let Some(hash) = known.tagged.fingerprint.as_deref()
        {
            if !hash.starts_with(SAMPLED) {
                whole.insert(known.size);
            }
            old.entry(hash).or_default().push((path, known.mtime));
        }
    }
    let mut new: HashMap<String, Vec<(&Path, i64)>> = HashMap::new();
    for reading in readings {
        if remembered.files.contains_key(&reading.path) {
            continue;
        }
        let Some(hash) = &reading.tagged.fingerprint else {
            continue;
        };
        let found = (reading.path.as_path(), reading.mtime);
        new.entry(hash.clone()).or_default().push(found);
        if whole.contains(&reading.size)
            && let Ok(hash) = whole_fingerprint(&reading.path, progress)
        {
            new.entry(hash).or_default().push(found);
        }
    }
    old.into_iter()
        .filter_map(|(hash, gone)| {
            let (&[(from, before)], Some(&[(to, after)])) =
                (gone.as_slice(), new.get(hash).map(Vec::as_slice))
            else {
                return None;
            };
            if hash.starts_with(SAMPLED) && before.abs_diff(after) > MOVED_CLOCK {
                return None;
            }
            Some((
                wire::track_id(from).to_string(),
                wire::track_id(to).to_string(),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::sync::{Mutex, MutexGuard};
    use std::time::SystemTime;

    use lofty::config::WriteOptions;
    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::picture::{MimeType, Picture, PictureType};
    use lofty::probe::Probe;

    use super::super::tags::tests::flac;
    use super::*;

    /// The scan generation is process-wide: whichever test starts a scan last cancels every other
    /// one in flight, so the tests that start one take this in turn.
    static SCANNING: Mutex<()> = Mutex::new(());

    /// The lock without the poisoning, so one failing test does not take the rest with it.
    fn alone() -> MutexGuard<'static, ()> {
        SCANNING.lock().unwrap_or_else(|held| held.into_inner())
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, []).unwrap();
    }

    /// An empty folder and an index of its own, so one test never sees another's rows.
    fn scratch() -> (tempfile::TempDir, PathBuf, Index) {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("music");
        let index = Index::new(storage::Cache::at(root.path().join("index.sqlite")));
        (root, dir, index)
    }

    #[test]
    fn audio_files_exclude_appledouble_sidecars() {
        for (name, expected) in [
            ("track.mp3", true),
            ("._track.mp3", false),
            ("._track.flac", false),
            (".hidden.mp3", true),
            ("track._demo.mp3", true),
            ("notes.txt", false),
            ("track.FLAC", true),
            ("._folder/track.mp3", true),
        ] {
            assert_eq!(is_audio_file(Path::new(name)), expected, "{name}");
        }
    }

    #[test]
    fn scans_ignore_new_and_previously_indexed_appledouble_files() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        let track = dir.join("track.flac");
        let sidecar = dir.join("._track.flac");
        touch(&sidecar);
        super::super::tags::tests::flac(&track, &["TITLE=Track"]);

        let roots = std::slice::from_ref(&dir);
        let first = scan(roots, &dir, &index);
        assert_eq!(first.tracks.len(), 1);
        assert!(index.load().files.contains_key(&track));
        assert!(!index.load().files.contains_key(&sidecar));

        // Seed a row from the old scanner without changing the folder's modification time.
        let database = root.path().join("index.sqlite");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute(
                "INSERT INTO local_files (path, parent, mtime, size, track)
                 SELECT ?, parent, mtime, size, track FROM local_files WHERE path = ?",
                rusqlite::params![sidecar.to_string_lossy(), track.to_string_lossy()],
            )
            .unwrap();
        let remembered = index.load();
        assert!(remembered.files.contains_key(&sidecar));
        assert!(remembered.unchanged(&dir, folder_stamp(&fs::metadata(&dir).unwrap()).unwrap()));

        let cached = scan(roots, &dir, &index);
        assert_eq!(cached.tracks.len(), 1);
        assert_eq!(cached.tracks[0].id, first.tracks[0].id);
        let remembered = index.load();
        assert!(remembered.files.contains_key(&track));
        assert!(!remembered.files.contains_key(&sidecar));

        index.distrust();
        let rescanned = scan(roots, &dir, &index);
        assert_eq!(rescanned.tracks.len(), 1);
        assert_eq!(rescanned.tracks[0].id, first.tracks[0].id);
        assert!(sidecar.exists());
    }

    /// A tag edit that keeps the file's dates is read on the next scan all the same, since the
    /// edit drops the file from the index instead of waiting for its time to move.
    #[test]
    fn an_edit_keeping_the_file_dates_is_read_again() {
        let _scanning = alone();
        let (_root, dir, index) = scratch();
        let track = dir.join("track.flac");
        fs::create_dir_all(&dir).unwrap();
        flac(&track, &["TITLE=Old"]);
        let long_ago = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        fs::File::options()
            .write(true)
            .open(&track)
            .unwrap()
            .set_modified(long_ago)
            .unwrap();
        let roots = std::slice::from_ref(&dir);
        assert_eq!(
            scan(roots, &dir, &index).tracks[0].added_at,
            Some(1_000_000)
        );

        let mut edited = super::super::tags::read(&track).unwrap();
        edited.title = "New".to_owned();
        super::super::tags::rewrite(&track, true, |path| {
            super::super::tags::write(path, &edited)
        })
        .unwrap();
        index.forget(std::slice::from_ref(&track));

        assert_eq!(fs::metadata(&track).unwrap().modified().unwrap(), long_ago);
        let rescanned = scan(roots, &dir, &index);
        assert_eq!(rescanned.tracks[0].name, "New");
        assert_eq!(rescanned.tracks[0].added_at, Some(1_000_000));
    }

    /// A new file as long as one that left and the same at its start, middle and end, but not
    /// between them, is not taken for that file moved, while a rename still is.
    #[test]
    fn a_file_sampled_like_one_that_left_is_not_its_move() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        fs::create_dir_all(&dir).unwrap();
        let roots = std::slice::from_ref(&dir);
        let (first, second, renamed) = (dir.join("a.flac"), dir.join("b.flac"), dir.join("c.flac"));
        let write = |path: &Path, between: u8, age: Duration| {
            super::super::tags::tests::flac(path, &["TITLE=Take"]);
            let mut audio = vec![0x55; 8 * SAMPLE as usize];
            audio[2 * SAMPLE as usize] = between;
            let mut file = fs::File::options().append(true).open(path).unwrap();
            file.write_all(&audio).unwrap();
            file.set_modified(SystemTime::now() - age).unwrap();
        };
        write(&first, 0, Duration::from_secs(60 * 60));
        scan(roots, root.path(), &index);
        let sampled = fingerprint(&first).unwrap();

        fs::remove_file(&first).unwrap();
        write(&second, 1, Duration::ZERO);
        assert_eq!(fingerprint(&second).unwrap(), sampled);
        // a change within the tick of the last scan leaves the folder's stamp as it was
        index.distrust();
        let replaced = scan(roots, root.path(), &index);
        assert_eq!(replaced.report.moved, Vec::new());

        fs::rename(&second, &renamed).unwrap();
        index.distrust();
        let moved = scan(roots, root.path(), &index);
        let ids = (wire::track_id(&second), wire::track_id(&renamed));
        assert_eq!(
            moved.report.moved,
            vec![(ids.0.to_string(), ids.1.to_string())]
        );
    }

    /// A cover no file holds goes once it is old enough even when nothing in the library
    /// changed, though such a scan looks for one only once a day.
    #[test]
    fn an_unused_cover_ages_out_of_a_library_that_does_not_change() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        fs::create_dir_all(&dir).unwrap();
        let roots = std::slice::from_ref(&dir);
        super::super::tags::tests::flac(&dir.join("a.flac"), &["TITLE=Take"]);
        scan(roots, root.path(), &index);

        let covers = root.path().join("local-covers");
        fs::create_dir_all(&covers).unwrap();
        let unused = |name: &str| {
            let path = covers.join(name);
            fs::write(&path, b"cover").unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            let age = Duration::from_secs(15 * 24 * 60 * 60);
            file.set_modified(SystemTime::now() - age).unwrap();
            path
        };
        let first = unused("first.jpg");
        scan(roots, root.path(), &index);
        assert!(!first.exists());

        let second = unused("second.jpg");
        scan(roots, root.path(), &index);
        assert!(second.exists());
    }

    #[test]
    fn ignores_non_audio_files() {
        let _scanning = alone();
        let (_root, dir, index) = scratch();
        touch(&dir.join("notes.txt"));
        let scanned = scan(std::slice::from_ref(&dir), &dir, &index);
        assert!(scanned.tracks.is_empty());
    }

    #[test]
    fn empty_root_yields_nothing() {
        let _scanning = alone();
        let (_root, dir, index) = scratch();
        let scanned = scan(std::slice::from_ref(&dir), &dir, &index);
        assert!(scanned.tracks.is_empty());
        assert!(scanned.albums.is_empty());
    }

    #[test]
    fn a_folder_opening_with_a_year_gives_the_album_and_the_year() {
        assert_eq!(dated("1999 - Album"), ("Album".to_owned(), Some(1999)));
        assert_eq!(dated("[2004] Album"), ("Album".to_owned(), Some(2004)));
    }

    #[test]
    fn an_album_is_dated_to_the_day_its_tracks_give() {
        let tagged = |path: &str, release_date| Tagged {
            track: Track {
                id: Some(wire::track_id(Path::new(path))),
                release_date,
                ..Track::default()
            },
            fingerprint: None,
            readable: true,
            album_artist: None,
            album_artists: Vec::new(),
            year: release_date.map_or(0, |date: ReleaseDate| date.year() as i32),
            release: None,
            label: String::new(),
            scan_version: wire::SCAN_VERSION,
        };
        let parsed = [
            tagged("/music/2019 - Album/1.mp3", None),
            tagged(
                "/music/2019 - Album/2.mp3",
                ReleaseDate::parse("2020-05-01"),
            ),
        ];

        assert_eq!(
            album_date(&[0, 1], &parsed),
            ReleaseDate::parse("2020-05-01")
        );
        assert_eq!(album_date(&[0], &parsed), ReleaseDate::parse("2019"));
    }

    #[test]
    fn a_longer_number_opening_a_folder_is_not_a_year() {
        assert_eq!(dated("10000 Days"), ("10000 Days".to_owned(), None));
        assert_eq!(dated("20000 Leagues"), ("20000 Leagues".to_owned(), None));
    }

    #[test]
    fn walks_nested_folders_for_stray_audio_files() {
        let _scanning = alone();
        let (_root, dir, _) = scratch();
        touch(&dir.join("top.mp3"));
        touch(&dir.join("a/b/c/deep.flac"));
        touch(&dir.join("a/b/c/notes.txt"));

        let mut found = Vec::new();
        let mut folders = Vec::new();
        walk(
            &dir,
            &Remembered::default(),
            &mut found,
            &mut folders,
            &music::progress::start(),
            &mut Vec::new(),
        );

        let paths: Vec<PathBuf> = found.into_iter().map(|file| file.path).collect();
        assert_eq!(
            paths,
            vec![dir.join("a/b/c/deep.flac"), dir.join("top.mp3")]
        );
        let mut walked: Vec<PathBuf> = folders.into_iter().map(|folder| folder.path).collect();
        walked.sort();
        assert_eq!(
            walked,
            vec![
                dir.clone(),
                dir.join("a"),
                dir.join("a/b"),
                dir.join("a/b/c")
            ]
        );
    }

    /// Gives a FLAC written by `flac` a front cover of `art` in its tags.
    fn with_front_cover(path: &Path, art: &[u8]) {
        let mut file = Probe::open(path).unwrap().read().unwrap();
        file.primary_tag_mut().expect("a tag").push_picture(
            Picture::unchecked(art.to_vec())
                .pic_type(PictureType::CoverFront)
                .mime_type(MimeType::Jpeg)
                .build(),
        );
        file.save_to_path(path, WriteOptions::default()).unwrap();
    }

    /// Scans one album of two tracks in `Artist/Album`. The first track carries embedded front
    /// art, and the album folder holds a `cover.jpg` when `folder_cover` is set. Returns the scan,
    /// the album folder and the cache the embedded art went into.
    fn scan_album(folder_cover: bool) -> (tempfile::TempDir, Scanned, PathBuf, PathBuf) {
        let (root, dir, index) = scratch();
        let cache = root.path().join("cache");
        let album = dir.join("Artist").join("Album");
        fs::create_dir_all(&album).unwrap();
        let first = album.join("01.flac");
        flac(
            &first,
            &[
                "ALBUM=Album",
                "ALBUMARTIST=Artist",
                "TITLE=Single",
                "TRACKNUMBER=1",
            ],
        );
        with_front_cover(&first, &[0xFF, 0xD8, 1, 2, 3]);
        flac(
            &album.join("02.flac"),
            &[
                "ALBUM=Album",
                "ALBUMARTIST=Artist",
                "TITLE=Two",
                "TRACKNUMBER=2",
            ],
        );
        if folder_cover {
            fs::write(album.join("cover.jpg"), [0xFF, 0xD8, 9, 9, 9]).unwrap();
        }

        let scanned = scan(std::slice::from_ref(&dir), &cache, &index);
        (root, scanned, album, cache)
    }

    /// The track of `scanned` that carries `number` as its track number.
    fn numbered(scanned: &Scanned, number: u32) -> &Track {
        scanned
            .tracks
            .iter()
            .find(|track| track.track_number == number)
            .expect("a track")
    }

    #[test]
    fn a_folder_cover_wins_over_the_first_tracks_embedded_art() {
        let _scanning = alone();
        let (_root, scanned, album, _) = scan_album(true);
        let folder = format!("file://{}", album.join("cover.jpg").display());

        assert_eq!(scanned.albums.len(), 1);
        assert_eq!(scanned.albums[0].cover.as_deref(), Some(folder.as_str()));
        assert_eq!(
            scanned.albums[0].cover_large.as_deref(),
            Some(folder.as_str())
        );
    }

    #[test]
    fn an_album_without_a_folder_cover_takes_the_first_tracks_embedded_art() {
        let _scanning = alone();
        let (_root, scanned, _, cache) = scan_album(false);
        let embedded = numbered(&scanned, 1).cover.clone().expect("embedded art");

        assert!(wire::is_embedded(&embedded, &cache));
        assert_eq!(scanned.albums[0].cover.as_deref(), Some(&*embedded));
    }

    #[test]
    fn a_folder_cover_leaves_each_tracks_own_art_alone() {
        let _scanning = alone();
        let (_root, scanned, album, cache) = scan_album(true);
        let folder = format!("file://{}", album.join("cover.jpg").display());

        let first = numbered(&scanned, 1).cover.clone().expect("embedded art");
        assert!(wire::is_embedded(&first, &cache));
        assert_eq!(
            numbered(&scanned, 2).cover.as_deref(),
            Some(folder.as_str())
        );
    }

    #[test]
    fn an_album_keeps_its_release_type_across_an_index_from_before_it() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        let album = dir.join("Sylosis/The Path");
        fs::create_dir_all(&album).unwrap();
        for number in 1..=5 {
            let title = format!("TITLE=Track {number}");
            let track = format!("TRACKNUMBER={number}");
            let comments = [
                "ALBUM=The Path",
                "ALBUMARTIST=Sylosis",
                "RELEASETYPE=ep",
                title.as_str(),
                track.as_str(),
            ];
            super::super::tags::tests::flac(&album.join(format!("0{number}.flac")), &comments);
        }

        let first = scan(std::slice::from_ref(&dir), &dir, &index);
        assert_eq!(first.albums.len(), 1);
        assert_eq!(first.albums[0].release_type, ReleaseType::Ep);

        let database = root.path().join("index.sqlite");
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute("UPDATE local_files SET track = '[null, null, null]'", [])
            .unwrap();
        let second = scan(std::slice::from_ref(&dir), &dir, &index);

        assert_eq!(second.tracks.len(), 5);
        assert_eq!(second.albums[0].release_type, ReleaseType::Ep);
    }

    #[test]
    fn an_artist_folder_banner_is_picked_up_without_replacing_cover_or_portrait() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        let artist_dir = dir.join("Radiohead");
        let album_dir = artist_dir.join("OK Computer");
        fs::create_dir_all(&album_dir).unwrap();
        flac(
            &album_dir.join("01.flac"),
            &[
                "ALBUM=OK Computer",
                "ALBUMARTIST=Radiohead",
                "ARTIST=Radiohead",
                "TITLE=Airbag",
            ],
        );
        let banner = artist_dir.join("Banner.png");
        fs::write(&banner, [0x89, b'P', b'N', b'G']).unwrap();

        let roots = std::slice::from_ref(&dir);
        let first = scan(roots, root.path(), &index);
        let artist_id = wire::artist_id("Radiohead");
        let expected = format!("file://{}", banner.display());

        assert_eq!(
            first.banners.get(&artist_id).map(String::as_str),
            Some(expected.as_str())
        );
        assert!(!first.portraits.contains_key(&artist_id));
        assert_eq!(first.albums[0].cover, None);

        // A cached quick scan returns the banner from the folder index.
        let cached = scan(roots, root.path(), &index);
        assert_eq!(
            cached.banners.get(&artist_id).map(String::as_str),
            Some(expected.as_str())
        );
    }

    #[test]
    fn an_older_folder_index_without_banners_picks_up_existing_banner_files() {
        let _scanning = alone();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("music");
        let artist_dir = dir.join("Radiohead");
        let album_dir = artist_dir.join("In Rainbows");
        fs::create_dir_all(&album_dir).unwrap();
        flac(
            &album_dir.join("01.flac"),
            &[
                "ALBUM=In Rainbows",
                "ALBUMARTIST=Radiohead",
                "ARTIST=Radiohead",
                "TITLE=15 Step",
            ],
        );
        let banner = artist_dir.join("banner.jpg");
        fs::write(&banner, [0xFF, 0xD8, 0xFF]).unwrap();

        // Seed a cache database from before `local_dirs` had a `banner` column.
        let database = root.path().join("index.sqlite");
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE local_dirs (
                     path TEXT PRIMARY KEY,
                     parent TEXT NOT NULL,
                     mtime INTEGER NOT NULL,
                     cover TEXT,
                     portrait TEXT
                 );",
            )
            .unwrap();
        let stamp = folder_stamp(&fs::metadata(&artist_dir).unwrap()).unwrap();
        connection
            .execute(
                "INSERT INTO local_dirs (path, parent, mtime, cover, portrait) VALUES (?, ?, ?, NULL, NULL)",
                rusqlite::params![
                    artist_dir.to_string_lossy(),
                    dir.to_string_lossy(),
                    stamp
                ],
            )
            .unwrap();
        drop(connection);

        let index = Index::new(storage::Cache::at(database));
        let scanned = scan(std::slice::from_ref(&dir), root.path(), &index);
        let artist_id = wire::artist_id("Radiohead");
        let expected = format!("file://{}", banner.display());

        assert_eq!(
            scanned.banners.get(&artist_id).map(String::as_str),
            Some(expected.as_str())
        );
    }

    #[test]
    fn scan_preserves_valid_recording_mbids_across_cache_and_older_index_rows() {
        let _scanning = alone();
        let (root, dir, index) = scratch();
        fs::create_dir_all(&dir).unwrap();
        let recording = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";
        flac(
            &dir.join("01-valid.flac"),
            &[
                "TITLE=Valid",
                "ARTIST=Artist",
                "MUSICBRAINZ_TRACKID=CDD18D7D-5FC1-4EB1-A74E-0B4C7DB31CA2",
            ],
        );
        flac(
            &dir.join("02-missing.flac"),
            &["TITLE=Missing", "ARTIST=Artist"],
        );
        flac(
            &dir.join("03-invalid.flac"),
            &[
                "TITLE=Invalid",
                "ARTIST=Artist",
                "MUSICBRAINZ_TRACKID=not-a-uuid",
            ],
        );
        flac(
            &dir.join("04-release-track.flac"),
            &[
                "TITLE=ReleaseTrackOnly",
                "ARTIST=Artist",
                "MUSICBRAINZ_RELEASETRACKID=22222222-3333-4444-5555-666666666666",
            ],
        );

        let roots = std::slice::from_ref(&dir);
        let mbid_of = |scanned: &Scanned, title: &str| {
            scanned
                .tracks
                .iter()
                .find(|track| track.name == title)
                .expect("scanned track")
                .meta
                .recording_mbid
                .clone()
        };

        let first = scan(roots, root.path(), &index);
        assert_eq!(mbid_of(&first, "Valid").as_deref(), Some(recording));
        assert_eq!(mbid_of(&first, "Missing"), None);
        assert_eq!(mbid_of(&first, "Invalid"), None);
        assert_eq!(mbid_of(&first, "ReleaseTrackOnly"), None);

        // Cached quick scan keeps the scanned recording MBID without rereading unchanged files.
        let cached = scan(roots, root.path(), &index);
        assert_eq!(mbid_of(&cached, "Valid").as_deref(), Some(recording));
        assert_eq!(mbid_of(&cached, "Missing"), None);
        assert_eq!(mbid_of(&cached, "Invalid"), None);
        assert_eq!(mbid_of(&cached, "ReleaseTrackOnly"), None);

        // Simulate an index row stored before `scan_version` and `recording_mbid` existed.
        let database = root.path().join("index.sqlite");
        let connection = rusqlite::Connection::open(&database).unwrap();
        let valid_path = dir.join("01-valid.flac");
        let stored: String = connection
            .query_row(
                "SELECT track FROM local_files WHERE path = ?",
                [valid_path.to_string_lossy().as_ref()],
                |row| row.get(0),
            )
            .unwrap();
        let mut legacy: serde_json::Value = serde_json::from_str(&stored).unwrap();
        legacy.as_object_mut().unwrap().remove("scan_version");
        legacy["track"]
            .as_object_mut()
            .unwrap()
            .remove("recording_mbid");
        connection
            .execute(
                "UPDATE local_files SET track = ? WHERE path = ?",
                rusqlite::params![legacy.to_string(), valid_path.to_string_lossy().as_ref()],
            )
            .unwrap();
        drop(connection);

        let upgraded = scan(roots, root.path(), &index);
        assert_eq!(mbid_of(&upgraded, "Valid").as_deref(), Some(recording));
    }
}
