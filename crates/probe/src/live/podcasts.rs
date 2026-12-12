use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use spotify::AuthConfig;
use spotifyapis::Session;
use spotifyapis::access_point::AudioKeys;
use spotifyapis::auth::OAuth;
use spotifyapis::proto::collection::PageRequest;
use spotifyapis::proto::extended_metadata::ExtensionKind;
use spotifyapis::proto::herodotus::ListCurrentStatesRequest;

/// A show with thousands of episodes, so a capped episode list shows.
const LONG_SHOW: &str = "spotify:show:4rOoJ6Egrf8K2IrywzwOMk";
/// Field numbers of `spotify.metadata.Show` and `Episode` this probe reads.
const SHOW_EPISODE: u64 = 70;
const EPISODE_AUDIO: u64 = 12;
const EPISODE_EXTERNAL_URL: u64 = 83;
const AUDIO_FILE_ID: u64 = 1;
const AUDIO_FORMAT: u64 = 2;

/// Reports what Spotify answers for podcasts on the signed-in Sonora account, reading only.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_podcast_wire_formats() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = std::sync::Arc::new(Session::new(oauth));

    let kinds = [
        ExtensionKind::ShowV4,
        ExtensionKind::ShowV4EpisodesAssoc,
        ExtensionKind::ShowEpisodesAssoc,
    ];
    let data = session
        .extended_metadata(kinds.iter().map(|kind| (LONG_SHOW, *kind)))
        .await?;
    let mut first_episode = None;
    for kind in kinds {
        let Some(payload) = data.get(&(kind, LONG_SHOW.to_owned())) else {
            println!("{kind:?}: no payload");
            continue;
        };
        let bytes = payload.as_bytes();
        println!("{kind:?}: {} bytes", bytes.len());
        println!("{}", outline(bytes, 0, 3));
        if kind == ExtensionKind::ShowV4 {
            let episodes = fields(bytes, SHOW_EPISODE);
            println!("Show.episode count: {}", episodes.len());
            let picked: Vec<_> = episodes
                .iter()
                .take(3)
                .chain(episodes.iter().rev().take(3))
                .collect();
            let uris: Vec<_> = picked
                .iter()
                .filter_map(|e| fields(e, 1).first().cloned())
                .filter_map(|gid| spotifyapis::id::base62(&gid).map(|id| (gid, id)))
                .collect();
            let wanted: Vec<_> = uris
                .iter()
                .map(|(_, id)| format!("spotify:episode:{id}"))
                .collect();
            let found = session
                .extended_metadata(
                    wanted
                        .iter()
                        .map(|uri| (uri.as_str(), ExtensionKind::EpisodeV4)),
                )
                .await?;
            for ((gid, _), (uri, entry)) in uris.iter().zip(wanted.iter().zip(&picked)) {
                let has = found.contains_key(&(ExtensionKind::EpisodeV4, uri.clone()));
                println!(
                    "{uri} nested: {} metadata: {has}",
                    outline(entry, 0, 1).replace('\n', " ")
                );
                if has && first_episode.is_none() {
                    first_episode = Some(gid.clone());
                }
            }
        }
    }

    let gid: [u8; 16] = first_episode
        .context("the show lists no episode")?
        .try_into()
        .ok()
        .context("an episode gid is not 16 bytes")?;
    let episode = format!(
        "spotify:episode:{}",
        spotifyapis::id::base62(&gid).context("bad gid")?
    );
    let data = session
        .extended_metadata([(episode.as_str(), ExtensionKind::EpisodeV4)])
        .await?;
    let payload = data
        .get(&(ExtensionKind::EpisodeV4, episode.clone()))
        .context("no episode payload")?;
    let bytes = payload.as_bytes();
    println!("{episode} EpisodeV4: {} bytes", bytes.len());
    println!("{}", outline(bytes, 0, 2));
    let external = fields(bytes, EPISODE_EXTERNAL_URL);
    println!(
        "external_url: {:?}",
        external.first().map(|u| String::from_utf8_lossy(u))
    );
    let audio = fields(bytes, EPISODE_AUDIO);
    for file in &audio {
        println!(
            "audio file format {:?}",
            varints(file, AUDIO_FORMAT).first()
        );
    }
    if !audio.is_empty() {
        let keys = AudioKeys::new(session.clone(), format!("{:040x}", 1u128));
        for (index, file) in audio.iter().enumerate() {
            let format = varints(file, AUDIO_FORMAT);
            let Some(id) = fields(file, AUDIO_FILE_ID).first().cloned() else {
                continue;
            };
            let id: [u8; 20] = id.try_into().ok().context("file id is not 20 bytes")?;
            match keys.get(gid, id).await {
                Ok(_) => println!("audio key for episode file {index} {format:?}: granted"),
                Err(error) => println!("audio key for episode file {index} {format:?}: {error:#}"),
            }
        }
        // a song's key through the same connection, to tell a refusal for episodes from one
        // for this probe
        let track = "spotify:track:0VjIjW4GlUZAMYd2vXMi3b";
        let data = session
            .extended_metadata([(track, ExtensionKind::TrackV4)])
            .await?;
        if let Some(payload) = data.get(&(ExtensionKind::TrackV4, track.to_owned())) {
            let bytes = payload.as_bytes();
            let track_gid: [u8; 16] = fields(bytes, 1)[0].clone().try_into().unwrap();
            let files = fields(bytes, 12);
            println!("control track files: {}", files.len());
            for file in files.iter().take(4) {
                let format = varints(file, AUDIO_FORMAT);
                let id: [u8; 20] = fields(file, AUDIO_FILE_ID)[0].clone().try_into().unwrap();
                match keys.get(track_gid, id).await {
                    Ok(_) => println!("audio key for track file {format:?}: granted"),
                    Err(error) => println!("audio key for track file {format:?}: {error:#}"),
                }
            }
        }
    }

    let mut by_kind = BTreeMap::<String, usize>::new();
    let mut token = String::new();
    loop {
        let page = session
            .collection_page(&PageRequest {
                username: session.username().to_owned(),
                set: "collection".into(),
                token: token.clone(),
                limit: 2_000,
            })
            .await?;
        for item in &page.items {
            let kind = item.uri.split(':').nth(1).unwrap_or("?").to_owned();
            *by_kind.entry(kind).or_default() += 1;
        }
        if page.next.is_empty() {
            break;
        }
        token = page.next;
    }
    println!("collection set by type: {by_kind:?}");
    for set in [
        "markedasfinished",
        "listenlater",
        "show",
        "episode",
        "yourepisodes",
        "your-episodes",
        "listen-later",
        "podcast",
    ] {
        let page = session
            .collection_page(&PageRequest {
                username: session.username().to_owned(),
                set: set.into(),
                token: String::new(),
                limit: 2_000,
            })
            .await;
        match page {
            Ok(page) => println!(
                "set {set}: {} items, first {:?}",
                page.items.len(),
                page.items.first().map(|i| &i.uri)
            ),
            Err(error) => println!("set {set}: {error:#}"),
        }
    }

    let states = session
        .resume_points(&ListCurrentStatesRequest {
            user_id: session.username().to_owned(),
            page_size: 20,
            page_token: String::new(),
            filter: String::new(),
        })
        .await;
    match states {
        Ok(states) => {
            println!(
                "resume points: {} on the first page, more: {}",
                states.current_states.len(),
                !states.next_page_token.is_empty()
            );
            for state in states.current_states.iter().take(5) {
                let last = state.resume_point_revisions.last();
                println!(
                    "  {} {:?}",
                    state.uri,
                    last.and_then(|r| r.snapshot.as_ref()).map(|s| &s.progress)
                );
            }
        }
        Err(error) => println!("resume points: {error:#}"),
    }
    Ok(())
}

