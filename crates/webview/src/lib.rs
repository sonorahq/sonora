//! A native browser window with a throwaway session, for the two jobs that need a real engine.
//!
//! The window loads a page in a data store that lives only as long as the window. Once the proof
//! cookies appear, and a sign-in has reached its landing page, their header is handed back and the
//! window closes. No browser profile ever holds that session, so nothing rotates the cookies
//! behind the app's back the way a shared browser session does.
//!
//! The first job is signing in: the user works through the provider's pages and the proof cookies
//! are the session. The second is running a script on a page the app cannot reach any other way,
//! which is how YouTube's proof-of-origin token is minted; that window is hidden and its script
//! leaves the answer in a cookie the same poll reads.
//!
//! An account provider can finish the sign-in on an interstitial of its own — Google's security
//! check-up, say — that jumps straight to the return url and skips the hop that hands the account
//! to the provider's domain. The page then comes up signed out. When that happens, the sign-in url
//! is loaded once more: with the account already in, it only runs the hop that was skipped, which
//! is exactly what the page's own Sign in button would do.
//!
//! macOS, Windows and Linux have native backends. Every other platform reports
//! `supported() == false` and `Page::open` fails, so a caller falls back to pasting a header or
//! goes without a token.

use std::time::{Duration, Instant};

use anyhow::Result;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
use windows as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod native;

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod unsupported;
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use unsupported as platform;

/// What a window is asked to do. `url` opens first. `landing` scopes cookie reads on platforms
/// whose cookie store asks for a URL. The window is done as soon as the cookies for `domain`
/// carry at least one of the `proof` names, and a sign-in also waits for its landing page.
///
/// Three kinds of window fit this. A sign-in window is shown and carries no script: the user works
/// through the provider's pages and the proof cookies are the session. A background window is
/// hidden and runs `script` on every page it loads, which does its work and leaves the answer in
/// a cookie named in `proof`. A check window is shown: the user answers the page, and its own
/// script or `script` leaves the answer in the proof cookie. Only a sign-in has a hand-off that
/// can be skipped, so only that one is ever loaded again, see `sign_in`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub url: String,
    pub landing: String,
    pub domain: String,
    pub proof: Vec<String>,
    pub title: String,
    /// A user agent the window presents instead of the backend's default, when the provider
    /// needs one that matches the engine the backend drives. A scripted window without one
    /// presents the engine's own agent.
    pub agent: Option<String>,
    /// Javascript to run in every page the window loads, before the page's own scripts. A window
    /// with one is a scripted window, which keeps the engine's own agent unless `agent` names
    /// one.
    pub script: Option<String>,
    /// CSS laid over the pages of `domain` the window shows, and over no other site's, for a
    /// sign-in form the provider's site lays out for a wider window. Unlike `script`, it leaves
    /// the window's agent alone.
    pub style: Option<String>,
    /// Whether the window is put on the screen. A sign-in or a check the user answers is; a page
    /// that only runs its script in the background is not.
    pub shown: bool,
    /// Whether the window is a sign-in. A sign-in's hand-off can be skipped and leave a page of
    /// the domain without the proof cookies, so that page is loaded again once. Every other
    /// window has nothing to recover and is left as it is.
    pub sign_in: bool,
}

/// One cookie as the page holds it. `domain` keeps the leading dot when the browser stored one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
}

/// Where a sign-in window is between two polls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    /// Still open, the user is not through yet.
    Pending,
    /// The user closed the window before signing in.
    Closed,
    /// The `Cookie` header for the target's domain. The window has closed itself.
    Cookies(String),
}

/// A browser window driving one [`Target`]. Open it on the main thread and poll it from there;
/// dropping it closes it.
pub struct Page {
    target: Target,
    window: platform::Window,
    /// Whether the sign-in url has already been loaded a second time. Once is the limit: a page
    /// that comes up signed out again is left to the user.
    retried: bool,
    handoff: Handoff,
}

/// How far a sign-in is on its way back to the landing page. The proof cookies arrive before the
/// last redirects, and the provider sets more of the session's cookies on those.
#[derive(Default)]
struct Handoff {
    /// When the proof cookies were first seen.
    proven: Option<Instant>,
    landed: bool,
}

impl Handoff {
    /// Whether the cookies just read are the complete set. They are once an earlier read already
    /// found the page landed, or [`HANDOFF`] after the proof for a page that never lands.
    fn complete(&mut self, landed: bool, now: Instant) -> bool {
        let proven = *self.proven.get_or_insert(now);
        let complete = self.landed || now.duration_since(proven) >= HANDOFF;
        self.landed = landed;
        complete
    }
}

