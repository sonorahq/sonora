//! Songs saved as files in a folder the listener chose. An album and a playlist get a folder of their
//! own there, each with its own copies.
//!
//! The core's downloads stay as they are: they play inside Sonora and lie where only it reads them.
//! This fetches each song once more with an engine of its own into a vault that is thrown away, and
//! hands the file to the system. Only the listener's own Plex and Jellyfin servers are saved from, whose
//! songs are files already. A song is saved as it lies on the server or not at all: nothing is
//! decrypted or converted.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use music::equalizer::{Curve, EqualizerWriter};
use music::vault::Vault;
use music::{Fraction, PlaybackConfig, Player, TrackId, Tuning};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sonora_core::{DownloadState, Sonora, Track};
use tauri::{AppHandle, Emitter as _, Manager as _, State};
use tokio::sync::Notify;
use tokio::time::sleep;

use crate::Core;
use crate::phone::{Folder, Phone};

/// The services songs are saved from.
const SERVICES: [&str; 2] = ["plex", "jellyfin"];
/// How long a song that did not arrive waits before each further try.
const RESTS: [Duration; 3] = [
    Duration::from_secs(4),
    Duration::from_secs(15),
    Duration::from_secs(45),
];
/// How often the page hears how much of a song has arrived.
const TICK: Duration = Duration::from_millis(300);
/// How many bytes of a name a file system surely takes, the number and the extension aside.
const NAME: usize = 160;

/// What a job's songs are, which decides their folder and their names.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum Kind {
    Song,
    Album,
    Playlist,
}

/// Songs to save together, as the page asks for them.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Job {
    provider: String,
    kind: Kind,
    /// The id and the cover of what is saved, by which the page knows it again.
    id: String,
    cover: Option<String>,
    name: String,
    /// Whose album it is.
    artists: Option<String>,
    tracks: Vec<Track>,
    /// What the notification says meanwhile, in the listener's language.
    note: String,
}

/// How far saving is.
#[derive(Clone, Default, Serialize)]
pub(crate) struct Progress {
    total: u32,
    saved: u32,
    /// Files that were there already.
    kept: u32,
    failed: u32,
    /// The song on its way.
    name: Option<String>,
    waiting: Option<Waiting>,
    /// What was asked for, each with how far it is.
    jobs: Vec<Standing>,
}

/// How far one job is.
#[derive(Clone, Serialize)]
struct Standing {
    provider: String,
    kind: Kind,
    id: String,
    name: String,
    cover: Option<String>,
    total: u32,
    through: u32,
    failed: u32,
    /// How much of it is there, from 0 to 1, the song on its way included.
    share: f32,
}

impl Standing {
    /// Takes in how much of the song on its way has arrived.
    fn reach(&mut self, part: f32) {
        self.share = (self.through as f32 + part) / self.total.max(1) as f32;
    }

    /// Counts a song as done with, whether it is there or `failed`.
    fn pass(&mut self, failed: bool) {
        self.through += 1;
        self.failed += u32::from(failed);
        self.reach(0.);
    }
}

impl Progress {
    /// Changes the job at `index`. A song that was called off may still name one that is gone.
    fn job(&mut self, index: usize, change: impl FnOnce(&mut Standing)) {
        if let Some(job) = self.jobs.get_mut(index) {
            change(job);
        }
    }

    fn through(&self) -> u32 {
        self.saved + self.kept + self.failed
    }
}

/// Why nothing moves.
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Waiting {
    Offline,
    Metered,
}

/// What the songs of one job share.
struct Batch {
    /// The round it was asked for in.
    round: u64,
    /// Its place among the jobs of the progress.
    job: usize,
    provider: String,
    tree: String,
    folder: Option<String>,
    note: String,
}

struct Song {
    batch: Arc<Batch>,
    track: Track,
    /// The name of its file, without an extension.
    stem: String,
}

#[derive(Default)]
struct Line {
    songs: VecDeque<Song>,
    progress: Progress,
    /// Counts how often everything was called off. What is still at work for an earlier round changes
    /// nothing of this one.
    round: u64,
}

