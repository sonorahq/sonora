//! Songs saved as files in a folder the listener chose. An album and a playlist get a folder of their
//! own there, each with its own copies.
//!
//! The core's downloads stay as they are: they play inside Sonora and lie where only it reads them.
//! This fetches each song once more with an engine of its own into a vault that is thrown away, and
//! hands the file to the system. The services are those whose songs are plain files, the listener's
//! own Plex and Jellyfin servers, and YouTube Music.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use lofty::config::WriteOptions;
use lofty::file::TaggedFileExt as _;
use lofty::picture::{Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::Tag;
use music::equalizer::{Curve, EqualizerWriter};
use music::vault::Vault;
use music::{Fraction, PlaybackConfig, Player, TrackId, Tuning};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sonora_core::{DownloadState, Sonora, Track};
use tauri::{AppHandle, Emitter as _, Manager as _, State};
use tokio::sync::Notify;
use tokio::time::sleep;

use crate::phone::{Folder, Phone};
use crate::{Core, covers};

const YOUTUBE: &str = "youtube";
/// The services songs are saved from.
const SERVICES: [&str; 3] = [YOUTUBE, "plex", "jellyfin"];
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
    year: Option<i32>,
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
    /// Its place among the jobs of the progress.
    job: usize,
    provider: String,
    tree: String,
    folder: Option<String>,
    artists: Option<String>,
    year: Option<i32>,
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

    /// Changes the progress and tells the page. What a cancelled song still reports is dropped.
    fn mark(&self, change: impl FnOnce(&mut Progress)) {
        {
            let mut line = self.line();
            if line.progress.total == 0 {
                return;
            }
            change(&mut line.progress);
        }
        self.tell();
    }

    /// Waits for a network the listener lets songs come over.
    async fn online(&self, core: &Sonora) {
        loop {
            let waiting = if !self.reachable.load(Ordering::Relaxed) {
                Some(Waiting::Offline)
            } else if self.metered.load(Ordering::Relaxed) && core.download_settings().wifi_only {
                Some(Waiting::Metered)
            } else {
                None
            };
            if self.line().progress.waiting != waiting {
                self.mark(|progress| progress.waiting = waiting);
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
    app.manage(Saver {
        app: app.clone(),
        line: Mutex::default(),
        woken: Notify::new(),
        stopped: Notify::new(),
        reachable: AtomicBool::new(true),
        metered: AtomicBool::new(false),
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
    let mut there: HashMap<(String, Option<String>), Vec<String>> = HashMap::new();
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
        saver.mark(|progress| progress.name = Some(song.track.name.clone()));
        let (through, total) = {
            let progress = &saver.line().progress;
            (progress.through(), progress.total)
        };
        phone.saving(&note, through, total).await;
        if saver.line().progress.total == 0 {
            // Called off in between.
            continue;
        }

        let arrived = Fraction::default();
        let watch = async {
            loop {
                sleep(TICK).await;
                if let Some(part) = arrived.get() {
                    saver.mark(|progress| progress.job(song.batch.job, |job| job.reach(part)));
                }
            }
        };
        let ended = tokio::select! {
            ended = save(saver, core, phone, bench, &mut source, &mut there, &song, &arrived) => ended,
            () = watch => continue,
            () = saver.stopped.notified() => {
                source = None;
                continue;
            }
        };
        let job = song.batch.job;
        match ended {
            Ok(saved) => saver.mark(|progress| {
                match saved {
                    true => progress.saved += 1,
                    false => progress.kept += 1,
                }
                progress.job(job, |job| job.pass(false));
            }),
            Err(error) => {
                log::warn!("saves: {} was not saved: {error:#}", song.track.id);
                saver.mark(|progress| {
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
    there: &mut HashMap<(String, Option<String>), Vec<String>>,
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
        there.insert(place.clone(), names);
    }
    let names = there.get_mut(&place).expect("was just put there");
    if names.iter().any(|name| stem(name) == song.stem) {
        return Ok(false);
    }

    let mut rests = RESTS.iter();
    let file = loop {
        saver.online(core).await;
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

    let file = match kind(provider) {
        YOUTUBE => dress(core, phone, song, file).await?,
        // A file of the listener's own server is theirs as it is.
        _ => file,
    };
    let extension = file.extension().and_then(|found| found.to_str());
    let name = format!("{}.{}", song.stem, extension.unwrap_or("m4a"));
    let saved = phone.save_file(tree, folder.as_deref(), &name, &file).await;
    std::fs::remove_file(&file).ok();
    ensure!(saved, "the folder did not take the file");
    names.push(name);
    Ok(true)
}

/// Makes a file other players read well out of what YouTube sends, and writes into it what the song
/// is.
async fn dress(core: &Sonora, phone: &Phone, song: &Song, raw: PathBuf) -> Result<PathBuf> {
    if raw.extension().is_none_or(|extension| extension != "m4a") {
        return Ok(raw);
    }
    let whole = raw.with_file_name("whole.m4a");
    let file = match phone.repack(&raw, &whole).await {
        true => {
            std::fs::remove_file(&raw).ok();
            whole
        }
        // It plays nearly everywhere as it came, so it is better than nothing.
        false => raw,
    };
    let Track {
        provider,
        cover,
        album_id,
        ..
    } = &song.track;
    let picture = match cover {
        Some(cover) => {
            let large = core
                .song_cover(provider.clone(), cover.clone(), album_id.clone())
                .await;
            let address = large.ok().flatten().unwrap_or_else(|| cover.clone());
            covers::picture(core, address).await
        }
        None => None,
    };
    let (track, batch, path) = (song.track.clone(), song.batch.clone(), file.clone());
    let written =
        tauri::async_runtime::spawn_blocking(move || label(&path, &track, &batch, picture)).await;
    if let Err(error) = written.context("the work broke off").and_then(|done| done) {
        log::warn!("saves: {} goes without tags: {error:#}", song.track.id);
    }
    Ok(file)
}

/// Writes what is known of a song into its file.
fn label(path: &Path, track: &Track, batch: &Batch, picture: Option<Vec<u8>>) -> Result<()> {
    let mut file = lofty::read_from_path(path).context("cannot read the file")?;
    if file.primary_tag().is_none() {
        file.insert_tag(Tag::new(file.primary_tag_type()));
    }
    let tag = file.primary_tag_mut().context("the file takes no tags")?;
    tag.set_title(track.name.clone());
    tag.set_artist(track.artists.clone());
    if !track.album.is_empty() {
        tag.set_album(track.album.clone());
    }
    if track.track_number > 0 {
        tag.set_track(track.track_number);
    }
    if track.disc_number > 0 {
        tag.set_disk(track.disc_number);
    }
    if let Some(artists) = &batch.artists {
        tag.insert_text(ItemKey::AlbumArtist, artists.clone());
    }
    if let Some(year) = batch.year.filter(|year| *year > 0) {
        tag.insert_text(ItemKey::RecordingDate, year.to_string());
    }
    if let Some(mut picture) =
        picture.and_then(|bytes| Picture::from_reader(&mut bytes.as_slice()).ok())
    {
        picture.set_pic_type(PictureType::CoverFront);
        tag.push_picture(picture);
    }
    file.save_to_path(path, WriteOptions::default())
        .context("cannot write the tags")
}

/// An engine of one account that fetches into a vault of its own.
struct Source {
    provider: String,
    player: Option<Box<dyn Player>>,
    vault: Arc<Vault>,
    bench: PathBuf,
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
            bench: bench.to_owned(),
        })
    }

    /// Fetches a song and answers with its file, which its extension describes.
    async fn fetch(&self, id: &str, arrived: &Fraction) -> Result<PathBuf> {
        let player = self.player.as_ref().expect("only the drop takes it");
        player.download(&TrackId::from(id), arrived.clone()).await?;
        let (vault, bench, id) = (self.vault.clone(), self.bench.clone(), id.to_owned());
        let service = SERVICES
            .into_iter()
            .find(|service| *service == kind(&self.provider))
            .context("songs of this service are not saved")?;
        let found = tauri::async_runtime::spawn_blocking(move || -> Result<PathBuf> {
            // A service that sends plain files has them kept as such. Nothing else lies here, since
            // every song leaves the folder before the next one comes.
            for item in std::fs::read_dir(vault.downloads_of(service)?)? {
                let path = item?.path();
                if path.is_file() && path.extension().is_some() {
                    return Ok(path);
                }
            }
            let shelf = vault.shelf(service);
            let (_, mut sealed) = shelf.open_pinned(&id).context("the song did not stay")?;
            let raw = bench.join("raw");
            std::io::copy(&mut sealed, &mut std::fs::File::create(&raw)?)?;
            shelf.discard(&id);
            let named = raw.with_extension(container(&raw)?);
            std::fs::rename(&raw, &named)?;
            Ok(named)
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

/// The extension of a stream by how it starts.
fn container(path: &Path) -> Result<&'static str> {
    use std::io::Read as _;
    let mut head = [0; 12];
    std::fs::File::open(path)?.read_exact(&mut head)?;
    match &head {
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Ok("m4a"),
        [0x1A, 0x45, 0xDF, 0xA3, ..] => Ok("webm"),
        _ => bail!("the file is of no known kind"),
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
            job: line.progress.jobs.len(),
            folder,
            provider: job.provider.clone(),
            tree,
            artists: job.artists.filter(|_| job.kind == Kind::Album),
            year: job.year,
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
        *line = Line::default();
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
    fn a_dot_in_a_title_is_no_extension() {
        assert_eq!(stem("01 Mr. Blue.m4a"), "01 Mr. Blue");
    }
}
