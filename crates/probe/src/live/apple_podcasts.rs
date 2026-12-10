//! What Apple's catalog answers about podcasts, read with the stored Apple Music session.
//! Nothing here writes, and the tokens are read from disk and never printed.

use anyhow::{Context as _, Result};
use serde_json::Value;

const MUSIC: &str = "https://amp-api.music.apple.com/v1";
const PODCASTS: &str = "https://amp-api.podcasts.apple.com/v1";

/// The stored bearer and account tokens.
fn tokens() -> Result<(String, String)> {
    let folder =
        std::path::PathBuf::from(std::env::var("LOCALAPPDATA")?).join("sonora/accounts/apple");
    let read = |name: &str, key: &str| -> Result<String> {
        let body: Value = serde_json::from_slice(&std::fs::read(folder.join(name))?)?;
        Ok(body[key].as_str().context("token missing")?.to_owned())
    };
    Ok((
        read("bearer.json", "token")?,
        read("credentials.json", "user_token")?,
    ))
}

fn dump(name: &str, body: &str) {
    let folder = std::env::temp_dir().join("apple-podcasts");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(format!("{name}.json")), body).unwrap();
}

async fn get(host: &str, origin: &str, path: &str, user: bool) -> Result<(u16, String)> {
    let (bearer, user_token) = tokens()?;
    let mut request = reqwest::Client::new()
        .get(format!("{host}{path}"))
        .bearer_auth(bearer)
        .header("Origin", origin)
        .header("Referer", format!("{origin}/"));
    if user {
        request = request.header("Media-User-Token", user_token);
    }
    let response = request.send().await?;
    let status = response.status().as_u16();
    Ok((status, response.text().await?))
}

