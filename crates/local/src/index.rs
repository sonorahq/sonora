use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use music::ScanReport;
use rusqlite::{Connection, params};
use storage::Cache;

use super::scan::{Look, Reading};
use super::wire::Tagged;

/// What the last scan learned about one file: when it was last written, how big it was, and what
/// its tags produced. A file whose time and size both match is not opened again.
pub struct Known {
    pub mtime: i64,
    pub size: u64,
    pub tagged: Tagged,
}

/// What the last scan learned about one folder: its album art and, when it is named after an
/// artist, their portrait and banner. `None` means the folder had none rather than that nobody
/// looked.
pub struct Seen {
    pub mtime: i64,
    pub cover: Option<String>,
    pub portrait: Option<String>,
    pub banner: Option<String>,
}

/// Indexed files and folders by path, with cached listings for unchanged folders.
#[derive(Default)]
pub struct Remembered {
    pub files: HashMap<PathBuf, Known>,
    pub folders: HashMap<PathBuf, Seen>,
    children: HashMap<PathBuf, Children>,
    /// Set by `distrust`, so no folder is listed from memory.
    distrusted: bool,
}

#[derive(Default)]
pub struct Children {
    pub folders: Vec<PathBuf>,
    pub files: Vec<PathBuf>,
}

impl Remembered {
    /// The children a folder had, sorted, or nothing if it was never recorded.
    pub fn children(&self, folder: &Path) -> Option<&Children> {
        self.children.get(folder)
    }

    /// Whether the folder timestamp matches the one recorded by the last scan. On Unix this is
    /// the inode change time, which also changes when the folder's permissions change.
    pub fn unchanged(&self, folder: &Path, mtime: i64) -> bool {
        !self.distrusted
            && self
                .folders
                .get(folder)
                .is_some_and(|seen| seen.mtime == mtime)
    }

    /// Forces the walk to list each folder and stat each file. Unreachable folders keep their
    /// recorded art and portrait.
    pub fn distrust(&mut self) {
        self.distrusted = true;
    }
}

/// The scan index: what the last scan read, so the next one only reads what changed. It lives in
/// the cache database beside the library snapshots, and losing it costs one slow scan.
#[derive(Clone)]
pub struct Index {
    cache: Cache,
    /// Serializes scan reads and commits across clones, without blocking the UI's cancellation.
    scan: Arc<Mutex<()>>,
    /// When a scan that changed nothing last looked for covers gone out of use.
    swept: Arc<Mutex<Option<Instant>>>,
}

impl Index {
    pub fn new(cache: Cache) -> Self {
        Self {
            cache,
            scan: Arc::new(Mutex::new(())),
            swept: Arc::default(),
        }
    }

    /// Holds a scan through its commit so an older worker cannot overwrite a newer index.
    pub fn scanning(&self) -> MutexGuard<'_, ()> {
        self.scan.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Whether a scan that changed nothing should look for covers gone out of use, which it
    /// does at most once per `every`, counted from the answer that said so.
    pub fn sweep_due(&self, every: Duration) -> bool {
        let mut swept = self.swept.lock().unwrap_or_else(|error| error.into_inner());
        if swept.is_some_and(|at| at.elapsed() < every) {
            return false;
        }
        *swept = Some(Instant::now());
        true
    }

    /// Reads the whole index in one go. A row whose track no longer parses, because the models
    /// moved on, is left out and its file is read again.
    pub fn load(&self) -> Remembered {
        match self.read() {
            Ok(remembered) => remembered,
            Err(error) => {
                log::warn!("local: cannot read the scan index: {error:#}");
                Remembered::default()
            }
        }
    }

    /// Records what a scan changed. A scan that found nothing new writes nothing at all, which
    /// is the point: the steady state costs one read of the index and no write.
    pub fn save(&self, changes: &Changes) {
        if changes.is_empty() {
            return;
        }
        if let Err(error) = self.write(changes) {
            log::warn!("local: cannot record the scan index: {error:#}");
        }
    }

