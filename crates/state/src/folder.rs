use gpui::{Context, Entity};
use music::ItemId;

use crate::{Library, Origin, Playback};

/// The Shuffle button of a playlist tree: starts a random playlist from the tree's playlists,
/// shuffled. The playlist's tracks load through [`Playback`] like any other playlist, so nothing
/// waits on reading every playlist first.
pub struct PlaylistShuffle {
    library: Entity<Library>,
    playback: Entity<Playback>,
}

impl PlaylistShuffle {
    pub fn new(library: Entity<Library>, playback: Entity<Playback>) -> Self {
        Self { library, playback }
    }

    /// Starts a random playlist among `playlists`, shuffled, and answers which one it started.
    /// Nothing happens when none of them is in the library.
    pub fn play(&mut self, playlists: Vec<ItemId>, cx: &mut Context<Self>) -> Option<ItemId> {
        let chosen = {
            let library = self.library.read(cx);
            let choices: Vec<(ItemId, String)> = playlists
                .into_iter()
                .filter_map(|id| {
                    let playlist = library.playlist(&id)?;
                    Some((id, playlist.name.clone()))
                })
                .collect();
            fastrand::choice(choices)
        };
        let (id, name) = chosen?;
        let origin = Origin::playlist(id.clone()).named(name);
        self.playback
            .update(cx, |playback, cx| playback.shuffle_origin(origin, cx));
        Some(id)
    }
}
