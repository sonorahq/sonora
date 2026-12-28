//! The core's half of minting YouTube's proof-of-origin token.
//!
//! YouTube refuses some streams without a token only a real browser engine can produce. The
//! YouTube client files what it needs in `music::potoken`. The app keeps a hidden web view on the
//! page `logic::potoken` names, running its script, and reports the page's cookies back.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use logic::potoken::{COOKIE, FAILED, PAGE, SCRIPT, reply};
use music::potoken;

use crate::Sonora;

/// What the minting client answers while it is still attesting.
const NOT_READY: &str = "SDF:notready";

/// How long after a token landed a failed load still counts as having missed it.
const RECENT: Duration = Duration::from_secs(60);
/// How long a failed track waits for the mint under way before it goes again regardless.
const LONGEST_WAIT: Duration = Duration::from_secs(50);

/// Where the app's minting stands, for the player to time a second try by.
struct Minting {
    /// Whether the app took an ask and has not reported how it ended.
    busy: bool,
    minted_at: Option<Instant>,
}

static MINTING: Mutex<Minting> = Mutex::new(Minting {
    busy: false,
    minted_at: None,
});

fn minting() -> std::sync::MutexGuard<'static, Minting> {
    MINTING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether a load that just failed may have failed for want of a token: one is being minted, or
/// one landed so recently that the load had started without it.
pub(crate) fn unsettled() -> bool {
    let minting = minting();
    minting.busy || minting.minted_at.is_some_and(|at| at.elapsed() < RECENT)
}

/// Has every load that fails from now on count as one that missed its token.
#[cfg(test)]
pub(crate) fn unsettle() {
    minting().minted_at = Some(Instant::now());
}

/// Waits for the mint under way to end either way, and not past [`LONGEST_WAIT`].
pub(crate) async fn settled() {
    let started = Instant::now();
    while minting().busy && started.elapsed() < LONGEST_WAIT {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// One token the YouTube client waits for.
#[derive(Clone, Debug, uniffi::Record)]
pub struct MintAsk {
    /// What the token is bound to, a session or a single track.
    pub binding: String,
    /// The page a fresh web view opens to mint it.
    pub url: String,
    /// What an open page runs to mint it.
    pub call: String,
    /// What the page runs to try once more after it answered that it is not ready.
    pub again: String,
}

/// What a look at the minting page's cookies found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum MintAnswer {
    /// The page has not answered this ask yet.
    Waiting,
    /// The token was filed and the page can take the next ask.
    Minted,
    /// The page's minting client is still attesting the browser. Asking again may work.
    NotReady,
    /// The page could not mint. It should be closed.
    Failed,
}

#[uniffi::export]
impl Sonora {
    /// Returns once the YouTube client asked for a token nobody took yet.
    pub async fn mint_asked(&self) {
        potoken::asked().await;
    }

    /// Takes the ask the client is waiting on. One ask leads to one attempt.
    pub fn mint_wanted(&self) -> Option<MintAsk> {
        let binding = potoken::wanted()?;
        let quoted = format!("{binding:?}");
        minting().busy = true;
        Some(MintAsk {
            url: format!("{PAGE}?binding={}", music::escape::component(&binding)),
            call: format!("window.sonoraPoToken && window.sonoraPoToken({quoted})"),
            again: format!(
                "document.cookie = '{COOKIE}=; path=/; max-age=0'; window.sonoraPoToken && window.sonoraPoToken({quoted})"
            ),
            binding,
        })
    }

    /// The script the minting page runs before its own, on every page it loads.
    pub fn mint_script(&self) -> String {
        SCRIPT.to_owned()
    }

    /// Reads the page's `Cookie` header for the answer to `binding` and files a token it finds.
    pub fn mint_answer(&self, binding: String, cookies: String) -> MintAnswer {
        match reply(&cookies, &binding) {
            None => MintAnswer::Waiting,
            Some(answer) => match answer.strip_prefix(FAILED) {
                Some(why) if why.contains(NOT_READY) => MintAnswer::NotReady,
                Some(why) => {
                    log::warn!("potoken: the page could not mint a token: {why}");
                    MintAnswer::Failed
                }
                None => {
                    log::info!("potoken: minted a token");
                    potoken::give(&binding, answer.to_owned());
                    potoken::set_warm(true);
                    let mut minting = minting();
                    minting.busy = false;
                    minting.minted_at = Some(Instant::now());
                    MintAnswer::Minted
                }
            },
        }
    }

    /// Records that the page was closed, and whether that was because a mint failed. A failure
    /// holds the next attempt off for a while.
    pub fn mint_closed(&self, failed: bool, why: Option<String>) {
        potoken::set_warm(false);
        minting().busy = false;
        if failed {
            log::warn!(
                "potoken: no token: {}",
                why.as_deref().unwrap_or("the page failed")
            );
            potoken::failed();
        }
    }
}
