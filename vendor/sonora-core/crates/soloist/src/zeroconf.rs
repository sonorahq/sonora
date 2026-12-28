//! Signs a Soloist in pairing mode in as Sonora's own account, through the local ZeroConf
//! endpoint a Spotify app calls when someone picks the device from its list.

use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use music::connect::Pairing;
use prost::Message as _;
use serde::Deserialize;

/// The ZeroConf protocol version Spotify's apps send.
const VERSION: &str = "2.10.0";

/// The token type that carries an [`AuthToken`] in the clear rather than an encrypted blob.
const AUTH_TOKEN: &str = "auth_token";

/// The status ZeroConf answers with once the device has taken the sign-in.
const OK: i64 = 101;

/// Deadline for each request to the local endpoint.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Issues the pairing code from the account Sonora is signed into.
pub type Signer = Box<dyn FnOnce(Pairing) -> BoxFuture<'static, Result<String>> + Send>;

/// The part of the device's `getInfo` answer that pairing reads.
#[derive(Deserialize)]
struct Info {
    #[serde(rename = "authInfo", default)]
    auth_info: String,
}

/// The device's answer to `addUser`.
#[derive(Deserialize)]
struct Added {
    status: i64,
    #[serde(rename = "statusString", default)]
    said: String,
}

/// What the device wants a code for, base64 encoded in `getInfo`.
#[derive(Clone, PartialEq, prost::Message)]
struct AuthInfo {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    client_id: String,
    #[prost(message, optional, tag = "3")]
    info: Option<Kind>,
}

/// The kind of code the device can redeem.
#[derive(Clone, PartialEq, prost::Message)]
struct Kind {
    #[prost(message, optional, tag = "1")]
    dpop_bound: Option<DpopBoundAuthCodeInfo>,
}

/// A code bound to the device's DPoP key and PKCE verifier.
#[derive(Clone, PartialEq, prost::Message)]
struct DpopBoundAuthCodeInfo {
    #[prost(string, tag = "1")]
    jkt: String,
    #[prost(string, tag = "2")]
    pkce_code_challenge: String,
}

/// The code handed back for the request named by `auth_info_id`.
#[derive(Clone, PartialEq, prost::Message)]
struct AuthToken {
    #[prost(string, tag = "1")]
    auth_info_id: String,
    #[prost(message, optional, tag = "10")]
    dpop_bound: Option<DpopBoundAuthCode>,
}

#[derive(Clone, PartialEq, prost::Message)]
struct DpopBoundAuthCode {
    #[prost(string, tag = "1")]
    value: String,
}

/// Asks the device listening on `port` what code it needs, has `signer` issue one for
/// `username` and hands it over. The device signs in before it answers, so `Ok` means it holds
/// a session. It still writes the sign-in to its store afterwards.
pub(super) async fn offer(port: u16, username: &str, signer: Signer) -> Result<()> {
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(TIMEOUT)
        .build()?;
    let url = format!("http://127.0.0.1:{port}/zc");
    let info: Info = http
        .get(&url)
        .query(&[("action", "getInfo"), ("version", VERSION)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("cannot read what the device asks for")?;
    ensure!(!info.auth_info.is_empty(), "the device asks for no code");
    let asked = AuthInfo::decode(STANDARD.decode(&info.auth_info)?.as_slice())?;
    let bound = asked
        .info
        .and_then(|kind| kind.dpop_bound)
        .context("the device asks for a kind of code Sonora cannot issue")?;
    let code = signer(Pairing {
        client_id: asked.client_id,
        challenge: bound.pkce_code_challenge,
        jkt: bound.jkt,
    })
    .await
    .context("cannot issue a pairing code")?;
    let token = AuthToken {
        auth_info_id: asked.id,
        dpop_bound: Some(DpopBoundAuthCode { value: code }),
    };
    let blob = STANDARD.encode(token.encode_to_vec());
    let added: Added = http
        .post(&url)
        .form(&[
            ("action", "addUser"),
            ("userName", username),
            ("blob", blob.as_str()),
            ("tokenType", AUTH_TOKEN),
            ("version", VERSION),
        ])
        .send()
        .await?
        .json()
        .await
        .context("cannot read the device's answer")?;
    ensure!(
        added.status == OK,
        "the device turned the sign-in down: {} {}",
        added.status,
        added.said
    );
    Ok(())
}
