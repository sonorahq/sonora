//! Read-only probes of how YouTube Music lists podcasts, dumping raw InnerTube answers.

use anyhow::{Context as _, Result};
use serde_json::{Value, json};
use ytmusic::{Client, YtMusic};

/// Writes `value` as `name.json` under the temporary folder, for reading the shapes by hand.
fn dump(name: &str, value: &Value) {
    let folder = std::env::temp_dir().join("youtube-podcasts");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join(format!("{name}.json")),
        serde_json::to_string_pretty(value).unwrap(),
    )
    .unwrap();
}

fn ids(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                if matches!(
                    key.as_str(),
                    "browseId" | "playlistId" | "videoId" | "params"
                ) && let Some(text) = inner.as_str()
                {
                    out.push(format!("{key}={text}"));
                }
                ids(inner, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| ids(item, out)),
        _ => {}
    }
}

#[tokio::test]
#[ignore = "reads YouTube Music podcast pages anonymously"]
async fn youtube_podcast_wire() -> Result<()> {
    let api = YtMusic::anonymous();
    let search = api
        .execute_with(
            "search",
            Client::Music,
            json!({ "query": "the wild project" }),
            false,
        )
        .await?;
    dump("search", &search);
    let mut found = Vec::new();
    ids(&search, &mut found);
    found.dedup();
    for id in &found {
        println!("search {id}");
    }
    let show = found
        .iter()
        .find_map(|id| {
            id.strip_prefix("browseId=")
                .filter(|id| id.starts_with("MPSP"))
        })
        .map(str::to_owned);
    if let Some(show) = show {
        let page = api
            .execute("browse", Client::Music, json!({ "browseId": show }))
            .await?;
        dump("show", &page);
        let mut inside = Vec::new();
        ids(&page, &mut inside);
        inside.dedup();
        for id in inside.iter().take(40) {
            println!("show {id}");
        }
        if let Some(episode) = inside.iter().find_map(|id| {
            id.strip_prefix("browseId=")
                .filter(|id| id.starts_with("MPED"))
        }) {
            let page = api
                .execute("browse", Client::Music, json!({ "browseId": episode }))
                .await?;
            dump("episode", &page);
        }
    }
    let library = api
        .execute(
            "browse",
            Client::Music,
            json!({ "browseId": "FEmusic_non_music_audio" }),
        )
        .await;
    if let Ok(page) = library {
        dump("explore", &page);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "resolves the audio of a YouTube Music podcast episode anonymously"]
async fn youtube_podcast_audio() -> Result<()> {
    let api = YtMusic::anonymous();
    let format = api.best_audio("6VmyeOBqE9Q").await?;
    println!("audio {format:?}");
    let player = api.player_response("6VmyeOBqE9Q", Client::Music).await?;
    let details = &player["videoDetails"];
    println!(
        "details len={} author={} channel={} musicVideoType={}",
        details["lengthSeconds"],
        details["author"],
        details["channelId"],
        details["musicVideoType"]
    );
    println!(
        "publish={} upload={}",
        player["microformat"]["microformatDataRenderer"]["publishDate"],
        player["microformat"]["playerMicroformatRenderer"]["publishDate"]
    );
    Ok(())
}

#[tokio::test]
#[ignore = "reads YouTube Music podcast search and an episode page continuation anonymously"]
async fn youtube_podcast_search_and_pages() -> Result<()> {
    let api = YtMusic::anonymous();
    let search = api
        .execute_with(
            "search",
            Client::Music,
            json!({ "query": "the wild project", "params": "EgWKAQJQAWoQEBEQEBADEAUQBBAJEAoQFQ%3D%3D" }),
            false,
        )
        .await?;
    dump("search_podcasts", &search);
    let page = api
        .execute(
            "browse",
            Client::Music,
            json!({ "browseId": "MPSPPLzuFY9Ixj9Z4G5-eRHblrmwMOY7tLUCHi" }),
        )
        .await?;
    let mut tokens = Vec::new();
    ytmusic::nav::find_all(&page, "nextContinuationData", &mut tokens);
    let token = tokens
        .first()
        .and_then(|data| data["continuation"].as_str())
        .unwrap_or_default()
        .to_owned();
    let next = api
        .execute("browse", Client::Music, json!({ "continuation": token }))
        .await?;
    dump("show_next", &next);
    Ok(())
}

#[tokio::test]
#[ignore = "reads YouTube Music podcasts through the provider, signed in when a session is stored"]
async fn youtube_podcasts_through_the_provider() -> Result<()> {
    use music::{MusicProvider as _, ReleaseType};
    let _ = rustls::crypto::ring::default_provider().install_default();
    let provider = youtube::YouTubeProvider::new();
    let session = provider
        .restore()
        .await?
        .context("no stored YouTube Music session")?;
    let api = session.api.as_ref();
    println!("signed in: {}", session.authenticated);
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
    for episode in detail.tracks.iter().take(3).chain(detail.tracks.last()) {
        println!(
            "  {:?} {:?} {:?} {:?} wide={} described={}",
            episode.id,
            episode.name,
            episode.duration,
            episode.release_date,
            episode.meta.wide_cover.is_some(),
            episode.meta.description.is_some()
        );
    }
    let pages = session
        .features
        .get::<dyn music::features::ShowPages>()
        .context("no show pages")?;
    let about = pages.show_about(show.id.as_str()).await?;
    println!("about: {} chars", about.description.len());
    let first = detail.tracks.first().and_then(|track| track.provider_id());
    if let Some(first) = first {
        let described = pages.episode_description(first).await?;
        println!(
            "episode description: {:?} chars",
            described.map(|text| text.len())
        );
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
#[ignore = "looks for the chapters of a YouTube video in the next endpoint anonymously"]
async fn youtube_chapters_wire() -> Result<()> {
    let api = YtMusic::anonymous();
    for video in ["AkQTS6iQzg0"] {
        for client in [Client::Music, Client::Web] {
            let next = api
                .execute("next", client, json!({ "videoId": video }))
                .await?;
            let mut chapters = Vec::new();
            ytmusic::nav::find_all(&next, "chapterRenderer", &mut chapters);
            let mut markers = Vec::new();
            ytmusic::nav::find_all(&next, "macroMarkersListItemRenderer", &mut markers);
            println!(
                "{video} {client:?}: {} chapters, {} macro markers",
                chapters.len(),
                markers.len()
            );
            if let Some(first) = chapters.first() {
                println!(
                    "  first {}",
                    first.to_string().chars().take(300).collect::<String>()
                );
            }
            dump(&format!("next_{video}_{client:?}"), &next);
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "reads the chapters of a YouTube video through the provider"]
async fn youtube_chapters_through_the_provider() -> Result<()> {
    use music::MusicProvider as _;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let session = youtube::YouTubeProvider::new()
        .restore()
        .await?
        .context("no stored YouTube Music session")?;
    let source = session
        .features
        .get::<dyn music::features::Chapters>()
        .context("no chapters")?;
    for video in ["25Jpwjgy5hs", "AkQTS6iQzg0"] {
        let chapters = source.chapters(video).await?;
        println!("{video}: {} chapters", chapters.len());
        for chapter in chapters.iter().take(2).chain(chapters.last()) {
            println!(
                "  {:?} {:?}..{:?}",
                chapter.title, chapter.start, chapter.end
            );
        }
    }
    Ok(())
}
