//! The core's half of passing an anti-bot check. A service that doubts the app answers a call with
//! a page only a person can get past, and the provider files that page in `music::challenge`. The
//! app shows it to the listener and reports the cookies it leaves, with which the provider makes
//! its call again.

use std::sync::{Mutex, MutexGuard, PoisonError};

use music::challenge::{self, Answer};

use crate::{Sonora, WebSignIn};

/// Where the answer to the check on screen goes.
static OPEN: Mutex<Option<Answer>> = Mutex::new(None);

fn open() -> MutexGuard<'static, Option<Answer>> {
    OPEN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A check in the way of a call, and the page where the listener passes it.
#[derive(Clone, Debug, uniffi::Record)]
pub struct BrowserCheck {
    /// The service that asks for it.
    pub service: String,
    /// The page, which is through once it has left the proof cookie, as with a sign-in.
    pub web: WebSignIn,
    /// What the page runs before its own scripts, on every page it loads.
    pub script: Option<String>,
}

#[uniffi::export]
impl Sonora {
    /// Returns once a call waits for a check nobody took yet. An app that never asks shows no
    /// checks, and the calls that need one fail at once.
    pub async fn check_asked(&self) {
        challenge::serve();
        challenge::asked().await;
    }

    /// Takes the check a call waits on, which `check_answer` has to answer either way.
    pub fn check_wanted(&self) -> Option<BrowserCheck> {
        let (wanted, answer) = challenge::wanted()?;
        if answer.abandoned() {
            return None;
        }
        log::info!("check: {} asks for one", wanted.provider);
        *open() = Some(answer);
        Some(BrowserCheck {
            service: wanted.provider.to_owned(),
            web: WebSignIn {
                url: wanted.url,
                landing: wanted.landing,
                domain: wanted.domain,
                proof: vec![wanted.proof],
                agent: wanted.agent,
                style: None,
            },
            script: wanted.script,
        })
    }

    /// Hands over the `Cookie` header the page ended with, or nothing when the listener closed it.
    pub fn check_answer(&self, cookies: Option<String>) {
        let Some(answer) = open().take() else {
            return;
        };
        log::info!(
            "check: {}",
            match cookies {
                Some(_) => "passed",
                None => "closed unanswered",
            }
        );
        answer.give(cookies);
    }

    /// Whether the call stopped waiting for the check on screen, whose page can close then.
    pub fn check_over(&self) -> bool {
        open().as_ref().is_none_or(Answer::abandoned)
    }
}
