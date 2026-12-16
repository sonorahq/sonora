use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use music::RecordingMbid;
use reqwest::header::AUTHORIZATION;
use serde::{Deserialize, Serialize};

use super::musicbrainz::{self, Identity};
use super::{Account, Link, Play, Rejected, Secret, Service, SourceIds, host, root};

/// The public instance, used whenever the account names no `server` of its own.
const API: &str = "https://api.listenbrainz.org";
const SETTINGS: &str = "https://listenbrainz.org/settings/";
/// How many listens the endpoint takes in one call.
const BATCH: usize = 50;
/// How long one submission may spend asking MusicBrainz about its listens. MusicBrainz answers
/// once a second, so a long backlog would otherwise wait minutes, and the listens past the budget
/// go with only the answers already known.
const LOOKUP_BUDGET: Duration = Duration::from_secs(10);
const CLIENT: &str = "Sonora";
/// The version both the player and the submitting client report, since Sonora is both.
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub struct ListenBrainz {
    musicbrainz: Option<musicbrainz::Client>,
}

impl ListenBrainz {
    fn musicbrainz(&self) -> &musicbrainz::Client {
        match &self.musicbrainz {
            Some(client) => client,
            None => musicbrainz::shared(),
        }
    }
}

#[async_trait]
impl Service for ListenBrainz {
    fn id(&self) -> &'static str {
        "listenbrainz"
    }

    fn link(&self) -> Link {
        Link::Token
    }

    fn signup(&self) -> Option<&'static str> {
        Some(SETTINGS)
    }

    fn batch(&self) -> usize {
        BATCH
    }

    async fn connect(&self, secret: Secret) -> Result<Account> {
        let Secret::Token { token, server } = secret else {
            bail!("listenbrainz needs a user token");
        };
        let token = token.trim().to_owned();
        if token.is_empty() {
            bail!("listenbrainz needs a user token");
        }
        let server = base(&server);
        let api = match server.is_empty() {
            true => API,
            false => server.as_str(),
        };

        let answer: Validation = super::http()
            .get(format!("{api}/1/validate-token"))
            .header(AUTHORIZATION, format!("Token {token}"))
            .send()
            .await
            .context("cannot reach listenbrainz")?
            .json()
            .await
            .context("cannot read the listenbrainz answer")?;

        if !answer.valid {
            let message = answer.message.unwrap_or_default();
            bail!("listenbrainz refused the token: {message}");
        }

        let name = answer
            .user_name
            .filter(|name| !name.is_empty())
            .or_else(|| (!server.is_empty()).then(|| host(&server)))
            .unwrap_or_default();
        Ok(Account {
            session: token,
            server,
            name,
            ..Account::default()
        })
    }

    async fn now_playing(&self, account: &Account, play: &Play, _: Duration) -> Result<()> {
        let identity = self.musicbrainz().identify(play).await;
        submit(
            account,
            "playing_now",
            &[listen(play, false, identity.as_ref())],
        )
        .await
    }

    async fn favorite(&self, account: &Account, play: &Play, saved: bool) -> Result<()> {
        let recording = match play.recording_mbid.as_deref().and_then(RecordingMbid::read) {
            Some(recording) => Some(String::from(recording)),
            None => self
                .musicbrainz()
                .try_identify(play)
                .await?
                .map(|identity| identity.recording),
        };
        feedback(account, recording.as_deref(), saved).await
    }

    async fn scrobble(&self, account: &Account, plays: &[Play]) -> Result<()> {
        let deadline = Instant::now() + LOOKUP_BUDGET;
        for batch in plays.chunks(BATCH) {
            let mut identities = Vec::with_capacity(batch.len());
            for play in batch {
                let identity = match Instant::now() < deadline {
                    true => self.musicbrainz().identify(play).await,
                    false => self.musicbrainz().known(play),
                };
                identities.push(identity);
            }
            let listens: Vec<Listen<'_>> = batch
                .iter()
                .zip(&identities)
                .map(|(play, identity)| listen(play, true, identity.as_ref()))
                .collect();
            // `single` carries exactly one listen, and several go as an `import`
            let kind = match listens.len() {
                1 => "single",
                _ => "import",
            };
            submit(account, kind, &listens).await?;
        }
        Ok(())
    }
}

