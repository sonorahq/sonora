use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use async_trait::async_trait;
use md5::{Digest, Md5};
use music::escape;
use percent_encoding::percent_decode_str;
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use super::{Account, KeyRefused, Link, Play, Rejected, Secret, Service};

/// The loopback address the browser hands the token back on.
const PORT: u16 = 8990;
const PATH: &str = "/scrobble";
/// How long the user has to approve in the browser before the link is given up on.
const WAIT: Duration = Duration::from_secs(300);
/// How many listens last.fm's `track.scrobble` takes in one call.
const LASTFM_BATCH: usize = 50;
/// The error codes that refuse the key rather than the request: invalid, then suspended.
const KEY_REFUSED: [u32; 2] = [10, 26];
/// The error codes that refuse the listens themselves: invalid parameters, then an invalid
/// resource. Sending them again cannot help.
const REJECTED: [u32; 2] = [6, 7];

const PAGE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n\
    <html><body>Sonora is connected. You can close this window.</body></html>";

/// Libre.fm issues no API accounts, so the key and secret its protocol still asks for are ours
/// and constant.
const ANONYMOUS: &str = "sonora";

/// The last.fm 2.0 API. Libre.fm runs GNU FM, which answers the same methods at its own urls, so
/// the two services are one type with different addresses.
pub struct AudioScrobbler {
    id: &'static str,
    endpoint: &'static str,
    authorize: &'static str,
    signup: Option<&'static str>,
    link: Link,
    /// How many listens one `track.scrobble` carries. One means the server only implements the
    /// single unindexed form, which is what GNU FM does.
    batch: usize,
}

pub const LASTFM: AudioScrobbler = AudioScrobbler {
    id: "lastfm",
    endpoint: "https://ws.audioscrobbler.com/2.0/",
    authorize: "https://www.last.fm/api/auth/",
    signup: Some("https://www.last.fm/api/account/create"),
    link: Link::Keys,
    batch: LASTFM_BATCH,
};

pub const LIBREFM: AudioScrobbler = AudioScrobbler {
    id: "librefm",
    endpoint: "https://libre.fm/2.0/",
    authorize: "https://libre.fm/api/auth/",
    signup: None,
    link: Link::Browser,
    batch: 1,
};