/// Every length-delimited value of `field` at the top level of `message`.
fn fields(message: &[u8], field: u64) -> Vec<Vec<u8>> {
    walk(message)
        .into_iter()
        .filter_map(|(number, value)| match value {
            Value::Bytes(bytes) if number == field => Some(bytes),
            _ => None,
        })
        .collect()
}

/// Every varint value of `field` at the top level of `message`.
fn varints(message: &[u8], field: u64) -> Vec<u64> {
    walk(message)
        .into_iter()
        .filter_map(|(number, value)| match value {
            Value::Varint(value) if number == field => Some(value),
            _ => None,
        })
        .collect()
}

/// A short tree of field numbers, wire types and counts, for a message of unknown schema.
fn outline(message: &[u8], depth: usize, max_depth: usize) -> String {
    let mut groups = BTreeMap::<u64, Vec<Value>>::new();
    for (number, value) in walk(message) {
        groups.entry(number).or_default().push(value);
    }
    let pad = "  ".repeat(depth + 1);
    let mut out = String::new();
    for (number, values) in groups {
        let first = &values[0];
        let text = match first {
            Value::Varint(value) => format!("varint {value}"),
            Value::Fixed(value) => format!("fixed {value:#x}"),
            Value::Bytes(bytes) => match std::str::from_utf8(bytes) {
                Ok(text) if !text.is_empty() && text.chars().all(|c| !c.is_control()) => {
                    format!("string {:?}", text.chars().take(80).collect::<String>())
                }
                _ => format!("bytes[{}]", bytes.len()),
            },
        };
        out.push_str(&format!("{pad}{number}: {text} (x{})\n", values.len()));
        if let Value::Bytes(bytes) = first
            && depth < max_depth
            && std::str::from_utf8(bytes).is_err()
            && !walk(bytes).is_empty()
        {
            out.push_str(&outline(bytes, depth + 1, max_depth));
        }
    }
    out
}