/// Where this account's instance lives. An empty `server` means the public one.
fn api(account: &Account) -> &str {
    match account.server.is_empty() {
        true => API,
        false => account.server.trim_end_matches('/'),
    }
}

/// The root an instance's `/1/` endpoints hang off. Users paste either the root or the API path
/// that tools such as multi-scrobbler print, so a trailing `/1` is dropped.
fn base(url: &str) -> String {
    let url = root(url);
    match url.strip_suffix("/1") {
        Some(rest) => rest.trim_end_matches('/').to_owned(),
        None => url,
    }
}

/// Feedback needs a MusicBrainz recording id, even when the provider knows its own id.
async fn feedback(account: &Account, recording: Option<&str>, saved: bool) -> Result<()> {
    let Some(recording) = recording else {
        return Ok(());
    };
    super::http()
        .post(format!("{}/1/feedback/recording-feedback", api(account)))
        .header(AUTHORIZATION, format!("Token {}", account.session))
        .json(&serde_json::json!({
            "recording_mbid": recording,
            "score": u8::from(saved),
        }))
        .send()
        .await
        .context("cannot reach listenbrainz")?
        .error_for_status()
        .context("listenbrainz refused the feedback")?;
    Ok(())
}

async fn submit(account: &Account, kind: &str, payload: &[Listen<'_>]) -> Result<()> {
    let answer = super::http()
        .post(format!("{}/1/submit-listens", api(account)))
        .header(AUTHORIZATION, format!("Token {}", account.session))
        .json(&Submission {
            listen_type: kind,
            payload,
        })
        .send()
        .await
        .context("cannot reach listenbrainz")?;

    if answer.status().is_success() {
        return Ok(());
    }
    let status = answer.status();
    let body = answer.text().await.unwrap_or_default();
    // a bad request names a listen the server will never take, unlike a refused token or an
    // outage
    if status == reqwest::StatusCode::BAD_REQUEST {
        return Err(Rejected(format!("listenbrainz ({status}): {body}")).into());
    }
    bail!("listenbrainz refused the request ({status}): {body}");
}

/// Builds one listen. `timed` is false for the now-playing report, which carries no start time.
/// `identity` adds the MusicBrainz ids, so the server need not match the listen by its text.
fn listen<'a>(play: &'a Play, timed: bool, identity: Option<&'a Identity>) -> Listen<'a> {
    let source = play.source.as_ref();
    let ids = source.map(|source| &source.ids);
    let spotify = matches!(ids, Some(SourceIds::Spotify { .. }));
    Listen {
        listened_at: timed.then(|| play.timestamp()),
        track_metadata: Metadata {
            artist_name: &play.artist,
            track_name: &play.title,
            release_name: play.release(),
            additional_info: Extra {
                duration_ms: (!play.duration.is_zero())
                    .then(|| play.duration.as_millis().min(u64::MAX as u128) as u64),
                media_player: CLIENT,
                media_player_version: VERSION,
                submission_client: CLIENT,
                submission_client_version: VERSION,
                isrc: identity
                    .and_then(|found| found.isrc.as_deref())
                    .or_else(|| play.isrc.as_deref().filter(|isrc| !isrc.is_empty())),
                recording_mbid: identity.map(|found| found.recording.as_str()),
                release_mbid: identity.and_then(|found| found.release.as_deref()),
                artist_mbids: identity
                    .and_then(|found| found.artist.as_deref())
                    .into_iter()
                    .collect(),
                release_group_mbid: identity.and_then(|found| found.release_group.as_deref()),
                track_mbid: identity.and_then(|found| found.track.as_deref()),
                artist_names: play.artists.iter().map(String::as_str).collect(),
                tracknumber: play.track_number,
                discnumber: play.disc_number,
                music_service: source.map(|source| source.domain.as_str()),
                music_service_name: source
                    .map(|source| source.name.as_str())
                    .filter(|name| !name.is_empty()),
                origin_url: source.map(|source| source.url.as_str()),
                spotify_id: source.map(|source| source.url.as_str()).filter(|_| spotify),
                spotify_album_id: match ids {
                    Some(SourceIds::Spotify { album, .. }) => album.as_deref(),
                    _ => None,
                },
                spotify_artist_ids: match ids {
                    Some(SourceIds::Spotify { artists, .. }) => {
                        artists.iter().map(String::as_str).collect()
                    }
                    _ => Vec::new(),
                },
                youtube_id: match ids {
                    Some(SourceIds::YouTube(video)) => Some(video.as_str()),
                    _ => None,
                },
            },
        },
    }
}

#[derive(Deserialize)]
struct Validation {
    valid: bool,
    user_name: Option<String>,
    message: Option<String>,
}

#[derive(Serialize)]
struct Submission<'a> {
    listen_type: &'a str,
    payload: &'a [Listen<'a>],
}

