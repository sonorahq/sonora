//! The Widevine license round trip of a protected SoundCloud stream.
//!
//! The web player hands its CDM's challenge to `/playback/widevine` on the license host as it
//! is, a POST of `application/octet-stream` with the `licenseAuthToken` resolving the stream
//! gave as the `license_token` query parameter, and hands the answer back to the CDM as it is.
//! The token is the whole of the authorization: no cookie and no `Authorization` header.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use music::UnverifiedHost;
use reqwest::header::{CONTENT_TYPE, ORIGIN, REFERER};
use reqwest::{StatusCode, Url};
use widevine::Cdm;

/// Where the web player asks for a Widevine license.
const LICENSE: &str = "https://license.media-streaming.soundcloud.cloud/playback/widevine";

/// The origin the web player calls from.
const SITE: &str = "https://soundcloud.com";

/// Whether SoundCloud turns down Sonora's Widevine on this system. It wants the app around the
/// module verified on Windows and macOS, while Linux has no such verification.
pub(crate) const REFUSED: bool = cfg!(any(windows, target_os = "macos"));

/// How long the license server may take to answer.
const PATIENCE: Duration = Duration::from_secs(20);

/// The most bytes a license may hold. One is a few kilobytes; this only bounds what a wrong
/// answer can cost.
const CEILING: usize = 1024 * 1024;

/// Opens the CDM and licenses the stream whose `pssh` box is `pssh`, with the `token` resolving
/// it gave. The CDM that comes back holds the keys.
///
/// The exchange is held under [`widevine::licensing`] from the challenge to the license, since
/// the CDM can only be part way through one at a time and the next track licenses while this
/// one plays.
pub(crate) async fn license(http: &reqwest::Client, pssh: &[u8], token: &str) -> Result<Cdm> {
    // Nobody is asked to download a module where it would not help, so a missing one there means
    // the same as a refusal.
    if REFUSED && !widevine::available() {
        return Err(UnverifiedHost.into());
    }
    widevine::require()?;
    let init = pssh.to_vec();
    let licensing = widevine::licensing().await;
    // The lease is held across the license request, so the challenge and its license reach the
    // same CDM host.
    let (cdm, challenge) = tokio::task::spawn_blocking(move || -> Result<(Cdm, Vec<u8>)> {
        let cdm = Cdm::open()?;
        let challenge = cdm.challenge(&init)?;
        Ok((cdm, challenge))
    })
    .await
    .context("the widevine challenge task failed")??;

    log::info!("soundcloud: requesting a license");
    let license = exchange(http, challenge, token).await?;
    let cdm = tokio::task::spawn_blocking(move || -> Result<Cdm> {
        cdm.accept(&license)?;
        Ok(cdm)
    })
    .await
    .context("the widevine license task failed")??;
    drop(licensing);
    log::info!("soundcloud: license accepted");
    Ok(cdm)
}

/// Sends the challenge and reads the license back. Nothing about either is logged: the license
/// is the wrapped content key, and the url carries the token.
async fn exchange(http: &reqwest::Client, challenge: Vec<u8>, token: &str) -> Result<Vec<u8>> {
    let url = Url::parse_with_params(LICENSE, &[("license_token", token)])
        .context("cannot build the license url")?;
    let mut response = http
        .post(url)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(ORIGIN, SITE)
        .header(REFERER, format!("{SITE}/"))
        .body(challenge)
        .timeout(PATIENCE)
        .send()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot reach soundcloud's license server")?;
    let status = response.status();
    // A bad token is a 401, so a 403 turns down the challenge itself.
    if REFUSED && status == StatusCode::FORBIDDEN {
        return Err(UnverifiedHost.into());
    }
    if !status.is_success() {
        bail!("soundcloud's license server answered {status}");
    }
    let mut license = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)
        .context("cannot read the license")?
    {
        if license.len() + chunk.len() > CEILING {
            bail!("the license is implausibly long");
        }
        license.extend_from_slice(&chunk);
    }
    if license.is_empty() {
        bail!("soundcloud's license server answered with no license");
    }
    Ok(license)
}