/// The songs still to save. The app keeps one.
pub(crate) struct Saver {
    app: AppHandle,
    line: Mutex<Line>,
    /// Woken by a new job and by a change of the network.
    woken: Notify,
    /// Woken when the listener calls it off.
    stopped: Notify,
    reachable: AtomicBool,
    metered: AtomicBool,
    owners: Owners,
}

impl Saver {
    fn line(&self) -> MutexGuard<'_, Line> {
        self.line.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes in what the system says about the network.
    #[cfg(target_os = "android")]
    pub fn link(&self, reachable: bool, metered: bool) {
        self.reachable.store(reachable, Ordering::Relaxed);
        self.metered.store(metered, Ordering::Relaxed);
        self.woken.notify_one();
    }

    fn tell(&self) {
        let progress = self.line().progress.clone();
        self.report(&progress);
    }

    fn report(&self, progress: &Progress) {
        self.app
            .emit("core", json!({ "kind": "saves", "value": progress }))
            .ok();
    }

    /// Changes the progress and tells the page. What a song of an earlier `round` reports is dropped.
    fn mark(&self, round: u64, change: impl FnOnce(&mut Progress)) {
        {
            let mut line = self.line();
            if line.round != round {
                return;
            }
            change(&mut line.progress);
        }
        self.tell();
    }

    /// Waits for a network the listener lets songs come over.
    async fn online(&self, core: &Sonora, round: u64) {
        loop {
            let waiting = if !self.reachable.load(Ordering::Relaxed) {
                Some(Waiting::Offline)
            } else if self.metered.load(Ordering::Relaxed) && core.download_settings().wifi_only {
                Some(Waiting::Metered)
            } else {
                None
            };
            if self.line().progress.waiting != waiting {
                self.mark(round, |progress| progress.waiting = waiting);
            }
            if waiting.is_none() {
                return;
            }
            // The setting may change as well, which nothing reports.
            tokio::select! {
                () = self.woken.notified() => {}
                () = sleep(Duration::from_secs(5)) => {}
            }
        }
    }
}

/// Starts saving whatever is asked for, for as long as the app runs.
pub(crate) fn serve(app: &AppHandle, core: Arc<Sonora>, phone: Phone, caches: &Path) {
    let data = app.path().app_data_dir().unwrap_or_default();
    app.manage(Saver {
        app: app.clone(),
        line: Mutex::default(),
        woken: Notify::new(),
        stopped: Notify::new(),
        reachable: AtomicBool::new(true),
        metered: AtomicBool::new(false),
        owners: Owners::read(data.join("saved.json")),
    });
    let (app, bench) = (app.clone(), caches.join("saving"));
    tauri::async_runtime::spawn(async move {
        // What the last launch left half done.
        std::fs::remove_dir_all(&bench).ok();
        let saver = app.state::<Saver>();
        loop {
            work(&saver, &core, &phone, &bench).await;
            saver.woken.notified().await;
        }
    });
}