#[async_trait]
impl Service for AudioScrobbler {
    fn id(&self) -> &'static str {
        self.id
    }

    fn link(&self) -> Link {
        self.link
    }

    fn signup(&self) -> Option<&'static str> {
        self.signup
    }

    fn batch(&self) -> usize {
        self.batch
    }

    async fn connect(&self, secret: Secret) -> Result<Account> {
        let (key, shared) = match secret {
            Secret::Keys { key, secret } => (key.trim().to_owned(), secret.trim().to_owned()),
            Secret::None => (ANONYMOUS.to_owned(), ANONYMOUS.to_owned()),
            _ => bail!("{} needs an api key and a secret", self.id),
        };
        if key.is_empty() || shared.is_empty() {
            bail!("{} needs an api key and a secret", self.id);
        }
        // Last.fm refuses a bad key on its approval page and never calls back, so the key is
        // checked here first, where a refusal still reaches the settings row. Any other failure
        // is left to the browser flow, which asks for a token of its own.
        if self.link == Link::Keys {
            let form = vec![
                ("method".to_owned(), "auth.getToken".to_owned()),
                ("api_key".to_owned(), key.clone()),
            ];
            if let Err(error) = post(self.endpoint, &shared, form).await
                && KeyRefused::in_error(&error)
            {
                return Err(error);
            }
        }

        let listener = TcpListener::bind(("127.0.0.1", PORT))
            .await
            .context("cannot listen for the scrobbling callback")?;
        open::that_in_background(authorize_url(self.authorize, &key));

        let token = token(listener).await?;
        let form = vec![
            ("method".to_owned(), "auth.getSession".to_owned()),
            ("api_key".to_owned(), key.clone()),
            ("token".to_owned(), token),
        ];
        let answer = post(self.endpoint, &shared, form).await?;
        let Some(granted) = answer.session else {
            bail!("{} returned no session", self.id);
        };

        Ok(Account {
            key,
            secret: shared,
            session: granted.key,
            name: granted.name,
            ..Account::default()
        })
    }

    async fn now_playing(&self, account: &Account, play: &Play, _: Duration) -> Result<()> {
        let mut form = vec![
            ("method".to_owned(), "track.updateNowPlaying".to_owned()),
            ("artist".to_owned(), play.artist.clone()),
            ("track".to_owned(), play.title.clone()),
        ];
        if let Some(seconds) = play.seconds() {
            form.push(("duration".to_owned(), seconds.to_string()));
        }
        if let Some(album) = play.release() {
            form.push(("album".to_owned(), album.to_owned()));
        }
        self.call(account, form).await.map(|_| ())
    }

    async fn favorite(&self, account: &Account, play: &Play, saved: bool) -> Result<()> {
        let method = match saved {
            true => "track.love",
            false => "track.unlove",
        };
        let form = vec![
            ("method".to_owned(), method.to_owned()),
            ("artist".to_owned(), play.artist.clone()),
            ("track".to_owned(), play.title.clone()),
        ];
        self.call(account, form).await.map(|_| ())
    }

    async fn scrobble(&self, account: &Account, plays: &[Play]) -> Result<()> {
        for batch in plays.chunks(self.batch) {
            let mut form = vec![("method".to_owned(), "track.scrobble".to_owned())];
            for (index, play) in batch.iter().enumerate() {
                form.push((self.slot("artist", index), play.artist.clone()));
                form.push((self.slot("track", index), play.title.clone()));
                form.push((self.slot("timestamp", index), play.timestamp().to_string()));
                if let Some(seconds) = play.seconds() {
                    form.push((self.slot("duration", index), seconds.to_string()));
                }
                if let Some(album) = play.release() {
                    form.push((self.slot("album", index), album.to_owned()));
                }
            }
            let answer = self.call(account, form).await?;
            let ignored = answer.scrobbles.as_ref().map_or(0, ignored);
            if ignored > 0 {
                log::warn!(
                    "scrobble: {} ignored {ignored} of {} listens",
                    self.id,
                    batch.len()
                );
            }
        }
        Ok(())
    }
}

impl AudioScrobbler {
    /// Names one listen's parameter. A batching server numbers them, a single-listen one takes
    /// the plain name and would read a numbered parameter as an array.
    fn slot(&self, name: &str, index: usize) -> String {
        match self.batch > 1 {
            true => format!("{name}[{index}]"),
            false => name.to_owned(),
        }
    }

    async fn call(&self, account: &Account, mut form: Vec<(String, String)>) -> Result<Answer> {
        form.push(("api_key".to_owned(), account.key.clone()));
        form.push(("sk".to_owned(), account.session.clone()));
        post(self.endpoint, &account.secret, form).await
    }
}

