use std::sync::Arc;

use gpui::{Context, Entity, Task};
use music::{ItemId, MusicApi, Track};
use tokio::task::JoinSet;

use crate::library::Shelf;
use crate::session::{Session, SessionEvent};
use crate::{Io, Playback, join};

/// The Shuffle of a folder page. A folder holds playlists rather than tracks, so playing one
/// reads every playlist inside it first, and this owns that read.
pub struct FolderShuffle {
    session: Entity<Session>,
    playback: Entity<Playback>,
    io: Io,
    gathering: Option<Task<()>>,
}

impl FolderShuffle {
    pub fn new(
        session: Entity<Session>,
        playback: Entity<Playback>,
        io: Io,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut) {
                this.gathering = None;
                cx.notify();
            }
        })
        .detach();

        Self {
            session,
            playback,
            io,
            gathering: None,
        }
    }

    /// Whether a folder is still being read. The page's button waits on this.
    pub fn gathering(&self) -> bool {
        self.gathering.is_some()
    }

    /// Reads every playlist in `playlists` and starts their tracks shuffled. A playlist that
    /// fails to load is left out rather than failing the lot, and a second press while one read
    /// runs does nothing. Anything the listener starts before the reads finish wins over it.
    pub fn play(&mut self, shelf: Shelf, playlists: Vec<ItemId>, cx: &mut Context<Self>) {
        if playlists.is_empty() || self.gathering.is_some() {
            return;
        }
        let Some(client) = self.session.read(cx).client_of(shelf) else {
            return;
        };

        let io = self.io.clone();
        let playback = self.playback.clone();
        let claimed = playback.update(cx, |playback, _| playback.claim_start());
        self.gathering = Some(cx.spawn(async move |this, cx| {
            let tracks =
                join(io.spawn(async move { anyhow::Ok(gather(client, playlists).await) })).await;

            this.update(cx, |this, cx| {
                this.gathering = None;
                let moved_on = playback.read(cx).starts() != claimed;
                match tracks {
                    Ok(_) if moved_on => {}
                    Ok(tracks) if tracks.is_empty() => {}
                    Ok(tracks) => playback.update(cx, |playback, cx| {
                        playback.shuffle_any(tracks, None, cx);
                    }),
                    Err(error) => log::warn!("library: cannot read a folder: {error:#}"),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

/// Every track of every playlist named, read at once. Their order does not matter, since what
/// comes back is shuffled.
async fn gather(client: Arc<dyn MusicApi>, playlists: Vec<ItemId>) -> Vec<Track> {
    let mut reads = JoinSet::new();
    for id in playlists {
        let client = client.clone();
        reads.spawn(async move {
            let read = client.playlist_tracks(id.as_str()).await;
            (id, read)
        });
    }

    let mut tracks = Vec::new();
    while let Some(read) = reads.join_next().await {
        match read {
            Ok((_, Ok(listed))) => tracks.extend(listed),
            Ok((id, Err(error))) => {
                log::warn!("library: cannot read {id:?} in a folder: {error:#}")
            }
            Err(error) => log::warn!("library: a folder read did not finish: {error:#}"),
        }
    }
    tracks
}
