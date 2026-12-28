//! Covers for the playlists that come without a picture of their own.

use std::time::Duration;

use music::{CoverSize, GenreItem, MusicApi, Playlist};

/// How long a page waits for borrowed covers before it shows the playlists without them.
const PATIENCE: Duration = Duration::from_secs(4);

/// Gives every playlist without a picture the cover of its first song that has one. A playlist
/// the provider has no answer for stays as it is.
pub(crate) async fn covers(api: &dyn MusicApi, playlists: impl IntoIterator<Item = &mut Playlist>) {
    let mut bare: Vec<&mut Playlist> = playlists
        .into_iter()
        .filter(|playlist| playlist.cover.is_none())
        .collect();
    if bare.is_empty() {
        return;
    }
    let ids: Vec<String> = bare
        .iter()
        .map(|playlist| playlist.id.to_string())
        .collect();
    let Ok(found) = tokio::time::timeout(PATIENCE, api.playlist_cover_batch(&ids, 1)).await else {
        log::warn!("covers: {} playlists took too long", ids.len());
        return;
    };
    for (playlist, covers) in bare.iter_mut().zip(found) {
        match covers {
            Ok(covers) => playlist.cover = covers.into_iter().next().map(|cover| large(api, cover)),
            Err(error) => log::warn!("covers: no songs of {}: {error:#}", playlist.id),
        }
    }
}

/// The playlists among the cards of a page.
pub(crate) fn among<'a>(
    items: impl Iterator<Item = &'a mut GenreItem>,
) -> impl Iterator<Item = &'a mut Playlist> {
    items.filter_map(|item| match item {
        GenreItem::Playlist(playlist) => Some(playlist),
        _ => None,
    })
}

/// The large size of a song's cover, or the cover itself when the provider has one size only.
pub(crate) fn large(api: &dyn MusicApi, cover: String) -> String {
    api.cover_at(&cover, CoverSize::Large).unwrap_or(cover)
}
