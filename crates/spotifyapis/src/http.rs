//! Shared HTTP clients and protobuf requests.

use std::future::Future;
use std::io::Read as _;
use std::time::Duration;

use anyhow::{Context as _, Result};
use bytes::Bytes;
use flate2::read::MultiGzDecoder;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, Url, header};
use serde::Deserialize;
use tokio::sync::OnceCell;

use crate::Session;

const DISCOVERY: &str =
    "https://apresolve.spotify.com/v2?type=accesspoint&type=dealer&type=spclient";
pub(crate) const PROTOBUF: &str = "application/x-protobuf";
const API_TIMEOUT: Duration = Duration::from_secs(20);
// Catalogue reads can batch hundreds of entities and several extensions per entity.
const MAX_API_BODY: usize = 32 * 1024 * 1024;
const MAX_DECODED_BODY: usize = 128 * 1024 * 1024;
/// A gzip body this size or larger is inflated on the blocking pool. Inflating takes about 3 ms
/// per decoded MiB, which would otherwise stall one of the runtime's four workers, and every
/// task queued behind it, for as long.
const INLINE_GZIP: usize = 16 * 1024;
/// How far a smaller body may inflate on the calling task before it moves to the blocking pool,
/// since deflate can grow a few KiB into many MiB.
const INLINE_DECODED: u64 = 64 * 1024;

/// Shares HTTPS connections for Spotify Accounts and the regional API.
static HTTP: OnceCell<Client> = OnceCell::const_new();

/// Spotify's regional HTTPS and Dealer hosts, ordered by the discovery service.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct Endpoints {
    pub(crate) accesspoint: Vec<String>,
    pub(crate) spclient: ApiHosts,
    pub(crate) dealer: Vec<String>,
}

/// Discovery v2 lists regional and global API hosts separately.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct ApiHosts {
    pub(crate) regional: Vec<String>,
    pub(crate) global: Vec<String>,
}

pub(crate) async fn discover() -> Result<Endpoints> {
    Ok(request(|client| client.get(DISCOVERY))
        .await?
        .error_for_status()?
        .json()
        .await?)
}

