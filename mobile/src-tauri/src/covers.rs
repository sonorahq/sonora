//! Serves pictures to the page through the core, which checks where an address leads and how large the
//! answer grows. It also makes every cover readable to the page, which samples their colours.

use tauri::http::header::{ACCESS_CONTROL_ALLOW_ORIGIN, CACHE_CONTROL, CONTENT_TYPE};
use tauri::http::{Request, Response, StatusCode};
use tauri::{Manager as _, Runtime, UriSchemeContext, UriSchemeResponder};

use crate::Core;

/// How long the page keeps a picture. An address names one picture for good.
const KEEP: &str = "private, max-age=2592000, immutable";

/// Answers `cover://localhost/<escaped address>`.
pub(crate) fn answer<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle().clone();
    let address = unescape(request.uri().path().trim_start_matches('/'));
    tauri::async_runtime::spawn(async move {
        let picture = match app.try_state::<Core>().map(|core| core.0.clone()) {
            Some(core) => picture(&core, address).await,
            None => None,
        };
        let response = match picture {
            Some(bytes) => Response::builder()
                .header(CONTENT_TYPE, kind(&bytes))
                .header(CACHE_CONTROL, KEEP)
                .body(bytes),
            None => Response::builder()
                .status(StatusCode::NOT_FOUND)
                .body(Vec::new()),
        };
        if let Ok(mut response) = response {
            response
                .headers_mut()
                .insert(ACCESS_CONTROL_ALLOW_ORIGIN, "*".parse().expect("is ascii"));
            responder.respond(response);
        }
    });
}

/// The picture at `address`, from the downloads when it is there, so covers show without a network.
pub(crate) async fn picture(core: &sonora_core::Sonora, address: String) -> Option<Vec<u8>> {
    if let Some(file) = core.offline_cover(address.clone())
        && let Ok(bytes) = std::fs::read(file.trim_start_matches("file://"))
    {
        return Some(bytes);
    }
    let plain = unsigned(&address);
    match (core.picture(address).await, plain) {
        (Ok(bytes), _) => Some(bytes),
        (Err(_), Some(plain)) => core.picture(plain).await.ok(),
        (Err(_), None) => None,
    }
}

/// The address of a YouTube picture without its signature. Google signs some for the one size they
/// were listed at, so the larger copy the core asks for is refused, while an unsigned one comes at
/// any size.
fn unsigned(address: &str) -> Option<String> {
    let (base, options) = address.rsplit_once('=')?;
    if !base.contains(".googleusercontent.com/") {
        return None;
    }
    let (kept, signed): (Vec<_>, Vec<_>) = options
        .split('-')
        .partition(|option| !option.starts_with("dc"));
    (!signed.is_empty()).then(|| format!("{base}={}", kept.join("-")))
}

/// What a picture is by its first bytes, as servers often name the wrong kind.
fn kind(bytes: &[u8]) -> &'static str {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        _ => "image/jpeg",
    }
}

/// Undoes `encodeURIComponent`. A broken escape stays as it was written.
fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| text.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signature_is_left_out_of_a_picture() {
        let at = |options: &str| {
            unsigned(&format!(
                "https://yt3.googleusercontent.com/a-dcb={options}"
            ))
        };
        assert_eq!(
            at("w1200-h1200-p-l90-rj-dcEaIS").as_deref(),
            Some("https://yt3.googleusercontent.com/a-dcb=w1200-h1200-p-l90-rj")
        );
        assert_eq!(at("w1200-h1200-l90-rj"), None);
        assert_eq!(unsigned("https://server.example/a=w1-dcX"), None);
    }

    #[test]
    fn an_address_survives_the_trip_through_the_page() {
        assert_eq!(
            unescape("https%3A%2F%2Fa.b%2Fc%3Fx%3D1%26y%3D%C3%A9"),
            "https://a.b/c?x=1&y=é"
        );
        assert_eq!(unescape("100%"), "100%");
        assert_eq!(unescape("%zz%é"), "%zz%é");
    }
}
