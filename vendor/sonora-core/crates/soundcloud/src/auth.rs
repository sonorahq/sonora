//! What SoundCloud needs to answer for an account: the cookies the sign-in window brings back,
//! and the public `client_id` of SoundCloud's own web player.
//!
//! The `client_id` is the one every visitor to soundcloud.com gets; it is read off the site's
//! script bundle rather than registered for, which makes it the brittle half of this file and
//! the reason it is isolated here. The cookies are the account, and they are never logged.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use music::credentials;
use reqwest::header::HeaderName;
use serde::{Deserialize, Serialize};

/// The cookie that proves a signed-in session. Its value is the bearer token every api-v2 call
/// sends as `Authorization: OAuth …`.
pub(crate) const PROOF: &[&str] = &["oauth_token"];

/// The access token's cookie.
pub(crate) const TOKEN: &str = "oauth_token";

/// The cookie holding what renews the access token. It is `HttpOnly`, so only the sign-in
/// window's cookie store hands it over, and pasting `oauth_token` alone gives a day-long session.
pub(crate) const REFRESH: &str = "oauth_refresh_token";

/// The anti-bot cookie DataDome sets on `.soundcloud.com`. Writes without a fresh one are
/// answered with a captcha.
pub(crate) const DATADOME: &str = "datadome";

/// The header the web player's anti-bot script adds to every api call, with the [`DATADOME`]
/// cookie's value. SoundCloud's DataDome integration reads the visitor's session from it, and
/// then renews the cookie as [`DATADOME_RENEWED`] instead of `Set-Cookie`.
pub(crate) const DATADOME_CLIENT: HeaderName = HeaderName::from_static("x-datadome-clientid");

/// Where DataDome renews the `datadome` cookie for a call that carried [`DATADOME_CLIENT`].
pub(crate) const DATADOME_RENEWED: HeaderName = HeaderName::from_static("x-set-cookie");

/// A `client_id` supplied by hand, which skips reading one off the site. Useful when SoundCloud
/// changes its bundle and the scrape below stops finding it.
pub const CLIENT_ID_ENV: &str = "SONORA_SOUNDCLOUD_CLIENT_ID";

/// What Safari 17.5 says about itself on this system. The api calls and the check window present
/// it, so DataDome sees one browser behind both. A Mac names its own platform, since the page
/// reads it back off the engine, and an iPhone names a Mac as well.
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
pub(crate) const AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Safari/605.1.15";

/// What the sign-in window presents. An iPhone says what its WebKit says for a desktop site.
/// SoundCloud's mobile site signs in under a `client_id` of its own, not the one the api calls and
/// renewals here belong to.
#[cfg(target_os = "ios")]
pub(crate) const WINDOW: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
#[cfg(not(target_os = "ios"))]
pub(crate) const WINDOW: &str = AGENT;

/// The `Accept-Language` a browser on this system sends: its locale, then English.
pub(crate) static LANGUAGE: LazyLock<String> = LazyLock::new(|| {
    let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_owned());
    let tongue = locale
        .split('-')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match tongue.len() == 2 && tongue != "en" {
        true => format!("{locale},{tongue};q=0.9,en;q=0.8"),
        false => "en-US,en;q=0.9".to_owned(),
    }
});

/// How many times the listener signed out in this process. Every write of the stored session
/// holds it, so a client of an account signed out of, still finishing a call, never writes that
/// session back.
static SIGN_OUTS: Mutex<u64> = Mutex::new(0);

/// The page whose script bundles carry the web player's `client_id`.
const SITE: &str = "https://soundcloud.com/";

/// The file beside the account's that keeps the last `client_id` read off the site.
const KEPT: &str = "client.json";

/// How long a kept `client_id` is trusted before the site is read again. SoundCloud rotates it
/// every few weeks, and a refused one is read again at once anyway.
const KEEP_FOR: Duration = Duration::from_secs(3 * 24 * 60 * 60);

/// How long the page or a script bundle may take to arrive.
const PATIENCE: Duration = Duration::from_secs(30);

/// A signed-in account as it is kept on disk: every cookie the sign-in window handed over, by
/// name, and the user id the session belongs to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Credentials {
    pub cookies: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

impl Credentials {
    /// The access token, which every api call carries.
    pub fn token(&self) -> Option<&str> {
        self.cookies
            .get(TOKEN)
            .map(String::as_str)
            .filter(|it| !it.is_empty())
    }

    /// Whether the session can renew its access token by itself.
    pub fn renewable(&self) -> bool {
        self.cookies.get(REFRESH).is_some_and(|it| !it.is_empty())
    }

