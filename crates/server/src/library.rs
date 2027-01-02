//! The server's library: the folder's tracks and any provider tracks, grouped into albums and
//! artists once at startup and again on refresh.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use music::{Album, ArtistRef, ItemId, ReleaseType, SavedArtist, Track};

/// Tracks ready for the session and albums and artists ready for the page.
#[derive(Default)]
pub struct Library {
    pub tracks: Vec<Track>,
    pub albums: Vec<Album>,
    pub artists: Vec<SavedArtist>,
}

/// Scans `root` with the desktop tag reader and adds the provider tracks to the same library.
pub fn scan(root: &Path, covers: &Path, providers: &[Track]) -> Result<Library> {
    let catalog = local::catalog::scan(root, covers)?;
    let mut library = Library {
        tracks: catalog.tracks,
        albums: catalog.albums,
        artists: catalog.artists,
    };
    library.tracks.extend(providers.iter().cloned());
    group_providers(&mut library, providers);
    Ok(library)
}

/// Groups provider tracks by the ids their own service gave them; local tracks already carry
/// the groups the folder scan built.
fn group_providers(library: &mut Library, tracks: &[Track]) {
    let mut album_order: Vec<ItemId> = Vec::new();
    let mut albums: HashMap<ItemId, Vec<&Track>> = HashMap::new();
    for track in tracks {
        if let Some(id) = track.album_id.clone() {
            if !albums.contains_key(&id) {
                album_order.push(id.clone());
            }
            albums.entry(id).or_default().push(track);
        }
    }
    for id in album_order {
        let Some(group) = albums.get(&id) else {
            continue;
        };
        let first = group[0];
        let album_artist = first.album_artist.trim();
        let artist_refs = if album_artist.is_empty() {
            first.artist_refs.to_vec()
        } else {
            let matched: Vec<ArtistRef> = group
                .iter()
                .flat_map(|track| track.artist_refs.iter())
                .filter(|artist| artist.name.eq_ignore_ascii_case(album_artist))
                .cloned()
                .collect();
            match matched.is_empty() {
                true => vec![ArtistRef {
                    name: album_artist.to_owned(),
                    id: None,
                    channel: false,
                }],
                false => matched,
            }
        };
        let artists = match album_artist.is_empty() {
            true => first.artists.to_string(),
            false => album_artist.to_owned(),
        };
        let cover = group
            .iter()
            .find_map(|track| track.cover.as_deref().map(str::to_owned));
        let release_date = group.iter().find_map(|track| track.release_date);
        let year = release_date.map_or(0, |date| date.year() as i32);
        let added_at = group.iter().filter_map(|track| track.added_at).max();
        library.albums.push(Album {
            id,
            name: first.album.to_string(),
            artists,
            artist_refs,
            cover: cover.clone(),
            cover_large: cover,
            release_type: ReleaseType::Album,
            year,
            track_count: group.len() as u32,
            release_date,
            label: String::new(),
            copyrights: Vec::new(),
            explicit: false,
            added_at,
        });
    }

    let mut artist_order: Vec<ItemId> = Vec::new();
    let mut artists: HashMap<ItemId, Vec<&Track>> = HashMap::new();
    for track in tracks {
        for artist in track.artist_refs.iter() {
            let Some(id) = artist.id.clone() else {
                continue;
            };
            if !artists.contains_key(&id) {
                artist_order.push(id.clone());
            }
            artists.entry(id).or_default().push(track);
        }
    }
    for id in artist_order {
        let Some(group) = artists.get(&id) else {
            continue;
        };
        let name = group
            .iter()
            .flat_map(|track| track.artist_refs.iter())
            .find(|artist| artist.id.as_ref() == Some(&id))
            .map(|artist| artist.name.clone())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        library.artists.push(SavedArtist {
            id,
            name,
            cover: group
                .iter()
                .find_map(|track| track.cover.as_deref().map(str::to_owned)),
            added_at: group.iter().filter_map(|track| track.added_at).max(),
        });
    }
}
