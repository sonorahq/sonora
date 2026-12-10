//! Finding popular songs shared from one service on another. Each check runs on the stored
//! Sonora sessions, and the one across services runs on whichever of them are signed in, so it
//! needs at least two. Run with `--nocapture` to see how each song was found.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use apple::AppleProvider;
use deezer::DeezerProvider;
use logic::matching::{self, Here};
use music::features::IsrcLookup;
use music::{Isrc, MusicProvider, ProviderSession, SongRef, Track};
use spotify::SpotifyProvider;
use tidal::TidalProvider;
use youtube::YouTubeProvider;

/// Songs every service carries, chosen to cover a featured artist, a remaster, an accent and
/// titles outside the Latin alphabet: the main artist, the title and the album, as a person would
/// type them. The album keeps the search on the artist's own release rather than a concert or a
/// cover, the way the album of a shared song does.
const SONGS: &[(&str, &str, &str)] = &[
    ("The Weeknd", "Blinding Lights", "After Hours"),
    ("Queen", "Bohemian Rhapsody", "A Night at the Opera"),
    ("Nirvana", "Smells Like Teen Spirit", "Nevermind"),
    ("Daft Punk", "Get Lucky", "Random Access Memories"),
    (
        "Billie Eilish",
        "bad guy",
        "WHEN WE ALL FALL ASLEEP, WHERE DO WE GO?",
    ),
    ("ROSALÍA", "DESPECHÁ", "MOTOMAMI"),
    ("Mariya Takeuchi", "Plastic Love", "Variety"),
    ("Кино", "Группа крови", "Группа крови"),
];

/// A provider signed in from its stored session.
struct Signed {
    name: &'static str,
    kind: &'static str,
    session: ProviderSession,
    isrc: Option<Arc<dyn IsrcLookup>>,
}

#[tokio::test]
#[ignore = "searches the catalogue through the stored Spotify session"]
async fn spotify_finds_songs_by_isrc() -> Result<()> {
    finds_by_isrc(&SpotifyProvider::from_env()).await
}

#[tokio::test]
#[ignore = "searches the catalogue through the stored Apple Music session"]
async fn apple_finds_songs_by_isrc() -> Result<()> {
    finds_by_isrc(&AppleProvider::new()).await
}

#[tokio::test]
#[ignore = "searches the catalogue through the stored Deezer session"]
async fn deezer_finds_songs_by_isrc() -> Result<()> {
    finds_by_isrc(&DeezerProvider::new()).await
}

#[tokio::test]
#[ignore = "searches the catalogue through the stored Tidal session"]
async fn tidal_finds_songs_by_isrc() -> Result<()> {
    finds_by_isrc(&TidalProvider::new()).await
}

#[tokio::test]
#[ignore = "searches the catalogue through the stored YouTube Music session"]
async fn youtube_finds_songs_by_name() -> Result<()> {
    let signed = sign_in(&YouTubeProvider::new()).await?;
    for &(artist, title, album) in SONGS {
        let found = find(&signed, &typed(artist, title, album)).await?;
        println!(
            "{}: {artist} - {title} is {}",
            signed.name,
            described(&found)
        );
    }
    Ok(())
}

/// Every song found by name on one signed-in service is found again on every other one, the way
/// a shared song is: through its ISRC where both know it, and by name where they do not.
#[tokio::test]
#[ignore = "searches the catalogue through every stored session"]
async fn songs_cross_between_services() -> Result<()> {
    let providers: [Box<dyn MusicProvider>; 5] = [
        Box::new(SpotifyProvider::from_env()),
        Box::new(AppleProvider::new()),
        Box::new(DeezerProvider::new()),
        Box::new(TidalProvider::new()),
        Box::new(YouTubeProvider::new()),
    ];
    let mut signed = Vec::new();
    for provider in &providers {
        match sign_in(provider.as_ref()).await {
            Ok(one) => signed.push(one),
            Err(error) => println!("skipping {}: {error:#}", provider.name()),
        }
    }
    if signed.len() < 2 {
        bail!("only {} service is signed in, two are needed", signed.len());
    }

    let mut missed = Vec::new();
    for from in &signed {
        for &(artist, title, album) in SONGS {
            let source = find(from, &typed(artist, title, album)).await?;
            let shared = SongRef::of(&source)
                .context("the found song cannot be shared")?
                .on(from.kind, &source);
            for to in signed.iter().filter(|to| to.kind != from.kind) {
                let line = format!("{} → {}: {artist} - {title}", from.name, to.name);
                match matching::find(&shared, here(to)).await? {
                    Some(hit) => println!(
                        "{line} is {}, matched by {}",
                        described(&hit.track),
                        hit.proof
                    ),
                    None => {
                        println!("{line} is MISSING");
                        missed.push(line);
                    }
                }
            }
        }
    }
    match missed.is_empty() {
        true => Ok(()),
        false => bail!(
            "{} songs were not found:\n{}",
            missed.len(),
            missed.join("\n")
        ),
    }
}

