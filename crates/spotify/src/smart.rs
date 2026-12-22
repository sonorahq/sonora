//! Spotify's smart shuffle, which reads a playlist through a lens that mixes its
//! recommendations in.

use anyhow::Result;
use async_trait::async_trait;
use music::Track;
use music::features::SmartShuffle;
use spotifyapis::proto::connect_state::ContextTrack;
use spotifyapis::proto::sequence_proxy::ResolvedSequence;

use crate::collection;
use crate::connect::sequence;
use crate::session::Session;

/// The provider Spotify gives a song that smart shuffle mixed into a playlist.
pub(crate) const RECOMMENDED: &str = "enhanced_recommendation";
/// Smart shuffle's lens reads playlists alone.
pub(crate) const PLAYLIST_PREFIX: &str = "spotify:playlist:";
/// What a context url ends with when it is read through the lens.
const LENS: &str = "?spotify-apply-lenses=enhance";
/// How many recommendations are read at a time.
const PICKS: usize = 50;

/// The context `uri` as read through the lens.
pub(crate) fn through_lens(uri: &str) -> String {
    format!("{uri}{LENS}")
}

/// Whether a context url names its collection through the lens.
pub(crate) fn names_lens(url: &str) -> bool {
    url.ends_with(LENS)
}

/// Whether the lens mixed `track` in, rather than the playlist holding it.
pub(crate) fn recommended(track: &ContextTrack) -> bool {
    track.metadata.get("provider").map(String::as_str) == Some(RECOMMENDED)
}

/// Reads the playlist `uri` with its recommendations mixed in.
pub(crate) async fn enhanced(session: &Session, uri: &str) -> Result<ResolvedSequence> {
    sequence::resolve(session, &through_lens(uri)).await
}

/// Spotify's recommendations on their own, for the app to mix in.
pub struct Recommendations {
    session: Session,
}

impl Recommendations {
    pub fn new(session: Session) -> Self {
        Self { session }
    }
}

#[async_trait]
impl SmartShuffle for Recommendations {
    async fn recommendations(&self, playlist_id: &str) -> Result<Vec<Track>> {
        let uri = format!("{PLAYLIST_PREFIX}{playlist_id}");
        let mut picks: Vec<String> = enhanced(&self.session, &uri)
            .await?
            .tracks
            .into_iter()
            .filter(recommended)
            .filter_map(|track| track.uri)
            .collect();
        // the lens lists them beside the songs they go with, which a shuffled queue scatters
        fastrand::shuffle(&mut picks);
        picks.truncate(PICKS);
        collection::ordered_tracks(&self.session, &picks, collection::TRACK_DETAILS).await
    }
}