/// Saves everything in line.
async fn work(saver: &Saver, core: &Sonora, phone: &Phone, bench: &Path) {
    let mut source: Option<Source> = None;
    let mut there: HashMap<(String, Option<String>), HashSet<String>> = HashMap::new();
    let mut note = String::new();
    loop {
        let (next, done) = {
            let mut line = saver.line();
            let next = line.songs.pop_front();
            // Taken together with the end of the line, so a job that comes now counts from nothing.
            let done = next.is_none().then(|| std::mem::take(&mut line.progress));
            (next, done)
        };
        let Some(song) = next else {
            if let Some(mut done) = done.filter(|done| done.total > 0) {
                done.name = None;
                saver.report(&done);
            }
            break;
        };
        note.clone_from(&song.batch.note);
        let round = song.batch.round;
        // Heard from here on, so a song called off while the notification is drawn is not saved.
        let stopped = saver.stopped.notified();
        saver.mark(round, |progress| {
            progress.name = Some(song.track.name.clone())
        });
        let (through, total) = {
            let progress = &saver.line().progress;
            (progress.through(), progress.total)
        };
        phone.saving(&note, through, total).await;
        if saver.line().round != round {
            // Called off in between.
            continue;
        }

        let arrived = Fraction::default();
        let watch = async {
            loop {
                sleep(TICK).await;
                if let Some(part) = arrived.get() {
                    saver.mark(round, |progress| {
                        progress.job(song.batch.job, |job| job.reach(part))
                    });
                }
            }
        };
        let ended = tokio::select! {
            ended = save(saver, core, phone, bench, &mut source, &mut there, &song, &arrived) => ended,
            () = watch => continue,
            () = stopped => {
                source = None;
                continue;
            }
        };
        let job = song.batch.job;
        match ended {
            Ok(saved) => saver.mark(round, |progress| {
                match saved {
                    true => progress.saved += 1,
                    false => progress.kept += 1,
                }
                progress.job(job, |job| job.pass(false));
            }),
            Err(error) => {
                log::warn!("saves: {} was not saved: {error:#}", song.track.id);
                saver.mark(round, |progress| {
                    progress.failed += 1;
                    progress.job(job, |job| job.pass(true));
                });
            }
        }
    }
    if !note.is_empty() {
        phone.saving(&note, 0, 0).await;
        drop(source);
        std::fs::remove_dir_all(bench).ok();
    }
}

/// Saves one song, or answers false when its file is there already. `arrived` follows the fetch.
#[allow(clippy::too_many_arguments)]
async fn save(
    saver: &Saver,
    core: &Sonora,
    phone: &Phone,
    bench: &Path,
    source: &mut Option<Source>,
    there: &mut HashMap<(String, Option<String>), HashSet<String>>,
    song: &Song,
    arrived: &Fraction,
) -> Result<bool> {
    let Batch {
        provider,
        tree,
        folder,
        ..
    } = &*song.batch;
    let place = (tree.clone(), folder.clone());
    if !there.contains_key(&place) {
        let names = phone.names(tree, folder.as_deref()).await;
        let names = names.context("the folder is out of reach")?;
        let stems = names.iter().map(|name| stem(name).to_owned());
        there.insert(place.clone(), stems.collect());
    }
    let stems = there.get_mut(&place).expect("was just put there");
    // An album and a playlist number their songs. A song on its own may share its name with another
    // recording, which then gets a name of its own.
    let owner = folder
        .is_none()
        .then(|| format!("{provider} {}", song.track.id));
    let free = match &owner {
        Some(owner) => saver.owners.free(tree, &song.stem, owner, stems),
        None => (!stems.contains(&song.stem)).then(|| song.stem.clone()),
    };
    let Some(free) = free else {
        return Ok(false);
    };

    let mut rests = RESTS.iter();
    let file = loop {
        saver.online(core, song.batch.round).await;
        let fetched = async {
            if source
                .as_ref()
                .is_none_or(|open| open.provider != *provider)
            {
                *source = None;
                *source = Some(Source::open(core, provider, bench)?);
            }
            let source = source.as_ref().expect("was just opened");
            source.fetch(&song.track.id, arrived).await
        };
        match fetched.await {
            Ok(file) => break file,
            Err(error) => {
                let Some(rest) = rests.next() else {
                    return Err(error);
                };
                log::info!("saves: {} goes again: {error:#}", song.track.id);
                // A session that was renewed meanwhile has a new engine.
                *source = None;
                sleep(*rest).await;
            }
        }
    };

    let extension = file.extension().and_then(|found| found.to_str());
    let extension = extension.context("the file is of no known kind")?;
    let name = format!("{free}.{extension}");
    let saved = phone.save_file(tree, folder.as_deref(), &name, &file).await;
    std::fs::remove_file(&file).ok();
    ensure!(saved, "the folder did not take the file");
    if let Some(owner) = owner {
        saver.owners.keep(tree, &free, owner);
    }
    stems.insert(free);
    Ok(true)
}

