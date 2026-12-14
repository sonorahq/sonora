use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use apple::AppleProvider;
use deezer::DeezerProvider;
use jellyfin::JellyfinProvider;
use music::features::PlaylistOrder;
use music::{MusicApi, MusicProvider};
use plex::PlexProvider;
use tidal::TidalProvider;
use youtube::YouTubeProvider;

const NAME: &str = "Sonora live reorder test — safe to delete";
const TRACKS: usize = 6;
const MOVES: usize = 10;
/// Shorter than the pause the library waits before it writes an order, so every move lands
/// while a provider's listing may still trail the one before it.
const PACE: Duration = Duration::from_millis(300);
const VERIFY_ATTEMPTS: usize = 15;

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected YouTube Music account"]
async fn youtube_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&YouTubeProvider::new(), "daft punk").await
}

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected Tidal account"]
async fn tidal_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&TidalProvider::new(), "daft punk").await
}

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected Apple Music account"]
async fn apple_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&AppleProvider::new(), "daft punk").await
}

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected Deezer account"]
async fn deezer_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&DeezerProvider::new(), "daft punk").await
}

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected Jellyfin server; \
            PROBE_QUERY names songs the server holds"]
async fn jellyfin_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&JellyfinProvider::new(), &query()).await
}

#[tokio::test]
#[ignore = "creates, reorders, and deletes a playlist on the connected Plex server; \
            PROBE_QUERY names songs the server holds"]
async fn plex_reorders_a_playlist_move_after_move() -> Result<()> {
    exercise(&PlexProvider::new(), &query()).await
}

/// Fills a new playlist with six songs `query` finds, moves them ten times in a row the way the
/// library writes a dragged order, checks the provider kept the last one, and deletes it.
async fn exercise(provider: &dyn MusicProvider, query: &str) -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let session = provider
        .restore()
        .await?
        .with_context(|| format!("{} has no stored Sonora session", provider.name()))?;
    if !session.authenticated {
        bail!(
            "{} restored a guest session, not an account",
            provider.name()
        );
    }
    let order = session
        .features
        .get::<dyn PlaylistOrder>()
        .context("the provider does not offer playlist order")?;
    let api = session.api.as_ref();
    let mut picks: Vec<String> = Vec::new();
    for track in api.search(query).await? {
        if let Some(id) = track.id.map(|id| id.to_string())
            && !picks.contains(&id)
        {
            picks.push(id);
        }
    }
    picks.truncate(TRACKS);
    ensure!(
        picks.len() == TRACKS,
        "the search found only {} tracks",
        picks.len()
    );
    let playlist_id = api.create_playlist(NAME).await?;

    let exercise = async {
        api.add_tracks_to_playlist(&playlist_id, &picks).await?;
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

/// Waits until the playlist lists `expected`, since some providers' listings trail every edit.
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

fn query() -> String {
    std::env::var("PROBE_QUERY").unwrap_or_else(|_| "tone".to_owned())
}
