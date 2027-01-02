//! Short-lived signed links to a stream, so a browser's `<audio>` element can play without
//! carrying the server's access token in a header it cannot send.
//!
//! A token is `base64url(relative path "\n" expiry).base64url(hmac-sha256)`. The secret lives in
//! the server process only; restarting it invalidates every link, and the client asks for fresh
//! ones from the API.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::hmac;

/// What verifying a token found.
#[derive(Debug, PartialEq, Eq)]
pub enum Verified {
    /// A link for `rel`, good through `expires` (Unix seconds, inclusive).
    Valid { rel: String, expires: u64 },
    /// Bad signature, malformed, or past its expiry.
    Invalid,
}

/// Signs a link to `rel` that stops working after `expires` Unix seconds.
pub fn sign(secret: &[u8], rel: &str, expires: u64) -> String {
    let payload = format!("{rel}\n{expires}");
    let encoded = URL_SAFE_NO_PAD.encode(payload);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let tag = hmac::sign(&key, encoded.as_bytes());
    format!("{encoded}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
}

/// Checks `token` against `secret` at `now` Unix seconds.
pub fn verify(secret: &[u8], token: &str, now: u64) -> Verified {
    let Some((encoded, tag)) = token.split_once('.') else {
        return Verified::Invalid;
    };
    let Ok(tag) = URL_SAFE_NO_PAD.decode(tag) else {
        return Verified::Invalid;
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    if hmac::verify(&key, encoded.as_bytes(), &tag).is_err() {
        return Verified::Invalid;
    }
    let Ok(payload) = URL_SAFE_NO_PAD.decode(encoded) else {
        return Verified::Invalid;
    };
    let Ok(payload) = String::from_utf8(payload) else {
        return Verified::Invalid;
    };
    let Some((rel, expires)) = payload.rsplit_once('\n') else {
        return Verified::Invalid;
    };
    let Ok(expires) = expires.parse::<u64>() else {
        return Verified::Invalid;
    };
    if now > expires {
        return Verified::Invalid;
    }
    Verified::Valid {
        rel: rel.to_owned(),
        expires,
    }
}

#[cfg(test)]
mod tests {
    use super::{Verified, sign, verify};

    const SECRET: &[u8] = b"a secret only the server holds";

    #[test]
    fn round_trip() {
        let token = sign(SECRET, "albums/one/song.mp3", 1_000);
        assert_eq!(
            verify(SECRET, &token, 999),
            Verified::Valid {
                rel: "albums/one/song.mp3".to_owned(),
                expires: 1_000
            }
        );
        assert_eq!(
            verify(SECRET, &token, 1_000),
            Verified::Valid {
                rel: "albums/one/song.mp3".to_owned(),
                expires: 1_000
            }
        );
    }

    #[test]
    fn expired_tampered_and_malformed_fail() {
        let token = sign(SECRET, "song.mp3", 1_000);
        assert_eq!(verify(SECRET, &token, 1_001), Verified::Invalid);
        assert_eq!(verify(b"other secret", &token, 500), Verified::Invalid);
        let (payload, tag) = token.split_once('.').unwrap();
        let tampered = format!("{payload}.{}", &tag[..tag.len() - 1]);
        assert_eq!(verify(SECRET, &tampered, 500), Verified::Invalid);
        assert_eq!(verify(SECRET, "no-dot", 500), Verified::Invalid);
        assert_eq!(verify(SECRET, ".", 500), Verified::Invalid);
        let other = sign(SECRET, "other.mp3", 1_000);
        assert_eq!(
            verify(SECRET, &other, 500),
            Verified::Valid {
                rel: "other.mp3".to_owned(),
                expires: 1_000
            }
        );
    }
}
