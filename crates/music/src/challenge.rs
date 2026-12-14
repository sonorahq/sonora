//! The hand-off between a provider whose api an anti-bot check stopped and the browser window
//! where the listener passes that check.
//!
//! Some services put a captcha in front of their api once they doubt a client, and only a person
//! can answer it. The provider files a [`Challenge`] naming the page, the app opens it in a
//! window the listener works through, and the cookies the page leaves behind come back to the
//! provider, which then repeats its own request. Nothing here knows what a browser is, and the
//! app side never names a provider.
//!
//! One challenge is in front of the listener at a time. A second one waits for the first to be
//! answered, which usually makes it unnecessary: the cookie that answers one call answers the
//! others too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::task::{Poll, Waker};
use std::time::Duration;

use tokio::sync::oneshot;

/// How long a provider waits for the listener before it gives the call up.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// A check only the listener can pass, and how to tell once they have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Challenge {
    /// The page the window opens on.
    pub url: String,
    /// The host whose cookies are read.
    pub landing: String,
    /// The domain those cookies belong to, without a leading dot.
    pub domain: String,
    /// The cookie whose arrival means the check is passed.
    pub proof: String,
    /// Javascript to run in every page the window loads, before the page's own scripts, when the
    /// check needs it to turn the page's answer into the `proof` cookie. `None` when the page's
    /// own script leaves that cookie itself.
    pub script: Option<String>,
    /// A user agent the window presents, when the check scores it against the agent the
    /// provider's own requests carry.
    pub agent: Option<String>,
    /// The service the check stands in front of, for the window's title.
    pub provider: &'static str,
}

/// Where the window's answer goes: the `Cookie` header it read, or none when the listener
/// closed the window or no window could be opened.
pub struct Answer(oneshot::Sender<Option<String>>);

impl Answer {
    pub fn give(self, cookies: Option<String>) {
        self.0.send(cookies).ok();
    }

    /// Whether the provider stopped waiting, once its five minutes ran out or its call was
    /// dropped, so the window can close.
    pub fn abandoned(&self) -> bool {
        self.0.is_closed()
    }
}

#[derive(Default)]
struct Shared {
    wanted: Option<(Challenge, Answer)>,
    /// The window waiting in [`asked`], woken when a challenge is filed.
    waiter: Option<Waker>,
}

fn shared() -> &'static Mutex<Shared> {
    static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();
    SHARED.get_or_init(Mutex::default)
}

/// Whether anything in this process can put a challenge in front of the listener.
static SERVED: AtomicBool = AtomicBool::new(false);

/// Held while a challenge is in front of the listener, so the next waits its turn.
fn turn() -> &'static tokio::sync::Mutex<()> {
    static TURN: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    TURN.get_or_init(tokio::sync::Mutex::default)
}

/// Records that the app can open challenge windows. Until it does, [`pass`] answers none at once,
/// as a headless run must never wait on a window nobody shows.
pub fn serve() {
    SERVED.store(true, Ordering::Relaxed);
}

/// Puts `challenge` in front of the listener and waits for them, up to five minutes. Answers the
/// `Cookie` header of the challenge's domain once the proof cookie is there, or none.
pub async fn pass(challenge: Challenge) -> Option<String> {
    if !SERVED.load(Ordering::Relaxed) {
        return None;
    }
    let _turn = turn().lock().await;
    let (sink, answer) = oneshot::channel();
    let waiter = {
        let mut shared = shared().lock().ok()?;
        shared.wanted = Some((challenge, Answer(sink)));
        shared.waiter.take()
    };
    if let Some(waiter) = waiter {
        waiter.wake();
    }
    match tokio::time::timeout(PATIENCE, answer).await {
        Ok(Ok(cookies)) => cookies,
        _ => {
            // a window still open is the app's to close; this ask is over either way
            shared().lock().ok()?.wanted = None;
            None
        }
    }
}

/// The challenge waiting for a window, taken rather than read.
pub fn wanted() -> Option<(Challenge, Answer)> {
    shared().lock().ok()?.wanted.take()
}

/// Resolves once a challenge is waiting that [`wanted`] has not taken yet, so the window side
/// can sleep while nothing is asked. Only the latest caller is woken.
pub fn asked() -> impl Future<Output = ()> {
    std::future::poll_fn(|cx| {
        let Ok(mut shared) = shared().lock() else {
            return Poll::Pending;
        };
        if shared.wanted.is_some() {
            return Poll::Ready(());
        }
        shared.waiter = Some(cx.waker().clone());
        Poll::Pending
    })
}