#[derive(Deserialize)]
struct Answer {
    error: Option<u32>,
    message: Option<String>,
    session: Option<Granted>,
    /// What `track.scrobble` says about the batch, kept loose since only one count is read.
    scrobbles: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Granted {
    key: String,
    name: String,
}

fn authorize_url(authorize: &str, key: &str) -> String {
    format!(
        "{authorize}?api_key={}&cb={}",
        escape::component(key),
        escape::component(&format!("http://127.0.0.1:{PORT}{PATH}"))
    )
}

/// Waits for the browser to come back with the request token. Anything else that reaches the
/// listener is answered and ignored, so a stray favicon fetch does not end the wait.
async fn token(listener: TcpListener) -> Result<String> {
    let deadline = tokio::time::Instant::now() + WAIT;

    loop {
        let accepted = tokio::time::timeout_at(deadline, listener.accept())
            .await
            .context("the browser did not come back in time")?;
        let (mut stream, _) = accepted.context("cannot accept the scrobbling callback")?;

        let mut line = String::new();
        let read = BufReader::new(&mut stream).read_line(&mut line).await;
        if let Err(error) = read {
            log::warn!("scrobble: cannot read the callback: {error}");
            continue;
        }
        let found = parameter(&line, "token");
        stream.write_all(PAGE.as_bytes()).await.ok();
        if let Some(token) = found {
            return Ok(token);
        }
    }
}

/// Signs the form the way the protocol asks, posts it and turns a refusal into an error. A refused
/// key comes back as [`KeyRefused`], so the caller can tell it from a passing failure.
async fn post(endpoint: &str, secret: &str, mut form: Vec<(String, String)>) -> Result<Answer> {
    form.sort_by(|left, right| left.0.cmp(&right.0));
    form.push(("api_sig".to_owned(), signature(&form, secret)));
    form.push(("format".to_owned(), "json".to_owned()));

    let response = super::http()
        .post(endpoint)
        .form(&form)
        .send()
        .await
        .context("cannot reach the scrobbling service")?;
    // Outages can return an HTML page. Keep the HTTP status even without a JSON answer.
    if super::temporary_status(response.status()) {
        response.error_for_status_ref()?;
    }
    let status = response.error_for_status_ref().err();
    let answer: Answer = response
        .json()
        .await
        .context("cannot read the scrobbling answer")?;

    if let Some(code) = answer.error {
        let message = answer.message.unwrap_or_default();
        if KEY_REFUSED.contains(&code) {
            return Err(KeyRefused { code, message }.into());
        }
        if REJECTED.contains(&code) {
            return Err(Rejected(format!("({code}) {message}")).into());
        }
        // Operation failed, service offline, or temporarily unavailable.
        if matches!(code, 8 | 11 | 16) {
            return Err(super::Temporary(format!("({code}) {message}")).into());
        }
        bail!("the scrobbling service refused the request ({code}): {message}");
    }
    if let Some(error) = status {
        return Err(error.into());
    }
    Ok(answer)
}

fn signature(form: &[(String, String)], secret: &str) -> String {
    let mut base = String::new();
    for (name, value) in form {
        base.push_str(name);
        base.push_str(value);
    }
    base.push_str(secret);
    Md5::digest(base.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn parameter(request: &str, name: &str) -> Option<String> {
    let (_, query) = request.split_whitespace().nth(1)?.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (key == name).then(|| percent_decode_str(value).decode_utf8_lossy().into_owned())
    })
}

/// How many listens of a batch the service dropped. It answers success even when its filters
/// dropped every listen, and only this count tells. Last.fm spells it as a number and GNU FM may
/// spell it as a string, so both are read.
fn ignored(scrobbles: &serde_json::Value) -> u64 {
    let Some(ignored) = scrobbles.pointer("/@attr/ignored") else {
        return 0;
    };
    ignored
        .as_u64()
        .or_else(|| ignored.as_str()?.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{endpoint, play};

    #[tokio::test]
    async fn only_temporary_http_failures_warrant_a_retry() {
        for (status, retry) in [("503 Service Unavailable", true), ("403 Forbidden", false)] {
            let (url, request) = endpoint(status).await;
            let mut service = LASTFM;
            service.endpoint = url.leak();
            let error = service
                .favorite(&Account::default(), &play(None), true)
                .await
                .unwrap_err();
            request.await.unwrap();
            assert_eq!(crate::Temporary::in_error(&error), retry);
        }
    }

    #[tokio::test]
    async fn favorites_use_signed_unindexed_forms_on_both_services() {
        let account = Account {
            key: "key".into(),
            secret: "secret".into(),
            session: "session".into(),
            ..Account::default()
        };
        for (saved, method, signature) in [
            (true, "track.love", "3ead18d03fd3b021f712e1b1f8a85723"),
            (false, "track.unlove", "576d4477984367bf25d57dbd32c9a867"),
        ] {
            for mut service in [LASTFM, LIBREFM] {
                let (url, request) = endpoint("200 OK").await;
                service.endpoint = url.leak();
                service
                    .favorite(&account, &play(None), saved)
                    .await
                    .unwrap();
                let (headers, body) = request.await.unwrap();
                assert!(headers.starts_with("POST / HTTP/1.1\r\n"));
                assert_eq!(
                    body,
                    format!(
                        "api_key=key&artist=Artist&method={method}&sk=session&track=Title&api_sig={signature}&format=json"
                    )
                );
            }
        }
    }
}