enum Value {
    Varint(u64),
    Fixed(u64),
    Bytes(Vec<u8>),
}

/// The top-level fields of a protobuf message, or nothing when it does not parse as one.
fn walk(mut bytes: &[u8]) -> Vec<(u64, Value)> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let Some(tag) = varint(&mut bytes) else {
            return Vec::new();
        };
        let value = match tag & 7 {
            0 => match varint(&mut bytes) {
                Some(value) => Value::Varint(value),
                None => return Vec::new(),
            },
            1 | 5 => {
                let size = if tag & 7 == 1 { 8 } else { 4 };
                if bytes.len() < size {
                    return Vec::new();
                }
                let mut word = [0; 8];
                word[..size].copy_from_slice(&bytes[..size]);
                bytes = &bytes[size..];
                Value::Fixed(u64::from_le_bytes(word))
            }
            2 => {
                let Some(len) = varint(&mut bytes).and_then(|len| usize::try_from(len).ok()) else {
                    return Vec::new();
                };
                if bytes.len() < len {
                    return Vec::new();
                }
                let value = bytes[..len].to_vec();
                bytes = &bytes[len..];
                Value::Bytes(value)
            }
            _ => return Vec::new(),
        };
        if tag >> 3 == 0 {
            return Vec::new();
        }
        out.push((tag >> 3, value));
    }
    out
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

/// Reports what searching shows answers.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_show_search() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let found = session
        .search(
            "joe rogan",
            spotifyapis::proto::searchview::SearchKind::Show,
            5,
        )
        .await?;
    for hit in &found.hits {
        println!("{} {:?} {}", hit.uri, hit.name, hit.image_uri);
    }
    println!("hits: {}", found.hits.len());
    Ok(())
}

/// Reads podcasts through the provider as the app does: search, a show's page, an episode
/// and the followed shows. Reads only.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_lists_podcasts_through_the_provider() -> Result<()> {
    use music::{MusicProvider as _, ReleaseType};

    let provider = spotify::SpotifyProvider::from_env();
    let session = provider
        .restore()
        .await?
        .context("Spotify has no stored Sonora session")?;
    let api = session.api.as_ref();

    let found = api.search_albums("joe rogan").await?;
    let show = found
        .iter()
        .find(|album| album.release_type == ReleaseType::Podcast)
        .context("search found no podcast")?;
    println!("search: {} ({})", show.name, show.id);

    let detail = api.album(&show.id.to_string()).await?;
    println!(
        "show: {} by {:?}, {} episodes listed, {} read",
        detail.album.name,
        detail.album.artists,
        detail.album.track_count,
        detail.tracks.len()
    );
    let episode = detail.tracks.first().context("the show has no episode")?;
    println!(
        "newest: #{} {:?} {:?} {:?} playable={}",
        episode.track_number,
        episode.name,
        episode.release_date,
        episode.duration,
        episode.playable
    );
    let id = episode.provider_id().context("the episode has no id")?;
    let again = api.track(id).await?;
    println!("episode alone: {:?} in {:?}", again.name, again.album);
    println!("share: {:?}", api.share_url(music::MediaKind::Track, id));

    let saved = api.saved_albums().await?;
    for album in saved
        .iter()
        .filter(|album| album.release_type == ReleaseType::Podcast)
    {
        println!("followed: {} ({} episodes)", album.name, album.track_count);
    }
    Ok(())
}

