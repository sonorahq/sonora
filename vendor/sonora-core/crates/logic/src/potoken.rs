//! The page that mints YouTube's proof-of-origin tokens and how its answers are read. A client opens
//! [`PAGE`] in a browser engine of its own, runs [`SCRIPT`] there and reads each token out of the
//! [`COOKIE`] the script leaves it in.

use std::time::Duration;

/// Mints a token for the binding in the page's address and for every later ask.
pub const SCRIPT: &str = include_str!("potoken.js");

/// Where the minting page is loaded from: the embed player of the first video on YouTube, which
/// is never taken down. The first binding rides in the query string because the page has nothing
/// else to read it from before it loads.
pub const PAGE: &str = "https://www.youtube.com/embed/jNQXAC9IVRw";
/// The host the page has to be on before its cookies are read.
pub const LANDING: &str = "www.youtube.com";
/// The domain the answers are read from.
pub const DOMAIN: &str = "youtube.com";
/// The cookie the page leaves its answers in.
pub const COOKIE: &str = "SONORA_POT";
/// What the page prefixes a failure with. A token is base64url and never starts with one.
pub const FAILED: char = '!';
/// What ends the escaped binding at the start of an answer.
const SEPARATOR: char = ':';
/// How long a fresh page gets to attest and mint before it is given up on. Google's round trip
/// takes a second or two; a page still quiet after this is not going to answer.
pub const PATIENCE: Duration = Duration::from_secs(45);
/// How long an attested page gets to answer one more ask.
pub const ANSWER: Duration = Duration::from_secs(10);
/// How long a page stays open after its last answer, for a skip or two that ask again at once.
pub const LINGER: Duration = Duration::from_secs(20);

/// The page's answer for `binding` out of a `Cookie` header value, or none while the cookie still
/// holds the answer to an earlier ask.
pub fn reply<'a>(header: &'a str, binding: &str) -> Option<&'a str> {
    let prefix = format!("{}{SEPARATOR}", music::escape::component(binding));
    header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, _)| *key == COOKIE)
        .and_then(|(_, value)| value.strip_prefix(prefix.as_str()))
}