    /// Forgets every folder, so the next scan lists them all again and stats every file.
    #[cfg(test)]
    pub fn distrust(&self) {
        let forgotten = self
            .cache
            .open()
            .and_then(|connection| {
                connection
                    .execute("DELETE FROM local_dirs", [])
                    .context("cannot clear the folder index")
            })
            .context("cannot open the cache");
        if let Err(error) = forgotten {
            log::warn!("local: cannot forget the scanned folders: {error:#}");
        }
    }

    /// Drops what is known about these files and about every folder above them, for a caller
    /// that has just written to them.
    ///
    /// The whole chain has to go. A folder is listed from the index only while its own row is
    /// there, and that listing is built from the rows of its children, so dropping a file row
    /// alone would read as the file having left the library, and dropping its folder alone would
    /// read as the folder having left. Writing a file in place moves no folder's time, so this
    /// is the only thing that tells the next scan to look again.
    pub fn forget(&self, paths: &[PathBuf]) {
        let _scan = self.scanning();
        self.invalidate(paths, true);
    }

    /// Retries failed files on the next walk without losing their last readable metadata.
    pub fn retry(&self, paths: &[PathBuf]) {
        self.invalidate(paths, false);
    }

    /// Invalidates ancestor listings atomically, optionally dropping edited file records too.
    fn invalidate(&self, paths: &[PathBuf], files: bool) {
        if paths.is_empty() {
            return;
        }
        let dropped = (|| -> Result<()> {
            let mut connection = self.cache.open()?;
            let transaction = connection.transaction()?;
            {
                let mut file = transaction.prepare("DELETE FROM local_files WHERE path = ?")?;
                if files {
                    for path in paths {
                        file.execute(params![text(path)])
                            .context("cannot drop a file from the index")?;
                    }
                }
            }
            // Native folder pickers may retain a trailing separator. Compare paths as paths,
            // then delete the exact stored spelling so an edited file cannot disappear from
            // a folder whose cached listing would otherwise still be trusted.
            let folders = {
                let mut statement = transaction.prepare("SELECT path FROM local_dirs")?;
                statement
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            {
                let mut folder = transaction.prepare("DELETE FROM local_dirs WHERE path = ?")?;
                for stored in folders {
                    if paths.iter().any(|path| {
                        path.parent()
                            .is_some_and(|parent| parent.starts_with(Path::new(&stored)))
                    }) {
                        folder
                            .execute(params![stored])
                            .context("cannot drop a folder from the index")?;
                    }
                }
            }
            transaction
                .commit()
                .context("cannot invalidate the scan index")?;
            Ok(())
        })();
        if let Err(error) = dropped {
            log::warn!("local: cannot forget an edited file: {error:#}");
        }
    }

    /// Keeps move aliases durable before replacing old index rows, so a failed state write retries.
    pub fn keep_moves(&self, report: &mut ScanReport) -> Result<()> {
        let mut kept = self
            .cache
            .read("local-file-moves", |value| {
                serde_json::from_str::<ScanReport>(value)
            })?
            .transpose()?
            .unwrap_or_default();
        kept.album_move_paths
            .extend(report.album_move_paths.clone());
        for (moves, fresh) in [
            (&mut kept.moved, &report.moved),
            (&mut kept.moved_albums, &report.moved_albums),
        ] {
            for (from, to) in fresh {
                for (_, target) in moves.iter_mut() {
                    if target == from {
                        *target = to.clone();
                    }
                }
                moves.retain(|(source, _)| source != from);
                moves.push((from.clone(), to.clone()));
            }
            moves.retain(|(from, to)| from != to);
        }
        if !report.moved.is_empty() || !report.moved_albums.is_empty() {
            self.cache
                .write("local-file-moves", &serde_json::to_string(&kept)?, 0)?;
        }
        report.moved = kept.moved;
        report.moved_albums = kept.moved_albums;
        report.album_move_paths = kept.album_move_paths;
        Ok(())
    }

    fn read(&self) -> Result<Remembered> {
        let connection = self.cache.open()?;
        let mut remembered = Remembered::default();

        // Each row is parsed once, in `parse`, which also turns away the old rows that lack the
        // fields only a fresh tag probe can supply. Their paths are kept.
        let mut files = connection
            .prepare("SELECT path, parent, mtime, size, track FROM local_files")
            .context("cannot read the file index")?;
        let rows = files
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .context("cannot read the file index")?;
        // Reading the rows is quick; turning ten thousand of them back into tracks is not, and
        // it is the whole cost of a scan that changed nothing. So it goes over threads.
        let raw = rows.filter_map(Result::ok).collect();
        for (path, parent, mtime, size, tagged) in parse(raw) {
            let path = PathBuf::from(path);
            remembered
                .children
                .entry(PathBuf::from(parent))
                .or_default()
                .files
                .push(path.clone());
            let Some(tagged) = tagged else {
                continue;
            };
            remembered.files.insert(
                path,
                Known {
                    mtime,
                    size: size as u64,
                    tagged,
                },
            );
        }

        let mut folders = connection
            .prepare("SELECT path, parent, mtime, cover, portrait, banner FROM local_dirs")
            .context("cannot read the folder index")?;
        let rows = folders
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            })
            .context("cannot read the folder index")?;
        for (path, parent, mtime, cover, portrait, banner) in rows.filter_map(Result::ok) {
            let path = PathBuf::from(path);
            remembered
                .children
                .entry(PathBuf::from(parent))
                .or_default()
                .folders
                .push(path.clone());
            remembered.folders.insert(
                path,
                Seen {
                    mtime,
                    cover,
                    portrait,
                    banner,
                },
            );
        }