/// Which song each file that was saved on its own is, by the folder and the name without an extension.
struct Owners {
    path: PathBuf,
    songs: Mutex<HashMap<String, String>>,
}

impl Owners {
    fn read(path: PathBuf) -> Self {
        let kept = std::fs::read(&path).ok();
        let songs = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
        Self {
            path,
            songs: Mutex::new(songs.unwrap_or_default()),
        }
    }

    fn songs(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.songs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn key(tree: &str, stem: &str) -> String {
        format!("{tree}\n{stem}")
    }

    /// The name for the song `owner` in `tree` among the files there, whose names without an extension
    /// are `stems`, or nothing when it is there. A file nobody is known to own counts as the song, as
    /// one saved before this was kept.
    fn free(
        &self,
        tree: &str,
        wanted: &str,
        owner: &str,
        stems: &HashSet<String>,
    ) -> Option<String> {
        let songs = self.songs();
        let owned = |(key, by): (&String, &String)| {
            by == owner
                && key
                    .split_once('\n')
                    .is_some_and(|(at, stem)| at == tree && stems.contains(stem))
        };
        let unknown = stems.contains(wanted) && !songs.contains_key(&Self::key(tree, wanted));
        if unknown || songs.iter().any(owned) {
            return None;
        }
        let numbered = (2..).map(|at| format!("{wanted} ({at})"));
        std::iter::once(wanted.to_owned())
            .chain(numbered)
            .find(|name| !stems.contains(name))
    }

    fn keep(&self, tree: &str, stem: &str, owner: String) {
        let mut songs = self.songs();
        songs.insert(Self::key(tree, stem), owner);
        let written = serde_json::to_vec(&*songs)
            .map_err(std::io::Error::from)
            .and_then(|text| std::fs::write(&self.path, text));
        if let Err(error) = written {
            log::warn!("saves: cannot note which song a file is: {error}");
        }
    }
}

/// An engine of one account that fetches into a vault of its own.
struct Source {
    provider: String,
    player: Option<Box<dyn Player>>,
    vault: Arc<Vault>,
}

impl Source {
    fn open(core: &Sonora, provider: &str, bench: &Path) -> Result<Self> {
        std::fs::remove_dir_all(bench).ok();
        std::fs::create_dir_all(bench).context("cannot make a folder to work in")?;
        let vault = Arc::new(Vault::new(bench.join("cache"), bench.join("kept"), 0));
        vault.set_caching(false);
        vault.unlock(&Vault::new_master()?);
        // The default asks for the best there is, and for a server's own file as it lies there.
        let (player, _) = core.engines(provider)?.start(PlaybackConfig {
            tuning: Tuning::default(),
            position_interval: Duration::from_secs(1),
            gain: 1.,
            equalizer: EqualizerWriter::new(false, false, Curve::bands(&[])).reader(),
            meter: music::Meter::default(),
            analyzer: music::Analyzer::default(),
            vault: Some(vault.clone()),
        });
        Ok(Self {
            provider: provider.to_owned(),
            player: Some(player),
            vault,
        })
    }

    /// Fetches a song and answers with its file, which its extension describes.
    async fn fetch(&self, id: &str, arrived: &Fraction) -> Result<PathBuf> {
        let player = self.player.as_ref().expect("only the drop takes it");
        player.download(&TrackId::from(id), arrived.clone()).await?;
        let vault = self.vault.clone();
        let service = SERVICES
            .into_iter()
            .find(|service| *service == kind(&self.provider))
            .context("songs of this service are not saved")?;
        let found = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf> {
            // Nothing else lies here, since every song leaves the folder before the next one comes.
            for item in std::fs::read_dir(vault.downloads_of(service)?)? {
                let path = item?.path();
                if path.is_file() && path.extension().is_some() {
                    return Ok(path);
                }
            }
            bail!("the server sent no file")
        });
        found.await.context("the work broke off")?
    }
}

impl Drop for Source {
    /// An engine waits in its drop for its own threads, which can take seconds.
    fn drop(&mut self) {
        let player = self.player.take();
        std::thread::spawn(move || drop(player));
    }
}

