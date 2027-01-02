//! A headless read of a music folder for the web server: the same tag, album and artist rules
//! the desktop local provider uses, without the index, progress and saved playlists around it.
//!
//! Track ids come back relative to the scanned folder so the server never exposes absolute paths
//! to a browser. Covers stay as the `file://` urls the shared tag reader writes; the server turns
//! them into short-lived signed links.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use music::{Album, SavedArtist, Track, TrackId};

use super::scan::{self, Look};
use super::wire::{self, Tagged};

/// Everything one folder gives the server: its tracks, grouped albums and grouped artists.
#[derive(Default)]
pub struct Catalog {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<SavedArtist>,
}

/// Reads `root` recursively and groups its tracks into albums and artists.
pub fn scan(root: &Path, cache_dir: &Path) -> Result<Catalog> {
    let root = std::fs::canonicalize(root)
        .with_context(|| format!("cannot open the library folder {}", root.display()))?;
    let mut files = Vec::new();
    let mut folders = Vec::new();
    walk(&root, &mut files, &mut folders)?;
    files.sort();
    folders.sort();

    let mut paths = Vec::with_capacity(files.len());
    let mut parsed = Vec::with_capacity(files.len());
    for path in files {
        let tagged = scan::read_one(&path, std::slice::from_ref(&root), cache_dir)
            .unwrap_or_else(|| fallback(&path));
        paths.push(path);
        parsed.push(tagged);
    }

    let named: HashSet<String> = parsed
        .iter()
        .flat_map(|tagged| tagged.track.artist_refs.iter())
        .map(|artist| wire::artist_id(&artist.name))
        .collect();
    let looks: Vec<Look> = folders
        .iter()
        .map(|folder| {
            let images = images_in(folder);
            let artist = wire::artist_id(&scan::folder_name(folder));
            let belongs = named.contains(&artist);
            Look {
                path: folder.clone(),
                mtime: 0,
                cover: wire::cover_among(&images),
                portrait: belongs.then(|| wire::portrait_among(&images)).flatten(),
                banner: belongs.then(|| wire::banner_among(&images)).flatten(),
                fresh: true,
            }
        })
        .collect();

    let art: HashMap<&Path, &String> = looks
        .iter()
        .filter_map(|look| Some((look.path.as_path(), look.cover.as_ref()?)))
        .collect();
    for (path, tagged) in paths.iter().zip(parsed.iter_mut()) {
        let track = &mut tagged.track;
        if track
            .cover
            .as_deref()
            .is_some_and(|cover| wire::is_embedded(cover, cache_dir))
        {
            continue;
        }
        let album = wire::album_folder(path);
        track.cover = path
            .parent()
            .and_then(|dir| art.get(dir))
            .or_else(|| art.get(album))
            .map(|cover| cover.as_str().into());
    }

    let mut portraits: HashMap<String, String> = HashMap::new();
    let mut banners: HashMap<String, String> = HashMap::new();
    for look in &looks {
        if look.portrait.is_none() && look.banner.is_none() {
            continue;
        }
        let artist = wire::artist_id(&scan::folder_name(&look.path));
        if !named.contains(&artist) {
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

    let albums = scan::group_albums(&parsed, &looks);
    let artists = scan::group_artists(&parsed, &portraits, &albums);
    let mut tracks: Vec<Track> = parsed.into_iter().map(|tagged| tagged.track).collect();
    for track in &mut tracks {
        if let Some(TrackId::Local(absolute)) = track.id.as_ref()
            && let Ok(relative) = absolute.strip_prefix(&root)
        {
            track.id = Some(TrackId::Local(relative.to_path_buf()));
        }
    }
    music::share_text(&mut tracks);
    Ok(Catalog {
        tracks,
        albums,
        artists,
    })
}

/// A track a browser may still play even when the tag reader could not open it, with the file
/// name standing in for its tags.
fn fallback(path: &Path) -> Tagged {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    Tagged {
        track: Track {
            id: Some(wire::track_id(path)),
            name,
            playable: true,
            ..Track::default()
        },
        fingerprint: None,
        readable: false,
        album_artist: None,
        album_artists: Vec::new(),
        year: 0,
        release: None,
        label: String::new(),
    }
}

/// Collects audio files and every folder in sorted order, skipping hidden entries.
fn walk(dir: &Path, files: &mut Vec<PathBuf>, folders: &mut Vec<PathBuf>) -> Result<()> {
    folders.push(dir.to_path_buf());
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .with_context(|| format!("cannot list {}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            walk(&path, files, folders)?;
        } else if kind.is_file() && scan::is_audio_file(&path) {
            files.push(path);
        }
    }
    Ok(())
}

/// The image files in `dir` that can name a cover, portrait or banner.
fn images_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    listing
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.file_name().is_some_and(wire::is_art))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::scan;

    #[test]
    fn reads_tags_groups_albums_and_keeps_ids_relative() {
        let dir = tempfile::tempdir().unwrap();
        let album = dir.path().join("Artist").join("Album (2020)");
        std::fs::create_dir_all(&album).unwrap();
        std::fs::write(album.join("cover.jpg"), [0xFF, 0xD8, 0xFF]).unwrap();
        let first = album.join("01 - First.wav");
        let second = album.join("02 - Second.wav");
        write_tone(&first, 1.0);
        write_tone(&second, 2.0);

        let catalog = scan(dir.path(), &dir.path().join(".covers")).unwrap();
        assert_eq!(catalog.tracks.len(), 2);
        let ids: Vec<String> = catalog
            .tracks
            .iter()
            .filter_map(|track| track.id.as_ref().map(ToString::to_string))
            .collect();
        assert_eq!(
            ids,
            [
                "local:Artist/Album (2020)/01 - First.wav",
                "local:Artist/Album (2020)/02 - Second.wav"
            ]
        );
        // Both files belong to one album and one artist carved from the folder path.
        assert_eq!(catalog.albums.len(), 1);
        assert_eq!(catalog.artists.len(), 1);
        let track = &catalog.tracks[0];
        assert_eq!(track.name, "First");
        assert_eq!(track.artists.as_ref(), "Artist");
        assert_eq!(track.album.as_ref(), "Album");
        assert!(track.duration.as_secs_f64() >= 0.9);
        let cover = catalog.albums[0].cover.as_deref().unwrap();
        assert!(cover.starts_with("file://"));
    }

    #[test]
    fn keeps_an_unreadable_audio_file_with_a_filename_fallback() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("song.mp3"), b"not really audio").unwrap();
        let catalog = scan(dir.path(), &dir.path().join(".covers")).unwrap();
        assert_eq!(catalog.tracks.len(), 1);
        assert_eq!(catalog.tracks[0].name, "song");
        assert_eq!(
            catalog.tracks[0].id.as_ref().map(ToString::to_string),
            Some("local:song.mp3".to_owned())
        );
        assert!(catalog.albums.is_empty());
    }

    fn write_tone(path: &std::path::Path, seconds: f32) {
        let rate = 8_000u32;
        let frames = (rate as f32 * seconds) as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for index in 0..frames {
            let value = (index as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.2;
            samples.push((value * i16::MAX as f32) as i16);
            samples.push((value * i16::MAX as f32) as i16);
        }
        let bytes = samples.len() * 2;
        let mut out = Vec::with_capacity(44 + bytes);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + bytes) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * 4).to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(bytes as u32).to_le_bytes());
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, out).unwrap();
    }
}