/// How long a sign-in with its proof cookies may take to reach the landing page.
const HANDOFF: Duration = Duration::from_secs(10);

/// The argument that starts this executable as a throwaway check for webkit2gtk on Linux.
pub const PROBE: &str = "--webview-probe";

/// Whether this platform can open a browser window at all. On Linux the answer is only known once
/// a child process has looked for webkit2gtk, so ask it where a pause would not be felt.
pub fn supported() -> bool {
    platform::supported()
}

/// What the engine behind the windows calls itself, where a provider's own requests have to name
/// that same engine. Only Windows answers. The other backends run WebKit and present the agents
/// they or the providers pick.
pub fn agent() -> Option<String> {
    #[cfg(target_os = "windows")]
    return platform::agent();
    #[cfg(not(target_os = "windows"))]
    None
}

/// Opens a sign-in window and pumps the platform event loop until the user finishes or closes it.
/// Returns the `Cookie` header once the proof cookies are there, or `None` when the window closed.
/// This is for a command-line sign-in; GUI apps poll [`Page::poll`] from their own event loop.
#[cfg(target_os = "macos")]
pub fn sign_in_blocking(target: Target) -> Result<Option<String>> {
    macos::sign_in(target)
}

/// Interactive sign-in needs a desktop event loop and is available on macOS for now; other
/// systems can pass the cookie header through `--cookies-file` or the environment.
#[cfg(not(target_os = "macos"))]
pub fn sign_in_blocking(_target: Target) -> Result<Option<String>> {
    anyhow::bail!(
        "interactive sign-in is not available on this system; use --cookies-file or the provider's cookie environment variable"
    )
}

/// The exit code for a [`PROBE`] launch, zero when webkit2gtk loads, or none when this process was
/// started for anything else. Check it first thing in `main`.
pub fn probed() -> Option<i32> {
    #[cfg(target_os = "linux")]
    return platform::probed().map(|loads| i32::from(!loads));
    #[cfg(not(target_os = "linux"))]
    None
}

impl Page {
    /// Opens the window and starts loading the target url. Must run on the main thread.
    pub fn open(target: Target) -> Result<Self> {
        let window = platform::Window::open(&target)?;
        Ok(Self {
            target,
            window,
            retried: false,
            handoff: Handoff::default(),
        })
    }

    /// Reads the cookies of a scripted page and leaves it open, so one page can answer many times.
    /// Every read that finishes comes back as `Cookies` whatever it holds, and `Pending` means a
    /// read is still out. Call it every few hundred milliseconds or faster.
    pub fn peek(&mut self) -> Poll {
        if self.window.closed() {
            return Poll::Closed;
        }
        match self.window.fetch() {
            Some(cookies) => Poll::Cookies(header(&cookies, &self.target.domain)),
            None => Poll::Pending,
        }
    }

    /// Runs `script` in the page that is loaded now, in the same world as the target's own script.
    /// Nothing comes back, so a script that has an answer leaves it in a cookie for [`peek`]. A
    /// page that has not finished setting up yet drops the call.
    ///
    /// [`peek`]: Self::peek
    pub fn run(&self, script: &str) {
        self.window.run(script);
    }

    /// Checks where the window is. Call it every few hundred milliseconds until it stops answering
    /// `Pending`; the cookies come back once, and the window closes on that poll.
    pub fn poll(&mut self) -> Poll {
        if self.window.closed() {
            return Poll::Closed;
        }
        let Some(cookies) = self.window.fetch() else {
            return Poll::Pending;
        };
        let header = header(&cookies, &self.target.domain);
        if !proven(&header, &self.target.proof) {
            self.retry();
            return Poll::Pending;
        }
        if self.target.sign_in {
            let landed = self.window.host().as_ref() == Some(&self.target.landing);
            if !self.handoff.complete(landed, Instant::now()) {
                return Poll::Pending;
            }
        }
        self.window.close();
        Poll::Cookies(header)
    }

    /// Loads the sign-in url again when the page is on the provider's domain without a session,
    /// once. Any page of the domain counts, not only the landing: a skipped hand-off can end on
    /// an error page of the provider's just as well. A window that is not a sign-in has no
    /// hand-off to recover, and reloading would only throw away the work a check is in the
    /// middle of.
    fn retry(&mut self) {
        if self.retried || !self.target.sign_in {
            return;
        }
        let Some(host) = self.window.host() else {
            return;
        };
        if !matches(&host, &self.target.domain) {
            return;
        }
        log::debug!("webview: {host} came up signed out, loading the sign-in url again");
        self.retried = true;
        self.window.load(&self.target.url);
    }
}