/// Reports the chapters Spotify keeps for the newest episodes of a show that marks them.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_episode_chapters() -> Result<()> {
    use spotifyapis::proto::extended_metadata::{DisplaySegments, Show};

    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    for show in ["spotify:show:2MAi0BvDc6GTFvKFPXnkCL", LONG_SHOW] {
        let data = session
            .extended_metadata([(show, ExtensionKind::ShowV4)])
            .await?;
        let show: Show = data
            .get(&(ExtensionKind::ShowV4, show.to_owned()))
            .context("no show")?
            .decode()?;
        let uris: Vec<String> = show
            .episode
            .iter()
            .skip(1)
            .take(2)
            .filter_map(|episode| spotifyapis::id::base62(episode.gid.as_ref()?))
            .map(|id| format!("spotify:episode:{id}"))
            .collect();
        let data = session
            .extended_metadata(
                uris.iter()
                    .map(|uri| (uri.as_str(), ExtensionKind::DisplaySegments)),
            )
            .await?;
        for uri in &uris {
            let Some(payload) = data.get(&(ExtensionKind::DisplaySegments, uri.clone())) else {
                println!("{uri}: no segments");
                continue;
            };
            println!("{uri}:\n{}", outline(payload.as_bytes(), 0, 3));
            let segments: DisplaySegments = payload.decode()?;
            for segment in &segments.segments {
                println!(
                    "  {:?} {:?}..{:?} {:?} {:?}",
                    segment.r#type,
                    segment.seek_start_ms,
                    segment.seek_stop_ms,
                    segment.title,
                    segment.subtitle
                );
            }
        }
    }
    Ok(())
}

/// Reports whether chosen episodes carry chapters, by every extension that might hold them.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_chapters_of_chosen_episodes() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let found = session
        .search(
            "roca project",
            spotifyapis::proto::searchview::SearchKind::Show,
            1,
        )
        .await?;
    let roca = found.hits.first().context("no roca")?.uri.clone();
    let data = session
        .extended_metadata([(roca.as_str(), ExtensionKind::ShowV4)])
        .await?;
    let show: spotifyapis::proto::extended_metadata::Show = data
        .get(&(ExtensionKind::ShowV4, roca.clone()))
        .context("no show")?
        .decode()?;
    let mut uris: Vec<String> = show
        .episode
        .iter()
        .take(3)
        .filter_map(|episode| spotifyapis::id::base62(episode.gid.as_ref()?))
        .map(|id| format!("spotify:episode:{id}"))
        .collect();
    uris.push("spotify:episode:1NZibQdCjc6IqINITrjWSq".into());
    uris.push("spotify:episode:0GRsxcGEMsQiDlvasGlUMU".into());
    let kinds = [38, 4, 51, 106, 161, 198];
    for uri in &uris {
        for kind in kinds {
            let kind = ExtensionKind::try_from(kind).unwrap_or(ExtensionKind::DisplaySegments);
            let data = session.extended_metadata([(uri.as_str(), kind)]).await;
            match data {
                Ok(data) => match data.get(&(kind, uri.clone())) {
                    Some(payload) => println!(
                        "{uri} {kind:?}: {} bytes\n{}",
                        payload.as_bytes().len(),
                        outline(payload.as_bytes(), 0, 2)
                    ),
                    None => println!("{uri} {kind:?}: none"),
                },
                Err(error) => println!("{uri} {kind:?}: {error:#}"),
            }
        }
    }
    Ok(())
}

/// Reads an episode's chapters through the provider's registered feature, as the app does.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_chapters_through_the_feature() -> Result<()> {
    use music::MusicProvider as _;
    use music::features::Chapters;

    let provider = spotify::SpotifyProvider::from_env();
    let session = provider.restore().await?.context("no Spotify session")?;
    let chapters = session
        .features
        .get::<dyn Chapters>()
        .context("Spotify registers no chapters")?;
    for chapter in chapters
        .chapters("spotify:episode:1NZibQdCjc6IqINITrjWSq")
        .await?
    {
        println!("{:?} {:?}", chapter.start, chapter.title);
    }
    Ok(())
}

/// Outlines what Spotify keeps for a show's page beyond its episodes.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_show_page_extensions() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let show = "spotify:show:5iKz9gAsyuQ1xLG6MFLtQg";
    let episode = "spotify:episode:1NZibQdCjc6IqINITrjWSq";
    for (uri, kind) in [
        (show, ExtensionKind::PodcastRating),
        (show, ExtensionKind::PodcastTopics),
        (show, ExtensionKind::ShowHtmlDescription),
        (show, ExtensionKind::ShowV4Base),
        (show, ExtensionKind::ShowEpisodeList),
        (episode, ExtensionKind::EpisodeHtmlDescription),
        (episode, ExtensionKind::EpisodeTopics),
        (episode, ExtensionKind::EpisodeTranscripts),
        (
            "spotify:episode:0GRsxcGEMsQiDlvasGlUMU",
            ExtensionKind::EpisodeTranscripts,
        ),
    ] {
        match session.extended_metadata([(uri, kind)]).await {
            Ok(data) => match data.get(&(kind, uri.to_owned())) {
                Some(payload) => println!(
                    "{kind:?}: {} bytes\n{}",
                    payload.as_bytes().len(),
                    outline(payload.as_bytes(), 0, 5)
                ),
                None => println!("{kind:?}: none"),
            },
            Err(error) => println!("{kind:?}: {error:#}"),
        }
    }
    Ok(())
}