/// Finds each song by name, then looks its ISRC up and expects the song back under it.
async fn finds_by_isrc(provider: &dyn MusicProvider) -> Result<()> {
    let signed = sign_in(provider).await?;
    let lookup = signed
        .isrc
        .clone()
        .with_context(|| format!("{} offers no isrc lookup", signed.name))?;
    for &(artist, title, album) in SONGS {
        let found = find(&signed, &typed(artist, title, album)).await?;
        let isrc = found
            .meta
            .isrc
            .as_deref()
            .and_then(Isrc::read)
            .with_context(|| format!("{} lists {artist} - {title} with no isrc", signed.name))?;
        let under = lookup
            .by_isrc(&isrc)
            .await
            .with_context(|| format!("{} cannot look {isrc} up", signed.name))?;
        println!(
            "{}: {artist} - {title} is {isrc}, {} songs carry it",
            signed.name,
            under.len()
        );
        let carried = under
            .iter()
            .any(|track| track.meta.isrc.as_deref().and_then(Isrc::read) == Some(isrc.clone()));
        if !carried {
            bail!("{} found nothing under {isrc}", signed.name);
        }
    }
    Ok(())
}

async fn sign_in(provider: &dyn MusicProvider) -> Result<Signed> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let session = provider
        .restore()
        .await?
        .with_context(|| format!("{} has no stored Sonora session", provider.name()))?;
    Ok(Signed {
        name: provider.name(),
        kind: provider.kind(),
        isrc: session.features.get::<dyn IsrcLookup>(),
        session,
    })
}

/// Finds `song` on `signed`, read again by its id when the search listed it without an ISRC, as
/// Deezer's does, so what is shared from it carries the code.
async fn find(signed: &Signed, song: &SongRef) -> Result<Track> {
    let found = found(signed, song).await?;
    if found.meta.isrc.is_some() {
        return Ok(found);
    }
    let Some(id) = found.id.as_ref().and_then(|id| id.provider()) else {
        return Ok(found);
    };
    Ok(signed.session.api.track(id).await.unwrap_or(found))
}

async fn found(signed: &Signed, song: &SongRef) -> Result<Track> {
    matching::find(song, here(signed))
        .await
        .with_context(|| format!("{} cannot search", signed.name))?
        .map(|hit| hit.track)
        .with_context(|| format!("{} has no {} - {}", signed.name, song.artist(), song.title))
}

fn here(signed: &Signed) -> Here<'_> {
    Here {
        provider: signed.kind,
        api: signed.session.api.as_ref(),
        isrc: signed.isrc.as_deref(),
    }
}

/// A song as a person would type it, with no length, so no cut of it is ruled out.
fn typed(artist: &str, title: &str, album: &str) -> SongRef {
    SongRef {
        title: title.to_owned(),
        artists: vec![artist.to_owned()],
        album: album.to_owned(),
        duration: Duration::ZERO,
        isrc: None,
        explicit: false,
        origin: None,
    }
}

fn described(track: &Track) -> String {
    format!(
        "{} by {} on {} ({}s, isrc {})",
        track.name,
        track.artists,
        track.album,
        track.duration.as_secs(),
        track.meta.isrc.as_deref().unwrap_or("none"),
    )
}