/// The page script that lays `target`'s style over the pages of its domain, for a backend to add
/// beside the target's own script. A style element is the one way all three engines take a style
/// sheet, and it is in place before the page draws. `None` when the target has no style.
pub(crate) fn styling(target: &Target) -> Option<String> {
    let style = target.style.as_deref()?;
    // Rust's quoting of a string is valid JavaScript for one too.
    Some(format!(
        "(() => {{
  if (location.hostname !== {domain:?}) return;
  const style = document.createElement('style');
  style.textContent = {style:?};
  const place = () => (document.head ?? document.documentElement).append(style);
  if (document.documentElement) place();
  else document.addEventListener('DOMContentLoaded', place, {{ once: true }});
}})();",
        domain = target.domain,
    ))
}

/// Joins the cookies a browser would send to `domain` into a `Cookie` header value.
fn header(cookies: &[Cookie], domain: &str) -> String {
    cookies
        .iter()
        .filter(|cookie| matches(&cookie.domain, domain))
        .map(|cookie| format!("{}={}", cookie.name, cookie.value))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether a cookie stored for `stored` is sent to `domain` and its subdomains.
fn matches(stored: &str, domain: &str) -> bool {
    let stored = stored.trim_start_matches('.');
    stored == domain || stored.ends_with(&format!(".{domain}"))
}

/// Whether the header carries at least one of the proof cookies with a value. The name alone is
/// not enough: a signed-out Apple Music page already sets an empty `media-user-token`, and
/// taking that for a session closes the window before the user has typed anything.
fn proven(header: &str, proof: &[String]) -> bool {
    header
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .any(|(name, value)| !value.trim().is_empty() && proof.iter().any(|wanted| wanted == name))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Cookie, HANDOFF, Handoff, header, matches, proven};

    fn cookie(name: &str, domain: &str) -> Cookie {
        Cookie {
            name: name.to_string(),
            value: format!("{name}-value"),
            domain: domain.to_string(),
        }
    }

    #[test]
    fn keeps_the_domain_and_its_subdomains() {
        assert!(matches(".youtube.com", "youtube.com"));
        assert!(matches("youtube.com", "youtube.com"));
        assert!(matches("music.youtube.com", "youtube.com"));
        assert!(!matches(".google.com", "youtube.com"));
        assert!(!matches("notyoutube.com", "youtube.com"));
    }

    #[test]
    fn joins_only_the_matching_cookies() {
        let cookies = [
            cookie("SAPISID", ".youtube.com"),
            cookie("NID", ".google.com"),
            cookie("PREF", "music.youtube.com"),
        ];
        assert_eq!(
            header(&cookies, "youtube.com"),
            "SAPISID=SAPISID-value; PREF=PREF-value"
        );
    }

    #[test]
    fn proof_needs_one_of_the_names() {
        let proof = vec!["SAPISID".to_string(), "__Secure-3PAPISID".to_string()];
        assert!(proven("VISITOR=1; __Secure-3PAPISID=x", &proof));
        assert!(!proven("VISITOR=1; PREF=x", &proof));
        assert!(!proven("", &proof));
    }

    /// YouTube sets its proof cookies two redirects before the landing page and `LOGIN_INFO` on
    /// the one in between. A read that raced the landing may still lack it.
    #[test]
    fn a_sign_in_takes_the_cookies_read_after_it_landed() {
        let start = Instant::now();
        let mut handoff = Handoff::default();
        assert!(!handoff.complete(false, start));
        assert!(!handoff.complete(true, start));
        assert!(handoff.complete(true, start));
    }

    #[test]
    fn a_sign_in_that_never_lands_still_ends() {
        let start = Instant::now();
        let mut handoff = Handoff::default();
        assert!(!handoff.complete(false, start));
        assert!(!handoff.complete(false, start + HANDOFF - Duration::from_millis(1)));
        assert!(handoff.complete(false, start + HANDOFF));
    }

    /// Apple Music sets the cookie it delivers the account in before anyone has signed in, with
    /// nothing in it.
    #[test]
    fn an_empty_proof_cookie_is_not_a_session() {
        let proof = vec!["media-user-token".to_string()];
        assert!(!proven("geo=PL; media-user-token=", &proof));
        assert!(!proven("media-user-token=   ", &proof));
        assert!(proven("media-user-token=AbCd", &proof));
    }
}
