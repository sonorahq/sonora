//! Keeps sign-ins out of the lists the phone writes. The cover addresses of a Subsonic or Plex
//! server carry what signs the listener in, so the history and the queue store them with those
//! values blank. The values themselves lie beside the account's sign-in and go with it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use music::credentials;
use spotify::SpotifyProvider;

use crate::{CoreError, Sonora};

const FILE: &str = "covers.json";
/// How long a picture on screen may take to arrive.
const PATIENCE: Duration = Duration::from_secs(60);

/// The query parameters that sign a cover's address, by the text that tells such an address.
const SIGNED: [(&str, &[&str]); 2] = [
    ("/rest/getCoverArt?", &["u", "t", "s"]),
    ("X-Plex-Token=", &["X-Plex-Token"]),
];

/// The values that sign one account's covers, by parameter.
type Signature = BTreeMap<String, String>;

pub(crate) struct Covers {
    known: Mutex<HashMap<String, Signature>>,
    /// The accounts that signed out. A list of theirs that is still being written teaches nothing.
    closed: Mutex<HashSet<String>>,
    /// Where an account's signature is kept. Without it nothing outlives this object.
    folder: Option<fn(&str) -> PathBuf>,
}

impl Covers {
    /// Keeps the signatures in the accounts' own folders.
    pub fn new() -> Self {
        Self {
            known: Mutex::default(),
            closed: Mutex::default(),
            folder: Some(credentials::dir),
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            known: Mutex::default(),
            closed: Mutex::default(),
            folder: None,
        }
    }

    /// `cover` of the account `slug` with its signature blank, which is kept for `signed`.
    pub fn bare(&self, slug: &str, cover: &str) -> String {
        let mut signature = Signature::new();
        let bare = rewrite(cover, |key, value| {
            if !value.is_empty() {
                signature.insert(key.to_owned(), value.to_owned());
            }
            Some(String::new())
        });
        if !signature.is_empty() {
            self.learn(slug, signature);
        }
        bare.unwrap_or_else(|| cover.to_owned())
    }

    /// `cover` as the server answers it, or nothing when it was stored blank and the signature is
    /// gone. An address that was never signed comes back as it is.
    pub fn signed(&self, slug: &str, cover: &str) -> Option<String> {
        if !SIGNED.iter().any(|(mark, _)| cover.contains(mark)) {
            return Some(cover.to_owned());
        }
        let mut known = self.held();
        let signature = known
            .entry(slug.to_owned())
            .or_insert_with(|| self.read(slug));
        rewrite(cover, |key, value| match value.is_empty() {
            true => signature.get(key).cloned(),
            false => Some(value.to_owned()),
        })
    }

    /// [`Self::signed`] for a list the phone kept. The first versions kept Spotify's covers at their
    /// smallest size, which comes back as the one lists show.
    pub fn restored(&self, slug: &str, cover: &str) -> Option<String> {
        SpotifyProvider::listed_at(cover).or_else(|| self.signed(slug, cover))
    }

    /// Forgets the signature of an account that signed out, and learns none for it until
    /// [`Self::open`] is called.
    pub fn forget(&self, slug: &str) {
        self.closed().insert(slug.to_owned());
        self.held().remove(slug);
        if let Some(folder) = self.folder {
            credentials::remove(&folder(slug).join(FILE));
        }
    }

    /// Learns signatures for `slug` again, which was signed in to.
    pub fn open(&self, slug: &str) {
        self.closed().remove(slug);
    }