/// Reads the account market's podcast charts as the desktop client does.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_podcast_charts() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    for kind in [
        spotifyapis::proto::podcast_charts::ChartKind::Top,
        spotifyapis::proto::podcast_charts::ChartKind::Trending,
    ] {
        let chart = session.podcast_chart(kind).await?;
        let title = chart
            .header
            .and_then(|header| header.text)
            .and_then(|text| text.title);
        println!("{kind:?}: {title:?}, {} rows", chart.body.len());
        for row in chart.body.iter().take(3) {
            let text = row.text.as_ref();
            println!(
                "  {:?} | {:?} | {:?} | cover {}",
                row.metadata.as_ref().and_then(|m| m.uri.as_deref()),
                text.and_then(|t| t.title.as_deref()),
                text.and_then(|t| t.subtitle.as_deref()),
                row.images
                    .as_ref()
                    .and_then(|i| i.main.as_ref())
                    .and_then(|i| i.uri.as_deref())
                    .is_some()
            );
        }
    }
    Ok(())
}

/// Lists the transcripts Spotify keeps of an episode.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_episode_transcripts() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let uri = "spotify:episode:1NZibQdCjc6IqINITrjWSq";
    let kind = ExtensionKind::EpisodeTranscripts;
    let data = session.extended_metadata([(uri, kind)]).await?;
    let payload = data
        .get(&(kind, uri.to_owned()))
        .context("no transcripts")?;
    let read: spotifyapis::proto::extended_metadata::EpisodeTranscripts = payload.decode()?;
    for transcript in read.transcripts {
        println!("{transcript:?}");
    }
    Ok(())
}

/// Reads an episode's read-along transcript and outlines its JSON.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_episode_read_along() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let transcript = session
        .episode_transcript("1NZibQdCjc6IqINITrjWSq")
        .await?
        .context("no transcript")?;
    println!(
        "{} sections in {}",
        transcript.section.len(),
        transcript.language
    );
    for section in transcript
        .section
        .iter()
        .filter(|s| s.text.is_some())
        .take(3)
    {
        let sentence = section.text.as_ref().and_then(|t| t.sentence.as_ref());
        println!(
            "  {:?} {:?}",
            section.start_ms,
            sentence.map(|s| (&s.text, s.highlight.len()))
        );
    }
    Ok(())
}

/// Reads the wide cover Spotify keeps for an episode.
#[tokio::test]
#[ignore = "reads the connected Spotify account"]
async fn spotify_episode_wide_cover() -> Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = AuthConfig::from_env();
    let oauth = OAuth::restore(
        config.cache_dir.join("spotify-oauth.json"),
        &config.client_id,
    )?
    .context("Sonora has no stored Spotify sign-in")?;
    oauth.validate().await?;
    let session = Session::new(oauth);
    let show_uri = "spotify:show:5XWpDtVEGxBhRJ4h9p2nBd";
    let data = session
        .extended_metadata([(show_uri, ExtensionKind::ShowV4)])
        .await?;
    let show: spotifyapis::proto::extended_metadata::Show = data
        .get(&(ExtensionKind::ShowV4, show_uri.to_owned()))
        .context("no show")?
        .decode()?;
    let gid = show
        .episode
        .first()
        .and_then(|e| e.gid.clone())
        .context("no episode")?;
    let uri = format!(
        "spotify:episode:{}",
        spotifyapis::id::base62(&gid).context("gid")?
    );
    println!("{uri}");
    let uri = uri.as_str();
    let kind = ExtensionKind::VisualIdentity;
    let data = session.extended_metadata([(uri, kind)]).await?;
    let payload = data
        .get(&(kind, uri.to_owned()))
        .context("no visual identity")?;
    let read: spotifyapis::proto::extended_metadata::VisualIdentity = payload.decode()?;
    for (shape, image) in [
        ("wide", &read.sixteen_by_nine_cover_image),
        ("bleed", &read.wide_full_bleed_image),
    ] {
        for instance in image.iter().flat_map(|image| &image.instances) {
            println!(
                "{shape} {} {:?}",
                instance.size,
                instance.flat_file.as_ref().map(|f| &f.cdn_url)
            );
        }
    }
    Ok(())
}
