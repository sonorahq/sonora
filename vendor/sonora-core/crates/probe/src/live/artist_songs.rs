//! Every song of an artist, checked against the track lists of all their releases and for their
//! order. It runs on one
//! stored Sonora session at a time: `SONORA_PROVIDER=tidal SONORA_ARTIST="Nirvana" cargo test -p
//! probe artist_songs -- --ignored --nocapture`.

use std::time::Instant;

use anyhow::{Context as _, Result, bail};
use apple::AppleProvider;
use deezer::DeezerProvider;
use jellyfin::JellyfinProvider;
use music::{MusicApi, MusicProvider, Track};
use plex::PlexProvider;
use soundcloud::SoundCloudProvider;
use spotify::SpotifyProvider;
use subsonic::SubsonicProvider;
use tidal::TidalProvider;
use youtube::YouTubeProvider;

#[tokio::test]
#[ignore = "reads a whole discography through a stored session"]
async fn artist_songs_hold_every_song_of_their_releases() -> Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let variable = |name: &str| std::env::var(name).with_context(|| format!("{name} is not set"));
    let provider: Box<dyn MusicProvider> = match variable("SONORA_PROVIDER")?.as_str() {
        "apple" => Box::new(AppleProvider::new()),
        "deezer" => Box::new(DeezerProvider::new()),
        "jellyfin" => Box::new(JellyfinProvider::new()),
        "plex" => Box::new(PlexProvider::new()),
        "soundcloud" => Box::new(SoundCloudProvider::new()),
        "spotify" => Box::new(SpotifyProvider::from_env()),
        "subsonic" => Box::new(SubsonicProvider::new()),
        "tidal" => Box::new(TidalProvider::new()),
        "youtube" => Box::new(YouTubeProvider::new()),
        other => bail!("no provider is called {other}"),
    };
    let session = provider
        .restore()
        .await?
        .with_context(|| format!("{} has no stored session", provider.name()))?;
    let api = session.api.as_ref();
    let wanted = variable("SONORA_ARTIST")?;
    let found = api.search_artists(&wanted).await?;
    let found = found.first().context("the search finds no such artist")?;
    let id = found.id.as_str();

    let began = Instant::now();
    let played = api.artist_tracks(id).await?;
    let playback = began.elapsed();
    let began = Instant::now();
    let songs = api.all_artist_tracks(id).await?;
    println!(
        "{} ({id}): {} songs for playback in {playback:.1?}, {} in all in {:.1?}",
        found.name,
        played.len(),
        songs.len(),
        began.elapsed()
    );

    let mut last = None;
    for song in &songs {
        if last != song.album_id {
            let date = song.release_date.map(|date| date.to_string());
            println!("{} {}", date.unwrap_or_default(), song.album);
            last = song.album_id.clone();
        }
        println!(
            "    {}.{} {}",
            song.disc_number, song.track_number, song.name
        );
    }
    let mut runs: Vec<_> = songs.iter().map(|song| &song.album_id).collect();
    runs.dedup();
    let split = runs.len() - runs.iter().collect::<std::collections::HashSet<_>>().len();
    let dates_fall = songs.windows(2).all(|pair| {
        let year = |song: &Track| song.release_date.map(|date| date.year());
        pair[0].album_id == pair[1].album_id || year(&pair[0]) >= year(&pair[1])
    });
    if split > 0 || !dates_fall {
        bail!("the songs are out of order: {split} albums split, dates fall: {dates_fall}");
    }

    let mut missing = Vec::new();
    for (release, tracks) in releases(api, id).await? {
        let mut with = songs.clone();
        with.extend(tracks);
        let whole = music::artist_songs(with, id);
        let new = whole.iter().skip(songs.len());
        missing.extend(new.map(|track| format!("{release}: {}", track.name)));
    }
    match missing.is_empty() {
        true => Ok(()),
        false => bail!(
            "{} songs are left out:\n{}",
            missing.len(),
            missing.join("\n")
        ),
    }
}

/// The track list of every release the artist's page shows.
async fn releases(api: &dyn MusicApi, id: &str) -> Result<Vec<(String, Vec<Track>)>> {
    let mut albums = api.artist(id).await?.albums;
    let whole = api.artist_catalogue(id, &[]).await?.albums;
    if !whole.is_empty() {
        albums = whole;
    }
    if let Some(mut pages) = api.artist_releases(id).await? {
        while let Some(page) = pages.recv().await {
            albums.extend(page?.items);
        }
    }
    println!("{} releases", albums.len());
    let mut lists = Vec::new();
    for album in albums {
        lists.push((album.name, api.album_tracks(album.id.as_str()).await?));
    }
    Ok(lists)
}
