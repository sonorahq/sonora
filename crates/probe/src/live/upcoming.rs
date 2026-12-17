use anyhow::{Context as _, Result, ensure};
use apple::AppleProvider;
use music::MusicProvider;
use music::features::{UpcomingKind, UpcomingReleases};
use spotify::SpotifyProvider;

/// Checks that the read-only hub still works with Sonora's regular Spotify session.
#[tokio::test]
#[ignore = "reads the upcoming releases hub through the stored Spotify session"]
async fn spotify_lists_upcoming_releases() -> Result<()> {
    check(&SpotifyProvider::from_env(), None).await
}

/// Checks that the New tab shelf provides albums Sonora can open using their catalog IDs.
#[tokio::test]
#[ignore = "reads the upcoming releases hub through the stored Apple Music session"]
async fn apple_lists_upcoming_releases() -> Result<()> {
    check(&AppleProvider::new(), Some(UpcomingKind::ComingSoon)).await
}

/// Reads the feed through its registered feature and opens one album from the chosen shelf.
async fn check(provider: &dyn MusicProvider, kind: Option<UpcomingKind>) -> Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let session = provider
        .restore()
        .await?
        .with_context(|| format!("{} has no stored Sonora session", provider.name()))?;
    let hub = session
        .features
        .get::<dyn UpcomingReleases>()
        .context("the provider did not register the upcoming releases hub")?;
    let sections = hub.upcoming_releases().await?;
    let album = sections
        .iter()
        .filter(|section| kind.is_none_or(|kind| section.kind == kind))
        .flat_map(|section| &section.albums)
        .next()
        .context("the provider returned no upcoming albums")?;
    let id = &album.release.album.id;
    let detail = session
        .api
        .album(id.as_str())
        .await
        .context("the provider could not open an album from the upcoming releases hub")?;
    ensure!(
        detail.album.id == *id,
        "the provider returned a different album"
    );
    Ok(())
}