    /// The whole jar as a `Cookie` header.
    pub fn header(&self) -> String {
        header(&self.cookies, |_| true)
    }

    /// The anti-bot cookie's value, which every api call carries as the cookie and in
    /// [`DATADOME_CLIENT`], the header the web player's script adds.
    pub fn datadome(&self) -> Option<String> {
        let value = self.cookies.get(DATADOME)?;
        (!value.is_empty()).then(|| value.clone())
    }

    /// Takes in every cookie an answer sets, in `Set-Cookie` or in the header DataDome renews its
    /// own through: a new value replaces the old one, and a cookie set empty or already expired
    /// is dropped. Answers whether anything changed.
    pub fn absorb(&mut self, headers: &reqwest::header::HeaderMap) -> bool {
        let mut changed = false;
        let set = headers
            .get_all(reqwest::header::SET_COOKIE)
            .into_iter()
            .chain(headers.get_all(DATADOME_RENEWED));
        for line in set {
            let Ok(line) = line.to_str() else { continue };
            let Some((name, value, gone)) = set_cookie(line) else {
                continue;
            };
            if gone || value.is_empty() {
                changed |= self.cookies.remove(name).is_some();
            } else if self.cookies.get(name).map(String::as_str) != Some(value) {
                self.cookies.insert(name.to_owned(), value.to_owned());
                changed = true;
            }
        }
        changed
    }
}

/// Reads what the sign-in window or the user hands over: a whole `Cookie` header, a lone
/// `oauth_token=…` pair, or the bare token. Refuses anything without an access token.
pub fn cookies(input: &str) -> Result<BTreeMap<String, String>> {
    let trimmed = input.trim();
    let mut jar = BTreeMap::new();
    for pair in trimmed.split(';') {
        if let Some((name, value)) = pair.trim().split_once('=') {
            let (name, value) = (name.trim(), value.trim().trim_matches('"'));
            if !name.is_empty() && !value.is_empty() {
                jar.insert(name.to_owned(), value.to_owned());
            }
        }
    }
    if jar.is_empty() && token_like(trimmed) {
        jar.insert(TOKEN.to_owned(), trimmed.to_owned());
    }
    match jar.get(TOKEN) {
        Some(token) if token_like(token) => Ok(jar),
        Some(_) => bail!("the oauth_token cookie does not look like one"),
        None => bail!("the cookies carry no oauth_token; sign in to soundcloud.com first"),
    }
}

/// A token is either a JWT or the older `2-123456-…` form; both are long runs without spaces.
fn token_like(value: &str) -> bool {
    value.len() >= 20
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// When a JWT access token stops being accepted, read from its `exp` claim. The older token
/// form carries no date and is treated as lasting.
pub(crate) fn expiry(token: &str) -> Option<SystemTime> {
    let payload = URL_SAFE_NO_PAD.decode(token.split('.').nth(1)?).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_secs(claims.get("exp")?.as_u64()?))
}

fn path() -> PathBuf {
    credentials::dir("soundcloud").join(credentials::FILE)
}

pub(crate) fn load() -> Option<Credentials> {
    let bytes = std::fs::read(path()).ok()?;
    let credentials: Credentials = serde_json::from_slice(&bytes).ok()?;
    credentials.token().is_some().then_some(credentials)
}

