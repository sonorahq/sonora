use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use music::features::PlaylistOrder;
use music::{MusicApi, MusicProvider};
use youtube::YouTubeProvider;

const NAME: &str = "Sonora live reorder test — safe to delete";
const TRACKS: usize = 6;
const MOVES: usize = 10;
/// Shorter than the pause the library waits before it writes an order, so every move lands
/// while YouTube's listing still trails the one before it.
const PACE: Duration = Duration::from_millis(300);
const VERIFY_ATTEMPTS: usize = 15;

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected YouTube Music account"]
async fn youtube_reorders_a_playlist_move_after_move() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let provider = YouTubeProvider::new();
    let session = provider
        .restore()
        .await?
        .context("YouTube Music has no stored Sonora session")?;
    if !session.authenticated {
        bail!("YouTube Music restored a guest session, not an account");
    }
    let order = session
        .features
        .get::<dyn PlaylistOrder>()
        .context("the provider does not offer playlist order")?;
    let api = session.api.as_ref();
    let picks: Vec<String> = api
        .search("daft punk")
        .await?
        .iter()
        .filter_map(|track| track.id.as_ref().map(ToString::to_string))
        .take(TRACKS)
        .collect();
    ensure!(
        picks.len() == TRACKS,
        "the search found only {} tracks",
        picks.len()
    );
    let playlist_id = api.create_playlist(NAME).await?;

    let exercise = async {
        for pick in &picks {
            api.add_track_to_playlist(&playlist_id, pick).await?;
        }
        let mut seen = settled(api, &playlist_id, &picks).await?;
        for step in 0..MOVES {
            let mut wanted = seen.clone();
            let (from, to) = (step % TRACKS, (step * 3 + 1) % TRACKS);
            music::order::move_item(&mut wanted, from, to);
            order
                .reorder_playlist(&playlist_id, &seen, &wanted)
                .await
                .with_context(|| format!("move {step} from {from} to {to} was refused"))?;
            seen = wanted;
            tokio::time::sleep(PACE).await;
        }
        settled(api, &playlist_id, &seen).await.map(|_| ())
    }
    .await;

    let cleanup = api.delete_playlist(&playlist_id).await;
    match (exercise, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error.context("reorder failed; playlist deleted")),
        (Ok(()), Err(error)) => Err(error.context("reorder passed but cleanup failed")),
        (Err(exercise), Err(cleanup)) => Err(anyhow!(
            "reorder failed: {exercise:#}; deleting the playlist also failed: {cleanup:#}"
        )),
    }
}

/// Waits until the playlist lists `expected`, since its listing trails every edit.
async fn settled(
    api: &dyn MusicApi,
    playlist_id: &str,
    expected: &[String],
) -> Result<Vec<String>> {
    let mut listed = Vec::new();
    for _ in 0..VERIFY_ATTEMPTS {
        listed = api
            .playlist_tracks(playlist_id)
            .await?
            .iter()
            .filter_map(|track| track.id.as_ref().map(ToString::to_string))
            .collect();
        if listed == expected {
            return Ok(listed);
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("playlist {playlist_id} lists {listed:?}, not {expected:?}")
}
