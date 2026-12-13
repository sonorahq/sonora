use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow, bail};
use deezer::DeezerProvider;
use image::{DynamicImage, ImageFormat, RgbImage};
use local::LocalProvider;
use music::features::PlaylistCovers;
use music::{MusicApi, MusicProvider, ProviderSession, SignIn};
use spotify::SpotifyProvider;
use storage::{Cache, Database};
use subsonic::{SubsonicClient, auth};
use tidal::TidalProvider;
use youtube::YouTubeProvider;

const NAME: &str = "Sonora live cover test - safe to delete";
const VERIFY_ATTEMPTS: usize = 30;

#[tokio::test]
#[ignore = "creates, changes, and deletes a playlist on the connected Spotify account"]
async fn spotify_can_change_a_playlist_cover() -> Result<()> {
    exercise_session(connected(&SpotifyProvider::from_env()).await?).await
}

#[tokio::test]
#[ignore = "creates, changes, and deletes a playlist on the connected YouTube Music account"]
async fn youtube_can_change_a_playlist_cover() -> Result<()> {
    exercise_session(connected(&YouTubeProvider::new()).await?).await
}

#[tokio::test]
#[ignore = "creates, changes, and deletes a playlist on the connected Deezer account"]
async fn deezer_can_change_a_playlist_cover() -> Result<()> {
    exercise_session(connected(&DeezerProvider::new()).await?).await
}

#[tokio::test]
#[ignore = "creates, changes, and deletes a playlist on the connected Tidal account"]
async fn tidal_can_change_a_playlist_cover() -> Result<()> {
    exercise_session(connected(&TidalProvider::new()).await?).await
}

/// Runs against the Navidrome in `SONORA_SUBSONIC_SERVER`, signed in with
/// `SONORA_SUBSONIC_USERNAME` and `SONORA_SUBSONIC_PASSWORD`.
#[tokio::test]
#[ignore = "creates, changes, and deletes a playlist on a Navidrome server"]
async fn navidrome_can_change_a_playlist_cover() -> Result<()> {
    let variable = |name: &str| std::env::var(name).with_context(|| format!("{name} is not set"));
    let username = variable("SONORA_SUBSONIC_USERNAME")?;
    let password = variable("SONORA_SUBSONIC_PASSWORD")?;
    let signature = auth::sign(&username, &password);
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let client = SubsonicClient::new(
        variable("SONORA_SUBSONIC_SERVER")?,
        username,
        password,
        &signature,
        Vec::new(),
    )?;
    if !client.takes_playlist_covers().await {
        bail!("the server is not a Navidrome that takes playlist covers");
    }
    exercise(&client, &client).await
}

#[tokio::test]
#[ignore = "writes a cover into Sonora's data folder"]
async fn local_can_change_a_playlist_cover() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let provider = LocalProvider::new(
        folder.path().join("cache"),
        Database::at(folder.path().join("state.sqlite")),
        Cache::at(folder.path().join("cache.sqlite")),
    );
    let (_, input) = tokio::sync::mpsc::unbounded_channel();
    let session = provider
        .sign_in(SignIn::Path(Vec::new()), Arc::new(|_| {}), input)
        .await?;
    exercise_session(session).await
}

async fn connected(provider: &dyn MusicProvider) -> Result<ProviderSession> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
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
    if !session.features.has::<dyn PlaylistCovers>() {
        bail!("{} does not offer playlist covers", provider.name());
    }
    Ok(session)
}

/// Runs [`exercise`] through the session's client and its playlist covers.
async fn exercise_session(session: ProviderSession) -> Result<()> {
    let covers = session
        .features
        .get::<dyn PlaylistCovers>()
        .context("the provider does not offer playlist covers")?;
    exercise(session.api.as_ref(), covers.as_ref()).await
}

/// Creates a playlist, gives it a cover, takes the cover off again and deletes it, checking
/// the cover the provider reports after each change. A read that fails counts as not there
/// yet, since YouTube cannot read a playlist for a moment after creating it.
async fn exercise(api: &dyn MusicApi, covers: &dyn PlaylistCovers) -> Result<()> {
    let playlist_id = api.create_playlist(NAME).await?;

    let exercise = async {
        let bare = wait_for(api, &playlist_id, |_| true)
            .await
            .context("the new playlist never became readable")?;
        covers
            .edit_playlist_appearance(&playlist_id, None, Some(&picture()))
            .await
            .context("cannot set the cover")?;
        let custom = wait_for(api, &playlist_id, |now| now.is_some() && *now != bare)
            .await
            .context("the new cover never showed")?;
        println!("{playlist_id}: cover {bare:?} became {custom:?}");

        covers
            .edit_playlist_appearance(&playlist_id, None, None)
            .await
            .context("cannot remove the cover")?;
        wait_for(api, &playlist_id, |now| *now == bare)
            .await
            .context("the provider's own cover never came back")?;
        println!("{playlist_id}: cover went back to {bare:?}");
        Ok::<(), anyhow::Error>(())
    }
    .await;

    let cleanup = api.delete_playlist(&playlist_id).await;
    match (exercise, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error.context("cover cycle failed; playlist deleted")),
        (Ok(()), Err(error)) => Err(error.context("cover cycle passed but cleanup failed")),
        (Err(exercise), Err(cleanup)) => Err(anyhow!(
            "cover cycle failed: {exercise:#}; deleting the playlist also failed: {cleanup:#}"
        )),
    }
}

async fn cover(api: &dyn MusicApi, playlist_id: &str) -> Result<Option<String>> {
    Ok(api.playlist(playlist_id).await?.playlist.cover)
}

async fn wait_for(
    api: &dyn MusicApi,
    playlist_id: &str,
    done: impl Fn(&Option<String>) -> bool,
) -> Result<Option<String>> {
    let mut observed = None;
    for _ in 0..VERIFY_ATTEMPTS {
        match cover(api, playlist_id).await {
            Ok(now) if done(&now) => return Ok(now),
            Ok(now) => observed = Some(format!("{now:?}")),
            Err(error) => observed = Some(format!("{error:#}")),
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    bail!("last observed: {}", observed.unwrap_or_default())
}

/// A wide PNG with a gradient, so the provider gets a picture it has to crop and recompress.
fn picture() -> Vec<u8> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs() as u8)
        .unwrap_or_default();
    let image = RgbImage::from_fn(900, 700, |x, y| {
        image::Rgb([(x / 4) as u8, (y / 3) as u8, stamp.wrapping_mul(37)])
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("a png encodes into memory");
    out
}
