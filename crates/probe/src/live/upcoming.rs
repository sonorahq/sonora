use anyhow::{Context as _, Result, ensure};
use music::MusicProvider as _;
use music::features::UpcomingReleases;
use spotify::SpotifyProvider;

/// Checks that the read-only hub still works with Sonora's regular Spotify session.
#[tokio::test]
#[ignore = "reads the upcoming releases hub through the stored Spotify session"]
async fn spotify_lists_upcoming_releases() -> Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let session = SpotifyProvider::from_env()
        .restore()
        .await?
        .context("Spotify has no stored Sonora session")?;
    let hub = session
        .features
        .get::<dyn UpcomingReleases>()
        .context("Spotify did not register the upcoming releases hub")?;
    let sections = hub.upcoming_releases().await?;
    let album = sections
        .iter()
        .flat_map(|section| &section.albums)
        .next()
        .context("Spotify returned no upcoming albums")?;
    let id = &album.release.album.id;
    let detail = session
        .api
        .album(id.as_str())
        .await
        .context("Spotify could not open an album from the upcoming releases hub")?;
    ensure!(detail.album.id == *id, "Spotify returned a different album");
    Ok(())
}