        for children in remembered.children.values_mut() {
            children.folders.sort();
            children.files.sort();
        }
        Ok(remembered)
    }

    fn write(&self, changes: &Changes) -> Result<()> {
        let mut connection = self.cache.open()?;
        let transaction = connection
            .transaction()
            .context("cannot start the index write")?;
        forget_rows(&transaction, "local_files", &changes.gone_files)?;
        forget_rows(&transaction, "local_dirs", &changes.gone_folders)?;
        write_files(&transaction, &changes.files)?;
        write_folders(&transaction, &changes.folders)?;
        transaction.commit().context("cannot commit the index")?;
        Ok(())
    }
}

/// What one scan has to write back: the files and folders it read this time, and the ones that
/// have left the disk since the last scan.
#[derive(Default)]
pub struct Changes {
    files: Vec<(PathBuf, Known)>,
    folders: Vec<(PathBuf, Seen)>,
    gone_files: Vec<PathBuf>,
    gone_folders: Vec<PathBuf>,
}

impl Changes {
    /// Works out what moved between the index and this scan. Deletions are limited to the roots
    /// the walk actually reached, so a folder that was offline this time keeps its rows instead
    /// of costing a full read once it is back.
    pub(super) fn between(
        remembered: &Remembered,
        readings: &[Reading],
        looks: &[Look],
        reached: &[PathBuf],
    ) -> Self {
        let mut changes = Self::default();
        let here: HashMap<&Path, ()> = readings
            .iter()
            .map(|reading| (reading.path.as_path(), ()))
            .collect();
        let listed: HashMap<&Path, ()> =
            looks.iter().map(|look| (look.path.as_path(), ())).collect();

        for reading in readings.iter().filter(|reading| reading.fresh) {
            changes.files.push((
                reading.path.clone(),
                Known {
                    mtime: reading.mtime,
                    size: reading.size,
                    tagged: reading.tagged.clone(),
                },
            ));
        }
        for look in looks.iter().filter(|look| look.fresh) {
            changes.folders.push((
                look.path.clone(),
                Seen {
                    mtime: look.mtime,
                    cover: look.cover.clone(),
                    portrait: look.portrait.clone(),
                    banner: look.banner.clone(),
                },
            ));
        }

        let under = |path: &Path| reached.iter().any(|root| path.starts_with(root));
        changes.gone_files = remembered
            .files
            .keys()
            .filter(|path| under(path) && !here.contains_key(path.as_path()))
            .cloned()
            .collect();
        changes.gone_folders = remembered
            .folders
            .keys()
            .filter(|path| under(path) && !listed.contains_key(path.as_path()))
            .cloned()
            .collect();
        changes
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
            && self.folders.is_empty()
            && self.gone_files.is_empty()
            && self.gone_folders.is_empty()
    }
}