/// The service an account is of.
fn kind(provider: &str) -> &str {
    music::credentials::kind(provider)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// `text` as the name of a file or a folder on any file system a phone or a card may have.
fn plain(text: &str) -> String {
    let mut name: String = text
        .chars()
        .map(|char| match char {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            char if char.is_control() => '_',
            char => char,
        })
        .collect();
    let end = (0..=NAME.min(name.len()))
        .rev()
        .find(|at| name.is_char_boundary(*at))
        .unwrap_or_default();
    name.truncate(end);
    // A leading dot hides a file, and some cards take no dot or space at the end.
    let name = name.trim().trim_matches('.').trim();
    match name.is_empty() {
        true => "_".to_owned(),
        false => name.to_owned(),
    }
}

/// The folder of a job's own, which a single song has none of.
fn folder(job: &Job) -> Option<String> {
    match (job.kind, job.artists.as_deref()) {
        (Kind::Song, _) => None,
        (Kind::Album, Some(artists)) if !artists.is_empty() => {
            Some(plain(&format!("{artists} - {}", job.name)))
        }
        _ => Some(plain(&job.name)),
    }
}

/// What the files of a job are called, in its order. They sort as the album or the playlist does.
fn stems(kind: Kind, tracks: &[Track]) -> Vec<String> {
    let discs = tracks.iter().any(|track| track.disc_number > 1);
    let width = tracks.len().to_string().len().max(2);
    let named = |track: &Track| match track.artists.is_empty() {
        true => track.name.clone(),
        false => format!("{} - {}", track.artists, track.name),
    };
    tracks
        .iter()
        .enumerate()
        .map(|(at, track)| match kind {
            Kind::Song => plain(&named(track)),
            Kind::Playlist => format!("{:0width$} {}", at + 1, plain(&named(track))),
            Kind::Album => {
                let number = match track.track_number {
                    0 => at as u32 + 1,
                    number => number,
                };
                let name = plain(&track.name);
                match discs {
                    true => format!("{}-{number:0width$} {name}", track.disc_number.max(1)),
                    false => format!("{number:0width$} {name}"),
                }
            }
        })
        .collect()
}

/// Where each of the songs `ids` of an account stands among its downloads, and how much of it is in.
#[tauri::command(async)]
pub(crate) fn track_downloads(
    core: State<'_, Core>,
    provider: String,
    ids: Vec<String>,
) -> Vec<Option<(DownloadState, f32)>> {
    core.0.track_downloads(&provider, &ids)
}

/// The folder songs are saved in.
#[tauri::command]
pub(crate) async fn saving_folder(phone: State<'_, Phone>) -> Result<Option<Folder>, ()> {
    Ok(phone.folder().await)
}

/// Lets the listener choose the folder songs are saved in.
#[tauri::command]
pub(crate) async fn pick_saving_folder(phone: State<'_, Phone>) -> Result<Option<Folder>, ()> {
    Ok(phone.pick_folder().await)
}

/// Puts songs in line to be saved and answers how many those are. Nothing is without a folder.
#[tauri::command]
pub(crate) async fn save_songs(
    phone: State<'_, Phone>,
    saver: State<'_, Saver>,
    job: Job,
) -> Result<u32, ()> {
    if !SERVICES.contains(&kind(&job.provider)) {
        return Err(());
    }
    let tree = phone.folder().await.ok_or(())?.tree;
    let stems = stems(job.kind, &job.tracks);
    let folder = folder(&job);
    let tracks: Vec<_> = job
        .tracks
        .into_iter()
        .zip(stems)
        .filter(|(track, _)| track.playable && !track.id.is_empty())
        .collect();
    let count = tracks.len() as u32;
    if count == 0 {
        return Ok(0);
    }
    {
        // The place among the jobs is only known while nobody else adds one.
        let mut line = saver.line();
        let batch = Arc::new(Batch {
            round: line.round,
            job: line.progress.jobs.len(),
            folder,
            provider: job.provider.clone(),
            tree,
            note: job.note,
        });
        line.progress.total += count;
        line.progress.jobs.push(Standing {
            provider: job.provider,
            kind: job.kind,
            id: job.id,
            name: job.name,
            cover: job.cover,
            total: count,
            through: 0,
            failed: 0,
            share: 0.,
        });
        line.songs
            .extend(tracks.into_iter().map(|(track, stem)| Song {
                batch: batch.clone(),
                track,
                stem,
            }));
    }
    saver.tell();
    saver.woken.notify_one();
    Ok(count)
}

/// How far saving is.
#[tauri::command]
pub(crate) fn saves_now(saver: State<'_, Saver>) -> Progress {
    saver.line().progress.clone()
}

/// Calls off everything that is not saved yet.
#[tauri::command]
pub(crate) fn cancel_saves(saver: State<'_, Saver>) {
    {
        let mut line = saver.line();
        if line.progress.total == 0 {
            return;
        }
        *line = Line {
            round: line.round + 1,
            ..Line::default()
        };
    }
    saver.stopped.notify_waiters();
    saver.tell();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(name: &str, disc: u32, number: u32) -> Track {
        serde_json::from_value(json!({
            "provider": "plex", "id": "1", "name": name, "subtitle": "", "artists": "AC/DC",
            "artistRefs": [], "album": "", "albumId": null, "cover": null, "durationMs": 0,
            "explicit": false, "playable": true, "trackNumber": number, "discNumber": disc,
        }))
        .unwrap()
    }

    #[test]
    fn names_hold_nothing_a_card_refuses() {
        assert_eq!(plain("AC/DC: Live?"), "AC_DC_ Live_");
        assert_eq!(plain("..hidden. "), "hidden");
        assert_eq!(plain(" . "), "_");
        // A cut falls between letters, however many bytes they take.
        let long = plain(&"é".repeat(300));
        assert_eq!(long.len(), NAME);
    }

    #[test]
    fn files_sort_as_the_album_does() {
        let one = [track("A", 1, 1), track("B", 1, 2)];
        assert_eq!(stems(Kind::Album, &one), ["01 A", "02 B"]);
        let two = [track("A", 1, 1), track("B", 2, 1)];
        assert_eq!(stems(Kind::Album, &two), ["1-01 A", "2-01 B"]);
        assert_eq!(stems(Kind::Playlist, &two)[1], "02 AC_DC - B");
    }

    #[test]
    fn two_recordings_of_one_name_both_get_a_file() {
        let owners = Owners {
            path: std::env::temp_dir().join("sonora-test-owners.json"),
            songs: Mutex::default(),
        };
        let free = |owner: &str, names: &[&str]| {
            let stems = names.iter().map(|name| stem(name).to_owned()).collect();
            owners.free("tree", "A - B", owner, &stems)
        };
        assert_eq!(free("studio", &[]).as_deref(), Some("A - B"));
        // Saved before it was noted whose it is.
        assert_eq!(free("studio", &["A - B.m4a"]), None);
        owners
            .songs()
            .insert(Owners::key("tree", "A - B"), "studio".into());
        assert_eq!(free("studio", &["A - B.m4a"]), None);
        assert_eq!(free("live", &["A - B.m4a"]).as_deref(), Some("A - B (2)"));
        owners
            .songs()
            .insert(Owners::key("tree", "A - B (2)"), "live".into());
        // Found behind the gap the other one left, and the other goes back into it.
        assert_eq!(free("live", &["A - B (2).m4a"]), None);
        let name = free("studio", &["A - B (2).m4a"]);
        assert_eq!(name.as_deref(), Some("A - B"));
        // However many before it were deleted.
        owners
            .songs()
            .insert(Owners::key("tree", "A - B (3)"), "demo".into());
        assert_eq!(free("demo", &["A - B (3).m4a"]), None);
    }

    #[test]
    fn a_dot_in_a_title_is_no_extension() {
        assert_eq!(stem("01 Mr. Blue.m4a"), "01 Mr. Blue");
    }
}