    fn learn(&self, slug: &str, signature: Signature) {
        let mut known = self.held();
        if self.closed().contains(slug) {
            return;
        }
        let old = known
            .entry(slug.to_owned())
            .or_insert_with(|| self.read(slug));
        if *old == signature {
            return;
        }
        *old = signature;
        let Some(folder) = self.folder else { return };
        let written = serde_json::to_vec(old)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| credentials::write(&folder(slug).join(FILE), &bytes));
        if let Err(error) = written {
            log::warn!("covers: the signature of {slug} is not kept: {error:#}");
        }
    }

    fn read(&self, slug: &str) -> Signature {
        self.folder
            .and_then(|folder| std::fs::read(folder(slug).join(FILE)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn closed(&self) -> MutexGuard<'_, HashSet<String>> {
        self.closed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn held(&self) -> MutexGuard<'_, HashMap<String, Signature>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// `cover` without what signs the listener in, which is the same for every sign-in.
pub(crate) fn blank(cover: &str) -> String {
    rewrite(cover, |_, _| Some(String::new())).unwrap_or_else(|| cover.to_owned())
}

/// What a cache keeps the picture at `address` under, which is the address without what signs the
/// listener in. Any other address is its own key.
#[uniffi::export]
pub fn cover_key(address: String) -> String {
    blank(&address)
}

/// Whether the app may follow a redirect from the picture at `from` to `to`, which must not lead
/// into the listener's network.
#[uniffi::export]
pub fn picture_may_redirect(from: String, to: String) -> bool {
    music::picture::may_redirect(&from, &to)
}

#[uniffi::export]
impl Sonora {
    /// The picture at `address` as the server sent it, for the app to decode. It comes through the
    /// checks the desktop's pictures go through, which a system's own loader cannot make: the address
    /// a name resolves to, every redirect and how large the answer grows.
    pub async fn picture(&self, address: String) -> Result<Vec<u8>, CoreError> {
        self.run(async move { music::picture::get(&address, PATIENCE).await })
            .await
    }
}

/// `cover` with each signing parameter's value replaced in its place, since the providers compare
/// addresses as text. Nothing when `value` has none for one of them.
fn rewrite(cover: &str, mut value: impl FnMut(&str, &str) -> Option<String>) -> Option<String> {
    let Some((_, keys)) = SIGNED.iter().find(|(mark, _)| cover.contains(mark)) else {
        return Some(cover.to_owned());
    };
    let Some((path, query)) = cover.split_once('?') else {
        return Some(cover.to_owned());
    };
    let parts: Option<Vec<String>> = query
        .split('&')
        .map(|part| match part.split_once('=') {
            Some((key, old)) if keys.contains(&key) => Some(format!("{key}={}", value(key, old)?)),
            _ => Some(part.to_owned()),
        })
        .collect();
    Some(format!("{path}?{}", parts?.join("&")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUBSONIC: &str = "https://a.example/rest/getCoverArt?u=ada&t=tok&s=salt&v=1.16.1&c=sonora&f=json&id=al-1&size=300";
    const PLEX: &str =
        "https://b.example/photo/:/transcode?width=300&url=%2Flib&X-Plex-Token=secret";

    #[test]
    fn a_stored_cover_has_no_sign_in_and_gets_it_back() {
        let covers = Covers::in_memory();
        for (slug, cover, secrets) in [
            ("subsonic", SUBSONIC, vec!["ada", "tok", "salt"]),
            ("plex", PLEX, vec!["secret"]),
        ] {
            let bare = covers.bare(slug, cover);
            assert!(
                secrets.iter().all(|secret| !bare.contains(secret)),
                "{bare}"
            );
            assert_eq!(covers.bare(slug, &bare), bare);
            assert_eq!(covers.signed(slug, &bare).as_deref(), Some(cover));
            covers.forget(slug);
            assert_eq!(covers.signed(slug, &bare), None);
        }
    }

    #[test]
    fn a_list_written_after_the_sign_out_brings_no_sign_in_back() {
        let covers = Covers::in_memory();
        let bare = covers.bare("plex", PLEX);
        covers.forget("plex");
        assert_eq!(covers.bare("plex", PLEX), bare);
        assert_eq!(covers.signed("plex", &bare), None);
        covers.open("plex");
        covers.bare("plex", PLEX);
        assert_eq!(covers.signed("plex", &bare).as_deref(), Some(PLEX));
    }

    #[test]
    fn a_cache_key_is_the_same_for_every_sign_in_and_names_none() {
        let again = SUBSONIC
            .replace("t=tok", "t=other")
            .replace("s=salt", "s=pepper");
        assert_eq!(cover_key(SUBSONIC.into()), cover_key(again));
        for (cover, secret) in [
            (SUBSONIC, "tok"),
            (SUBSONIC, "salt"),
            (SUBSONIC, "ada"),
            (PLEX, "secret"),
        ] {
            assert!(!cover_key(cover.into()).contains(secret));
        }
        assert_ne!(
            cover_key(SUBSONIC.into()),
            cover_key(SUBSONIC.replace("al-1", "al-2"))
        );
        assert_eq!(
            cover_key("https://i.ytimg.com/vi/x/hq.jpg?s=1".into()),
            "https://i.ytimg.com/vi/x/hq.jpg?s=1"
        );
    }

    #[test]
    fn a_public_cover_stays_as_it_is() {
        let covers = Covers::in_memory();
        let cover = "https://i.ytimg.com/vi/x/hq.jpg?s=1&t=2";
        assert_eq!(covers.bare("youtube", cover), cover);
        assert_eq!(covers.signed("youtube", cover).as_deref(), Some(cover));
    }

    #[test]
    fn a_tiny_cover_an_older_version_kept_comes_back_at_the_size_of_a_list() {
        let covers = Covers::in_memory();
        let at = |code: &str| {
            format!(
                "https://image-cdn-fa.spotifycdn.com/image/ab67616d0000{code}0123456789abcdef01234567"
            )
        };
        assert_eq!(covers.restored("spotify", &at("4851")), Some(at("1e02")));
        assert_eq!(covers.restored("spotify", &at("b273")), Some(at("b273")));
        let bare = covers.bare("plex", PLEX);
        assert_eq!(covers.restored("plex", &bare).as_deref(), Some(PLEX));
    }
}