/// Accepts Spotify hosts from discovery before sending any account bearer to them.
pub(crate) fn regional_url(scheme: &str, address: &str) -> Option<Url> {
    let url = Url::parse(&format!("{scheme}://{address}")).ok()?;
    let host = url.host_str()?;
    (host.ends_with(".spotify.com")
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

/// Calls a read-only protobuf RPC, which may be retried on a transient failure.
pub(crate) async fn read_rpc<T: prost::Message + Default>(
    session: &Session,
    path: &str,
    request: &impl prost::Message,
) -> Result<T> {
    let body = read_proto(session, path, PROTOBUF, request).await?;
    decode(path, body)
}

/// Reads a protobuf body for callers that need custom decoding.
pub(crate) async fn read_proto(
    session: &Session,
    path: &str,
    mime: &'static str,
    message: &impl prost::Message,
) -> Result<Bytes> {
    read(
        session,
        Method::POST,
        path,
        protobuf_post_headers(mime, header::HeaderMap::new()),
        message.encode_to_vec().into(),
    )
    .await
}

/// Posts an encoded protobuf message with the route’s media type and extra headers.
pub(crate) async fn post_proto(
    session: &Session,
    path: &str,
    mime: &'static str,
    headers: header::HeaderMap,
    message: &impl prost::Message,
) -> Result<Bytes> {
    send(
        session,
        Method::POST,
        path,
        protobuf_post_headers(mime, headers),
        message.encode_to_vec().into(),
    )
    .await
}

/// Reads a protobuf response with any endpoint-specific headers supplied by the caller.
pub(crate) async fn get<T: prost::Message + Default>(
    session: &Session,
    path: &str,
    headers: header::HeaderMap,
) -> Result<T> {
    let body = read(session, Method::GET, path, headers, Bytes::new()).await?;
    decode(path, body)
}

fn protobuf_post_headers(mime: &'static str, mut headers: header::HeaderMap) -> header::HeaderMap {
    headers.extend(proto_headers(mime));
    headers.insert(header::CONTENT_TYPE, header::HeaderValue::from_static(mime));
    headers
}

/// Tries distinct discovery hosts in regional-first order. A sole host gets one retry.
async fn read_hosts<'a, T, F: Future<Output = Result<T>>>(
    hosts: &'a [Url],
    mut read: impl FnMut(&'a Url) -> F,
) -> Result<T> {
    let (first, rest) = hosts
        .split_first()
        .context("Spotify discovery returned no API host")?;
    let mut result = read(first).await;
    for host in rest.iter().chain(rest.is_empty().then_some(first)) {
        if !result.as_ref().is_err_and(transient) {
            break;
        }
        result = read(host).await;
    }
    result
}

fn retryable(error: &reqwest::Error) -> bool {
    match error.status() {
        Some(status) => matches!(
            status,
            StatusCode::REQUEST_TIMEOUT
                | StatusCode::INTERNAL_SERVER_ERROR
                | StatusCode::BAD_GATEWAY
                | StatusCode::SERVICE_UNAVAILABLE
                | StatusCode::GATEWAY_TIMEOUT
        ),
        None => error.is_timeout() || error.is_request() || error.is_body(),
    }
}

fn decode<T: prost::Message + Default>(path: &str, body: Bytes) -> Result<T> {
    T::decode(body).with_context(|| format!("cannot decode Spotify response from {path}"))
}

/// Requests a protobuf response using the route's supported media type.
pub(crate) fn proto_headers(mime: &'static str) -> header::HeaderMap {
    header::HeaderMap::from_iter([(header::ACCEPT, header::HeaderValue::from_static(mime))])
}

/// Sends a bearer-authenticated request to the regional Spotify API.
pub(crate) async fn send(
    session: &Session,
    method: Method,
    path: &str,
    headers: header::HeaderMap,
    body: Bytes,
) -> Result<Bytes> {
    let (hosts, token) = tokio::try_join!(session.api_urls(), session.access_token())?;
    send_to(&hosts[0], method, path, &token, headers, body).await
}

async fn read(
    session: &Session,
    method: Method,
    path: &str,
    headers: header::HeaderMap,
    body: Bytes,
) -> Result<Bytes> {
    let (hosts, token) = tokio::try_join!(session.api_urls(), session.access_token())?;
    read_hosts(hosts, |base| {
        send_to(
            base,
            method.clone(),
            path,
            &token,
            headers.clone(),
            body.clone(),
        )
    })
    .await
}

async fn send_to(
    base: &Url,
    method: Method,
    path: &str,
    token: &str,
    headers: header::HeaderMap,
    body: Bytes,
) -> Result<Bytes> {
    let url = base.join(path)?;
    anyhow::ensure!(url.origin() == base.origin(), "invalid Spotify API path");
    request_at(method, url, token, headers, body).await
}

pub fn status(error: &anyhow::Error) -> Option<StatusCode> {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
}

/// Whether an HTTP failure is likely to clear on retry. Callers handle throttling separately.
pub fn transient(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .is_some_and(retryable)
}

/// Posts to a code-defined API endpoint on a dedicated Spotify host.
pub(crate) async fn post_service(
    session: &Session,
    endpoint: &'static str,
    headers: header::HeaderMap,
    body: Bytes,
) -> Result<Bytes> {
    let url = Url::parse(endpoint)?;
    anyhow::ensure!(
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|host| host.ends_with(".spotify.com"))
            && url.username().is_empty()
            && url.password().is_none(),
        "invalid dedicated Spotify API endpoint"
    );
    let token = session.access_token().await?;
    request_at(Method::POST, url, &token, headers, body).await
}

async fn request_at(
    method: Method,
    url: Url,
    token: &str,
    headers: header::HeaderMap,
    body: Bytes,
) -> Result<Bytes> {
    let metadata =
        method == Method::POST && url.path() == crate::proto::extended_metadata::ENDPOINT;
    let build = |client: &Client| {
        client
            .request(method.clone(), url.clone())
            .bearer_auth(token)
            .headers(headers.clone())
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(body.clone())
    };
    let response = request(&build).await?;
    let retry_body = metadata && response.version() == reqwest::Version::HTTP_2;
    match response_bytes(response).await {
        Err(error)
            if retry_body
                && error
                    .chain()
                    .any(|cause| cause.to_string().contains("too_many_data_frames")) =>
        {
            // Repeating the same metadata read on HTTP/2 can hit the same frame budget.
            static HTTP1: OnceCell<Client> = OnceCell::const_new();
            let client = HTTP1
                .get_or_try_init(|| async { api_client().http1_only().build() })
                .await?;
            response_bytes(build(client).send().await?).await
        }
        result => result,
    }
}

async fn response_bytes(response: Response) -> Result<Bytes> {
    let mut response = response.error_for_status()?;
    anyhow::ensure!(
        response.status().is_success(),
        "Spotify returned {}",
        response.status()
    );
    let gzip = response
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"gzip"));
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= MAX_API_BODY as u64),
        "Spotify API response exceeds {MAX_API_BODY} bytes"
    );
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= MAX_API_BODY - body.len(),
            "Spotify API response exceeds {MAX_API_BODY} bytes"
        );
        body.extend_from_slice(&chunk);
    }
    if gzip {
        let decoded = gunzip(body, MAX_DECODED_BODY as u64).await?;
        anyhow::ensure!(
            decoded.len() <= MAX_DECODED_BODY,
            "Decoded Spotify API response exceeds {MAX_DECODED_BODY} bytes"
        );
        return Ok(decoded.into());
    }
    Ok(body.into())
}