fn forget_rows(connection: &Connection, table: &str, paths: &[PathBuf]) -> Result<()> {
    let mut delete = connection
        .prepare(&format!("DELETE FROM {table} WHERE path = ?"))
        .context("cannot drop an index row")?;
    for path in paths {
        delete
            .execute(params![text(path)])
            .context("cannot drop an index row")?;
    }
    Ok(())
}

/// Records each file as what its tags produced. A row in any other shape fails to parse on the next
/// scan and its file is read again.
fn write_files(connection: &Connection, files: &[(PathBuf, Known)]) -> Result<()> {
    let mut insert = connection
        .prepare("INSERT OR REPLACE INTO local_files (path, parent, mtime, size, track) VALUES (?, ?, ?, ?, ?)")
        .context("cannot record a file")?;
    for (path, known) in files {
        let Ok(track) = serde_json::to_string(&known.tagged) else {
            continue;
        };
        insert
            .execute(params![
                text(path),
                text(parent(path)),
                known.mtime,
                known.size as i64,
                track
            ])
            .context("cannot record a file")?;
    }
    Ok(())
}

fn write_folders(connection: &Connection, folders: &[(PathBuf, Seen)]) -> Result<()> {
    let mut insert = connection
        .prepare(
            "INSERT OR REPLACE INTO local_dirs (path, parent, mtime, cover, portrait, banner) \
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .context("cannot record a folder")?;
    for (path, seen) in folders {
        insert
            .execute(params![
                text(path),
                text(parent(path)),
                seen.mtime,
                seen.cover,
                seen.portrait,
                seen.banner
            ])
            .context("cannot record a folder")?;
    }
    Ok(())
}

/// Turns the stored tracks back into models, a chunk of rows to a thread. A row that no longer
/// parses keeps its path with no tags, so its folder still lists it and the file is read again.
type Parsed = (String, String, i64, i64, Option<Tagged>);

fn parse(mut rows: Vec<(String, String, i64, i64, Option<String>)>) -> Vec<Parsed> {
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let chunk = rows.len().div_ceil(threads).max(1);

    std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for chunk in rows.chunks_mut(chunk) {
            workers.push(scope.spawn(|| {
                chunk
                    .iter_mut()
                    .map(|(path, parent, mtime, size, track)| {
                        let tagged = track.as_deref().and_then(tagged).map(Tagged::restored);
                        (
                            std::mem::take(path),
                            std::mem::take(parent),
                            *mtime,
                            *size,
                            tagged,
                        )
                    })
                    .collect::<Vec<_>>()
            }));
        }

        workers
            .into_iter()
            .filter_map(|worker| worker.join().ok())
            .flatten()
            .collect()
    })
}

/// A stored row as tags, or `None` when it does not parse or comes from an older scan schema.
/// Every row this build writes holds `"moods":[` and `scan_version >= wire::SCAN_VERSION`.
fn tagged(track: &str) -> Option<Tagged> {
    if !track.contains("\"moods\":[") {
        return None;
    }
    let tagged: Tagged = serde_json::from_str(track).ok()?;
    (tagged.scan_version >= super::wire::SCAN_VERSION).then_some(tagged)
}

fn parent(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