/// The sign-outs so far, which a client takes when it connects and hands to every [`store`].
pub(crate) fn sign_outs() -> u64 {
    *SIGN_OUTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes the session to disk, unless the listener signed out since the client holding it
/// connected, `since` being the [`sign_outs`] it took then.
pub(crate) fn store(credentials: &Credentials, since: u64) -> Result<()> {
    let sign_outs = SIGN_OUTS.lock().unwrap_or_else(PoisonError::into_inner);
    if *sign_outs != since {
        return Ok(());
    }
    let bytes = serde_json::to_vec_pretty(credentials)
        .context("cannot serialize soundcloud credentials")?;
    credentials::write(&path(), &bytes).context("cannot store soundcloud credentials")
}

/// Deletes the stored session, and keeps every client connected before from writing it back.
pub(crate) fn forget() {
    let mut sign_outs = SIGN_OUTS.lock().unwrap_or_else(PoisonError::into_inner);
    *sign_outs += 1;
    credentials::remove(&path());
    credentials::remove(&credentials::dir("soundcloud").join(KEPT));
}

/// The `client_id` as it is kept on disk, with when it was read.
#[derive(Deserialize, Serialize)]
struct KeptClient {
    id: String,
    read_at: u64,
}

/// The web player's `client_id`: the environment's, the one the last launch kept while it is
/// younger than `KEEP_FOR`, or one read off the site now. `fresh` skips the kept one, for when
/// SoundCloud just refused it.
pub(crate) async fn client_id(http: &reqwest::Client, fresh: bool) -> Result<String> {
    if let Some(id) = std::env::var(CLIENT_ID_ENV)
        .ok()
        .filter(|it| !it.is_empty())
    {
        return Ok(id);
    }
    if !fresh && let Some(id) = kept() {
        return Ok(id);
    }
    let id = read_client_id(http).await?;
    log::debug!("soundcloud: read a client id off the site");
    keep(&id);
    Ok(id)
}

fn kept() -> Option<String> {
    let body = std::fs::read(credentials::dir("soundcloud").join(KEPT)).ok()?;
    let kept: KeptClient = serde_json::from_slice(&body).ok()?;
    let read_at = UNIX_EPOCH + Duration::from_secs(kept.read_at);
    let age = SystemTime::now().duration_since(read_at).ok()?;
    (age < KEEP_FOR && valid_id(&kept.id)).then_some(kept.id)
}

fn keep(id: &str) {
    let read_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |it| it.as_secs());
    let body = match serde_json::to_vec(&KeptClient {
        id: id.to_owned(),
        read_at,
    }) {
        Ok(body) => body,
        Err(error) => return log::warn!("soundcloud: cannot encode the client id: {error}"),
    };
    if let Err(error) = credentials::write(&credentials::dir("soundcloud").join(KEPT), &body) {
        log::warn!("soundcloud: cannot keep the client id: {error:#}");
    }
}

/// Reads the `client_id` out of the script bundles soundcloud.com names. The one carrying it
/// has always been among the last few, so they are read from the end.
async fn read_client_id(http: &reqwest::Client) -> Result<String> {
    let html = fetch(http, SITE)
        .await
        .context("cannot reach soundcloud.com")?;
    let bundles = bundles(&html);
    if bundles.is_empty() {
        bail!("soundcloud.com names no script bundle");
    }
    for url in bundles.iter().rev() {
        let script = match fetch(http, url).await {
            Ok(script) => script,
            Err(error) => {
                log::debug!("soundcloud: cannot read a script bundle: {error:#}");
                continue;
            }
        };
        if let Some(id) = find_client_id(&script) {
            return Ok(id.to_owned());
        }
    }
    bail!("no soundcloud script bundle carries a client id")
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<String> {
    http.get(url)
        .header(reqwest::header::USER_AGENT, AGENT)
        .timeout(PATIENCE)
        .send()
        .await?
        .error_for_status()?
        .text()
        .await
        .map_err(Into::into)
}

/// Every script bundle url the page names, in page order.
fn bundles(html: &str) -> Vec<String> {
    const HOST: &str = "https://a-v2.sndcdn.com/assets/";
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = html[from..].find(HOST) {
        let start = from + at;
        let rest = &html[start..];
        let Some(end) = rest.find(".js") else { break };
        let url = &rest[..end + ".js".len()];
        if !url[HOST.len()..].contains(['/', '"', '\'', ' ']) && !found.iter().any(|it| it == url) {
            found.push(url.to_owned());
        }
        from = start + HOST.len();
    }
    found
}

/// The `client_id:"…"` a bundle configures its api calls with.
fn find_client_id(script: &str) -> Option<&str> {
    let mut from = 0;
    while let Some(at) = script[from..].find("client_id:\"") {
        let start = from + at + "client_id:\"".len();
        let id = script.get(start..start + 32)?;
        if valid_id(id) && script[start + 32..].starts_with('"') {
            return Some(id);
        }
        from = start;
    }
    None
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

/// Splits a `Set-Cookie` line into its name, value, and whether it deletes the cookie.
fn set_cookie(line: &str) -> Option<(&str, &str, bool)> {
    let mut parts = line.split(';');
    let (name, value) = parts.next()?.trim().split_once('=')?;
    let gone = parts.any(|attribute| {
        let attribute = attribute.trim().to_ascii_lowercase();
        attribute == "max-age=0" || attribute.starts_with("max-age=-")
    });
    Some((name.trim(), value.trim().trim_matches('"'), gone))
}

fn header(jar: &BTreeMap<String, String>, keep: impl Fn(&str) -> bool) -> String {
    jar.iter()
        .filter(|(name, _)| keep(name))
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expiry_past_what_the_clock_holds_reads_as_lasting() {
        let token = |exp: u64| {
            let claims = URL_SAFE_NO_PAD.encode(format!(r#"{{"exp":{exp}}}"#));
            format!("head.{claims}.signature")
        };
        assert_eq!(expiry(&token(u64::MAX)), None);
        assert_eq!(
            expiry(&token(1_700_000_000)),
            Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        );
    }
}