#[tokio::test]
#[ignore = "reads Apple's podcast catalog with the stored Apple Music session"]
async fn apple_podcast_wire() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let music = "https://music.apple.com";
    let podcasts = "https://podcasts.apple.com";
    let (status, body) = get(MUSIC, music, "/me/storefront", true).await?;
    let storefront: Value = serde_json::from_str(&body)?;
    let sf = storefront["data"][0]["id"]
        .as_str()
        .unwrap_or("us")
        .to_owned();
    println!("storefront {status}");
    let search = format!("/catalog/{sf}/search?term=the%20wild%20project&types=podcasts&limit=5");
    for (name, host, origin) in [("music", MUSIC, music), ("podcasts", PODCASTS, podcasts)] {
        let (status, body) = get(host, origin, &search, false).await?;
        println!("search on {name}: {status} {} bytes", body.len());
        dump(&format!("search_{name}"), &body);
    }
    let (_, body) = get(PODCASTS, podcasts, &search, false).await?;
    let found: Value = serde_json::from_str(&body).unwrap_or_default();
    let id = found["results"]["podcasts"]["data"][0]["id"]
        .as_str()
        .unwrap_or("1501968107")
        .to_owned();
    println!("show id {id}");
    let show = format!("/catalog/{sf}/podcasts/{id}?include=episodes");
    for (name, host, origin) in [("music", MUSIC, music), ("podcasts", PODCASTS, podcasts)] {
        let (status, body) = get(host, origin, &show, false).await?;
        println!("show on {name}: {status} {} bytes", body.len());
        dump(&format!("show_{name}"), &body);
    }
    let episodes = format!("/catalog/{sf}/podcasts/{id}/episodes?limit=5");
    let (status, body) = get(PODCASTS, podcasts, &episodes, false).await?;
    println!("episodes: {status} {} bytes", body.len());
    dump("episodes", &body);
    for path in ["/me/library/podcasts", "/me/library/podcasts?limit=5"] {
        for (name, host, origin) in [("music", MUSIC, music), ("podcasts", PODCASTS, podcasts)] {
            let (status, body) = get(host, origin, path, true).await?;
            println!("library {path} on {name}: {status} {} bytes", body.len());
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "reads Apple podcast paging and charts with the stored Apple Music session"]
async fn apple_podcast_pages() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let origin = "https://podcasts.apple.com";
    for (name, path) in [
        (
            "page100",
            "/catalog/es/podcasts/1501968107/episodes?limit=100",
        ),
        (
            "page25",
            "/catalog/es/podcasts/1501968107/episodes?limit=25",
        ),
        ("charts", "/catalog/es/charts?types=podcasts&limit=25"),
        ("episode", "/catalog/es/podcast-episodes/1000806828799"),
    ] {
        let (status, body) = get(PODCASTS, origin, path, false).await?;
        let read: Value = serde_json::from_str(&body).unwrap_or_default();
        println!(
            "{name}: {status} {} items, next {}",
            read["data"].as_array().map_or(0, Vec::len),
            read["next"]
        );
        dump(name, &body);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "reads Apple podcasts through the provider with the stored Apple Music session"]
async fn apple_podcasts_through_the_provider() -> Result<()> {
    use music::{MusicProvider as _, ReleaseType};
    let _ = rustls::crypto::ring::default_provider().install_default();
    let session = apple::AppleProvider::new()
        .restore()
        .await?
        .context("no stored Apple Music session")?;
    let api = session.api.as_ref();
    let found = api.search_albums("the wild project").await?;
    let shows: Vec<_> = found
        .iter()
        .filter(|album| album.release_type == ReleaseType::Podcast)
        .collect();
    println!("search: {} albums, {} shows", found.len(), shows.len());
    let show = shows.first().context("search found no show")?;
    let detail = api.album(show.id.as_str()).await?;
    println!(
        "show {:?} by {:?}: {} episodes, cover {}",
        detail.album.name,
        detail.album.artists,
        detail.tracks.len(),
        detail.album.cover.is_some()
    );
    for episode in detail.tracks.iter().take(2).chain(detail.tracks.last()) {
        println!(
            "  {:?} {:?} {:?} {:?} #{} playable={} described={}",
            episode.id,
            episode.name,
            episode.duration,
            episode.release_date,
            episode.track_number,
            episode.playable,
            episode.meta.description.is_some()
        );
    }
    let first = detail.tracks.first().and_then(|track| track.provider_id());
    if let Some(first) = first {
        let alone = api.track(first).await?;
        println!(
            "alone: {:?} in {:?}, episode={}",
            alone.name,
            alone.album,
            alone.is_episode()
        );
        println!("share: {:?}", api.share_url(music::MediaKind::Track, first));
    }
    let pages = session
        .features
        .get::<dyn music::features::ShowPages>()
        .context("no show pages")?;
    let about = pages.show_about(show.id.as_str()).await?;
    println!(
        "about: {} chars, topics {:?}",
        about.description.len(),
        about.topics
    );
    let charts = session
        .features
        .get::<dyn music::features::PodcastCharts>()
        .context("no charts")?
        .podcast_charts()
        .await?;
    for chart in &charts {
        println!("chart {:?}: {} shows", chart.title, chart.shows.len());
    }
    let saved = api.saved_albums().await?;
    let followed = saved
        .iter()
        .filter(|album| album.release_type == ReleaseType::Podcast)
        .count();
    println!("library: {} albums, {followed} shows", saved.len());
    Ok(())
}

#[tokio::test]
#[ignore = "follows a show on the stored Apple account, checks it, then unfollows it"]
async fn apple_follow_and_unfollow_a_show() -> Result<()> {
    use music::MusicProvider as _;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let session = apple::AppleProvider::new()
        .restore()
        .await?
        .context("no stored Apple Music session")?;
    let api = session.api.as_ref();
    let show = "podcast:1501968107";
    let followed = |albums: &[music::Album]| albums.iter().any(|album| album.id.as_str() == show);
    let before = followed(&api.all_albums().await?);
    println!("followed before: {before}");
    let exercise = async {
        api.set_album_saved(show, true).await?;
        let mut seen = false;
        for _ in 0..10 {
            if followed(&api.all_albums().await?) {
                seen = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        println!("followed after follow: {seen}");
        anyhow::Ok(seen)
    }
    .await;
    if !before {
        api.set_album_saved(show, false).await?;
        let mut gone = false;
        for _ in 0..10 {
            if !followed(&api.all_albums().await?) {
                gone = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        println!("gone after unfollow: {gone}");
        anyhow::ensure!(gone, "the show is still followed after unfollowing it");
    }
    anyhow::ensure!(exercise?, "the followed show never showed up");
    Ok(())
}