/// Inflates a gzip body, reading at most one byte past `limit` so the caller can refuse a body
/// that decodes too large without holding all of it. A body that stays small is inflated in
/// place and any other on the blocking pool.
pub(crate) async fn gunzip(body: Vec<u8>, limit: u64) -> Result<Vec<u8>> {
    if body.len() < INLINE_GZIP
        && let Some(decoded) = inflate_small(&body, limit)?
    {
        return Ok(decoded);
    }
    tokio::task::spawn_blocking(move || inflate(&body, limit))
        .await
        .context("cannot inflate the spotify response")?
}

/// `body` inflated up to one byte past `limit`.
fn inflate(body: &[u8], limit: u64) -> Result<Vec<u8>> {
    let mut decoded = Vec::new();
    MultiGzDecoder::new(body)
        .take(limit.saturating_add(1))
        .read_to_end(&mut decoded)?;
    Ok(decoded)
}

/// `body` inflated as [`inflate`] would, or `None` once it grows past [`INLINE_DECODED`] and
/// has to start over on the blocking pool.
fn inflate_small(body: &[u8], limit: u64) -> Result<Option<Vec<u8>>> {
    let decoded = inflate(body, limit.min(INLINE_DECODED))?;
    Ok((limit <= INLINE_DECODED || decoded.len() as u64 <= INLINE_DECODED).then_some(decoded))
}

fn api_client() -> reqwest::ClientBuilder {
    Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(API_TIMEOUT)
        .timeout(API_TIMEOUT)
}

/// Builds and sends a request using the shared Spotify client.
pub(crate) async fn request(
    build: impl FnOnce(&Client) -> RequestBuilder,
) -> reqwest::Result<Response> {
    initialize_tls();
    let client = HTTP
        .get_or_try_init(|| async { api_client().build() })
        .await?;
    build(client).send().await
}

/// Whether Spotify's discovery service is reachable without account credentials.
pub async fn reachable() -> bool {
    discover().await.is_ok()
}

/// Shared client for signed CDN requests, with shorter stall timeouts than the API.
pub fn media_client() -> Result<&'static Client> {
    static MEDIA: std::sync::OnceLock<std::result::Result<Client, reqwest::Error>> =
        std::sync::OnceLock::new();
    initialize_tls();
    MEDIA
        .get_or_init(|| {
            Client::builder()
                .https_only(true)
                .connect_timeout(Duration::from_secs(5))
                .read_timeout(Duration::from_secs(8))
                .build()
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("cannot build the Spotify media client: {error}"))
}

fn initialize_tls() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn a_small_body_that_inflates_far_is_not_inflated_in_place() {
        let zeros = vec![0; 8 * 1024 * 1024];
        let body = gzip(&zeros);
        assert!(body.len() < INLINE_GZIP, "{} bytes", body.len());
        assert!(
            inflate_small(&body, MAX_DECODED_BODY as u64)
                .unwrap()
                .is_none()
        );

        let message = br#"{"type":"message","payloads":["hello"]}"#.repeat(40);
        let small = inflate_small(&gzip(&message), MAX_DECODED_BODY as u64).unwrap();
        assert_eq!(small.as_deref(), Some(&message[..]));
    }

    #[tokio::test]
    async fn every_body_inflates_whole_or_one_byte_past_its_limit() {
        let zeros = vec![0; 8 * 1024 * 1024];
        assert_eq!(
            gunzip(gzip(&zeros), MAX_DECODED_BODY as u64).await.unwrap(),
            zeros
        );
        assert_eq!(gunzip(gzip(&zeros), 1000).await.unwrap().len(), 1001);
        let big = gunzip(gzip(&zeros), INLINE_DECODED + 10).await.unwrap();
        assert_eq!(big.len() as u64, INLINE_DECODED + 11);
    }
}