#[derive(Serialize)]
struct Listen<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    listened_at: Option<i64>,
    track_metadata: Metadata<'a>,
}

#[derive(Serialize)]
struct Metadata<'a> {
    artist_name: &'a str,
    track_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_name: Option<&'a str>,
    additional_info: Extra<'a>,
}

#[derive(Serialize)]
struct Extra<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    media_player: &'static str,
    media_player_version: &'static str,
    submission_client: &'static str,
    submission_client_version: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    isrc: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recording_mbid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_mbid: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    artist_mbids: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release_group_mbid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    track_mbid: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    artist_names: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracknumber: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discnumber: Option<u32>,
    /// The canonical domain of the streaming service the track played from. A file or a server
    /// of the listener's own names none, nor an `origin_url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    music_service: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    music_service_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin_url: Option<&'a str>,
    /// Spotify's link to the track, the same as `origin_url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    spotify_album_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    spotify_artist_ids: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    youtube_id: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::Source;
    use crate::tests::{Scripted, endpoint, play};

    const RECORDING_MBID: &str = "11111111-2222-3333-4444-555555555555";

    fn service_against(musicbrainz_url: &str) -> ListenBrainz {
        ListenBrainz {
            musicbrainz: Some(musicbrainz::Client::new(
                musicbrainz_url,
                Duration::ZERO,
                Duration::ZERO,
            )),
        }
    }

    fn matched_recording_body() -> String {
        json!({
            "recordings": [{
                "id": RECORDING_MBID,
                "title": "Title",
                "length": 200_000,
                "artist-credit": [{
                    "name": "Artist",
                    "artist": {
                        "id": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
                        "name": "Artist"
                    }
                }]
            }]
        })
        .to_string()
    }

    #[tokio::test]
    async fn favorite_propagates_transient_musicbrainz_failure_without_caching_and_retries_cleanly()
    {
        let mut mb_replies = vec![("503 Service Unavailable", "{}".into()); musicbrainz::ATTEMPTS];
        mb_replies.push(("200 OK", matched_recording_body()));
        mb_replies.push(("200 OK", r#"{"releases":[]}"#.into()));
        let mb = Scripted::start(mb_replies).await;
        let lb = Scripted::start(vec![("200 OK", "{}".into()), ("200 OK", "{}".into())]).await;
        let service = service_against(mb.url());
        let account = Account {
            server: lb.url().into(),
            session: "test-token".into(),
            ..Account::default()
        };
        let listen = play(None);

        let error = service.favorite(&account, &listen, true).await.unwrap_err();
        assert!(crate::Temporary::in_error(&error));
        assert!(lb.requests().is_empty());
        assert_eq!(mb.requests().len(), musicbrainz::ATTEMPTS);

        service.favorite(&account, &listen, true).await.unwrap();
        assert_eq!(mb.requests().len(), musicbrainz::ATTEMPTS + 2);
        let requests = lb.requests();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0]
                .0
                .starts_with("POST /1/feedback/recording-feedback HTTP/1.1\r\n")
        );
        assert_eq!(
            serde_json::from_str::<Value>(&requests[0].1).unwrap(),
            json!({
                "recording_mbid": RECORDING_MBID,
                "score": 1,
            })
        );

        service.favorite(&account, &listen, false).await.unwrap();
        assert_eq!(mb.requests().len(), musicbrainz::ATTEMPTS + 2);
        let requests = lb.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(&requests[1].1).unwrap(),
            json!({
                "recording_mbid": RECORDING_MBID,
                "score": 0,
            })
        );
    }

    #[tokio::test]
    async fn favorite_succeeds_and_caches_genuine_musicbrainz_no_match() {
        let mb = Scripted::start(vec![("200 OK", r#"{"recordings":[]}"#.into())]).await;
        let lb = Scripted::start(Vec::new()).await;
        let service = service_against(mb.url());
        let account = Account {
            server: lb.url().into(),
            session: "test-token".into(),
            ..Account::default()
        };
        let listen = play(None);

        service.favorite(&account, &listen, true).await.unwrap();
        assert_eq!(mb.requests().len(), 1);
        assert!(lb.requests().is_empty());

        service.favorite(&account, &listen, false).await.unwrap();
        assert_eq!(mb.requests().len(), 1);
        assert!(lb.requests().is_empty());
    }

    #[tokio::test]
    async fn ordinary_listens_stay_best_effort_without_caching_transient_lookup_failures() {
        let mb = Scripted::start(vec![
            ("502 Bad Gateway", "{}".into()),
            ("502 Bad Gateway", "{}".into()),
            ("200 OK", matched_recording_body()),
            ("200 OK", r#"{"releases":[]}"#.into()),
        ])
        .await;
        let lb = Scripted::start(vec![
            ("200 OK", "{}".into()),
            ("200 OK", "{}".into()),
            ("200 OK", "{}".into()),
        ])
        .await;
        let service = service_against(mb.url());
        let account = Account {
            server: lb.url().into(),
            session: "test-token".into(),
            ..Account::default()
        };
        let listen = play(None);

        service
            .now_playing(&account, &listen, Duration::ZERO)
            .await
            .unwrap();
        service
            .scrobble(&account, std::slice::from_ref(&listen))
            .await
            .unwrap();
        service.favorite(&account, &listen, true).await.unwrap();

        assert_eq!(mb.requests().len(), 4);
        let requests = lb.requests();
        assert_eq!(requests.len(), 3);
        let now_playing: Value = serde_json::from_str(&requests[0].1).unwrap();
        assert_eq!(now_playing["listen_type"], json!("playing_now"));
        assert!(
            now_playing["payload"][0]["track_metadata"]["additional_info"]
                .get("recording_mbid")
                .is_none()
        );
        let scrobble: Value = serde_json::from_str(&requests[1].1).unwrap();
        assert_eq!(scrobble["listen_type"], json!("single"));
        assert!(
            scrobble["payload"][0]["track_metadata"]["additional_info"]
                .get("recording_mbid")
                .is_none()
        );
        assert_eq!(
            serde_json::from_str::<Value>(&requests[2].1).unwrap(),
            json!({
                "recording_mbid": RECORDING_MBID,
                "score": 1,
            })
        );
    }

    #[tokio::test]
    async fn feedback_uses_the_recording_and_preserves_the_server_prefix() {
        let identity = Identity {
            recording: "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2".into(),
            release: None,
            release_group: None,
            track: None,
            artist: None,
            isrc: None,
        };
        for (saved, score) in [(true, 1), (false, 0)] {
            let (url, request) = endpoint("200 OK").await;
            let account = Account {
                server: base(&format!("{url}/custom/listenbrainz/1/")),
                session: "test-token".into(),
                ..Account::default()
            };
            feedback(&account, None, saved).await.unwrap();
            feedback(&account, Some(identity.recording.as_str()), saved)
                .await
                .unwrap();
            let (headers, body) = request.await.unwrap();
            assert!(headers.starts_with(
                "POST /custom/listenbrainz/1/feedback/recording-feedback HTTP/1.1\r\n"
            ));
            assert!(
                headers
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case("authorization: Token test-token"))
            );
            assert_eq!(
                serde_json::from_str::<Value>(&body).unwrap(),
                json!({
                    "recording_mbid": identity.recording, "score": score,
                })
            );
        }
    }

    fn info(play: &Play) -> Value {
        let listen = serde_json::to_value(listen(play, true, None)).unwrap();
        listen["track_metadata"]["additional_info"].clone()
    }

    #[test]
    fn only_a_streaming_service_names_itself() {
        let own = info(&play(None));
        assert_eq!(own["artist_names"], json!(["Artist", "Guest"]));
        assert_eq!(own["tracknumber"], json!(3));
        for key in ["discnumber", "music_service", "origin_url", "spotify_id"] {
            assert!(
                own.get(key).is_none(),
                "{key} sent for a library of the listener's own"
            );
        }

        let spotify = info(&play(Some(Source {
            domain: "spotify.com".into(),
            name: "Spotify".into(),
            url: "https://open.spotify.com/track/t".into(),
            ids: SourceIds::Spotify {
                album: Some("https://open.spotify.com/album/a".into()),
                artists: vec!["https://open.spotify.com/artist/r".into()],
            },
        })));
        assert_eq!(spotify["music_service"], json!("spotify.com"));
        assert_eq!(spotify["spotify_id"], spotify["origin_url"]);
        assert_eq!(
            spotify["spotify_album_id"],
            json!("https://open.spotify.com/album/a")
        );
        assert!(spotify.get("youtube_id").is_none());

        let youtube = info(&play(Some(Source {
            domain: "music.youtube.com".into(),
            name: "YouTube Music".into(),
            url: "https://music.youtube.com/watch?v=v".into(),
            ids: SourceIds::YouTube("v".into()),
        })));
        assert_eq!(youtube["youtube_id"], json!("v"));
        assert!(youtube.get("spotify_id").is_none());
    }

    #[tokio::test]
    async fn favorite_uses_valid_embedded_recording_mbid_and_skips_musicbrainz_lookup() {
        let mb = Scripted::start(Vec::new()).await;
        let lb = Scripted::start(vec![
            ("503 Service Unavailable", "{}".into()),
            ("200 OK", "{}".into()),
            ("200 OK", "{}".into()),
        ])
        .await;
        let service = service_against(mb.url());
        let account = Account {
            server: lb.url().into(),
            session: "test-token".into(),
            ..Account::default()
        };
        let mut listen = play(None);
        listen.isrc = Some("USRC17607839".into());
        listen.recording_mbid = Some("  CDD18D7D-5FC1-4EB1-A74E-0B4C7DB31CA2  ".into());
        let expected = "cdd18d7d-5fc1-4eb1-a74e-0b4c7db31ca2";

        let error = service.favorite(&account, &listen, true).await.unwrap_err();
        assert!(crate::Temporary::in_error(&error));
        assert!(mb.requests().is_empty());

        service.favorite(&account, &listen, true).await.unwrap();
        service.favorite(&account, &listen, false).await.unwrap();
        assert!(mb.requests().is_empty());

        let requests = lb.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            serde_json::from_str::<Value>(&requests[1].1).unwrap(),
            json!({
                "recording_mbid": expected,
                "score": 1,
            })
        );
        assert_eq!(
            serde_json::from_str::<Value>(&requests[2].1).unwrap(),
            json!({
                "recording_mbid": expected,
                "score": 0,
            })
        );
    }

    #[tokio::test]
    async fn favorite_falls_back_to_isrc_and_title_lookup_with_retries_for_invalid_recording_mbid()
    {
        let mut mb_replies = vec![("503 Service Unavailable", "{}".into()); musicbrainz::ATTEMPTS];
        mb_replies.push(("200 OK", matched_recording_body()));
        mb_replies.push(("200 OK", r#"{"releases":[]}"#.into()));
        mb_replies.push(("200 OK", matched_recording_body()));
        mb_replies.push(("200 OK", r#"{"releases":[]}"#.into()));
        let mb = Scripted::start(mb_replies).await;
        let lb = Scripted::start(vec![("200 OK", "{}".into()), ("200 OK", "{}".into())]).await;
        let service = service_against(mb.url());
        let account = Account {
            server: lb.url().into(),
            session: "test-token".into(),
            ..Account::default()
        };

        let mut isrc_listen = play(None);
        isrc_listen.isrc = Some("USRC17607839".into());
        isrc_listen.recording_mbid = Some("not-a-uuid".into());

        let error = service
            .favorite(&account, &isrc_listen, true)
            .await
            .unwrap_err();
        assert!(crate::Temporary::in_error(&error));
        assert!(lb.requests().is_empty());

        service
            .favorite(&account, &isrc_listen, true)
            .await
            .unwrap();
        assert!(mb.requests()[musicbrainz::ATTEMPTS].0.contains("isrc"));

        let mut title_listen = play(None);
        title_listen.recording_mbid = Some("00000000-0000-0000-0000-000000000000".into());
        service
            .favorite(&account, &title_listen, false)
            .await
            .unwrap();
        assert!(
            mb.requests()[musicbrainz::ATTEMPTS + 2]
                .0
                .contains("recording")
        );

        let requests = lb.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(&requests[0].1).unwrap(),
            json!({
                "recording_mbid": RECORDING_MBID,
                "score": 1,
            })
        );
        assert_eq!(
            serde_json::from_str::<Value>(&requests[1].1).unwrap(),
            json!({
                "recording_mbid": RECORDING_MBID,
                "score": 0,
            })
        );
    }
}
