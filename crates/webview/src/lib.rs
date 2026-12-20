//! A native browser window with a throwaway session, for the two jobs that need a real engine.
//!
//! The window loads a page in a data store that lives only as long as the window. Once the proof
//! cookies appear, their header is handed back and the window closes. No browser profile ever
//! holds that session, so nothing rotates the cookies behind the app's back the way a shared
//! browser session does.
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

use anyhow::{Context as _, Result, bail};
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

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
/// carry at least one of the `proof` names.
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

/// How a window reaches the internet: through the proxy a request for its first page takes, for
/// every page it loads but those on this machine, where a sign-in ends on the app's own listener,
/// as Spotify's does on 127.0.0.1. A page of a sign-in window is never on the local network a
/// bypass list keeps away from the proxy, so no list is handed over. It shows its credentials to
/// tests alone, so no log can write them out.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(crate) struct Proxy {
    pub(crate) scheme: Scheme,
    /// The proxy's name or address, as a url writes it, an IPv6 one in brackets.
    pub(crate) host: String,
    pub(crate) port: u16,
    /// The user name and password, decoded, when the proxy asks for them.
    pub(crate) credentials: Option<(String, String)>,
}

/// The protocols a window can speak to a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Scheme {
    Http,
    Socks4,
    /// SOCKS4 handing the proxy the name rather than an address.
    Socks4a,
    /// SOCKS5 as every engine here speaks it, which hands the proxy the name as socks5h asks.
    Socks5,
}

/// The port a SOCKS proxy written without one listens on.
const SOCKS_PORT: u16 = 1080;

impl Proxy {
    /// The proxy a request for `page` goes through, or none. One no window can go through is an
    /// error rather than none, so the window stays shut instead of going around it.
    fn for_page(page: &str) -> Result<Option<Self>> {
        net::proxy_for(page).map(|url| Self::read(&url)).transpose()
    }

    fn read(url: &net::Url) -> Result<Self> {
        let scheme = match url.scheme() {
            "http" => Scheme::Http,
            "socks4" => Scheme::Socks4,
            "socks4a" => Scheme::Socks4a,
            "socks5" | "socks5h" => Scheme::Socks5,
            other => bail!("a browser window cannot go through an {other} proxy"),
        };
        let decode = |part: &str| percent_decode_str(part).decode_utf8_lossy().into_owned();
        Ok(Self {
            scheme,
            host: url
                .host_str()
                .context("the proxy names no host")?
                .to_owned(),
            port: url.port_or_known_default().unwrap_or(SOCKS_PORT),
            credentials: (!url.username().is_empty() || url.password().is_some()).then(|| {
                let password = url.password().unwrap_or_default();
                (decode(url.username()), decode(password))
            }),
        })
    }

    /// The proxy written as a url, with its credentials when `credentials` asks for them.
    pub(crate) fn uri(&self, credentials: bool) -> String {
        let scheme = match self.scheme {
            Scheme::Http => "http",
            Scheme::Socks4 => "socks4",
            Scheme::Socks4a => "socks4a",
            Scheme::Socks5 => "socks5",
        };
        let user = match (&self.credentials, credentials) {
            (Some((user, password)), true) => format!(
                "{}:{}@",
                utf8_percent_encode(user, NON_ALPHANUMERIC),
                utf8_percent_encode(password, NON_ALPHANUMERIC)
            ),
            _ => String::new(),
        };
        format!("{scheme}://{user}{}:{}", self.host, self.port)
    }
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
}

/// The argument that starts this executable as a throwaway check for webkit2gtk on Linux.
pub const PROBE: &str = "--webview-probe";

/// Whether this platform can open a browser window at all. On Linux the answer is only known once
/// a child process has looked for webkit2gtk, so ask it where a pause would not be felt.
pub fn supported() -> bool {
    platform::supported()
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
        let proxy = Proxy::for_page(&target.url)?;
        let window = platform::Window::open(&target, proxy.as_ref())?;
        if let Some(proxy) = &proxy {
            log::info!("webview: the window goes through {}", proxy.uri(false));
        }
        Ok(Self {
            target,
            window,
            retried: false,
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
        match proven(&header, &self.target.proof) {
            true => {
                self.window.close();
                Poll::Cookies(header)
            }
            false => {
                self.retry();
                Poll::Pending
            }
        }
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

/// The name of the WebView2 folder a browser started with `switches` keeps its profile in. A
/// running browser refuses its folder to one started with other switches, so no two sets of
/// switches may share a name: every byte but a letter or a digit is written as `_` and its two
/// hex digits.
#[cfg(any(target_os = "windows", test))]
fn profile_folder(switches: &str) -> String {
    switches
        .bytes()
        .fold(String::from("webview2"), |mut name, byte| {
            match byte.is_ascii_alphanumeric() {
                true => name.push(char::from(byte)),
                false => name.push_str(&format!("_{byte:02x}")),
            }
            name
        })
}

#[cfg(test)]
mod tests {
    use super::{Cookie, Proxy, SOCKS_PORT, Scheme, header, matches, profile_folder, proven};

    #[test]
    fn proxies_told_apart_only_by_punctuation_keep_profiles_of_their_own() {
        let dashed = profile_folder("--proxy-server=http://proxy-a.example:8080");
        let dotted = profile_folder("--proxy-server=http://proxy.a.example:8080");
        assert_ne!(dashed, dotted);
        assert!(
            (dashed.chars().chain(dotted.chars())).all(|c| c.is_ascii_alphanumeric() || c == '_')
        );
        assert_eq!(
            dashed,
            profile_folder("--proxy-server=http://proxy-a.example:8080")
        );
        assert_eq!(profile_folder(""), "webview2");
    }

    fn read(address: &str) -> anyhow::Result<Proxy> {
        Proxy::read(&net::Url::parse(address).expect("an address"))
    }

    #[test]
    fn a_window_takes_the_proxy_with_its_port_and_decoded_credentials() {
        let proxy = read("http://u%40x:p%3Aw@proxy.example:3128").expect("an http proxy");
        assert_eq!(
            proxy,
            Proxy {
                scheme: Scheme::Http,
                host: "proxy.example".to_owned(),
                port: 3128,
                credentials: Some(("u@x".to_owned(), "p:w".to_owned())),
            }
        );
        assert_eq!(proxy.uri(false), "http://proxy.example:3128");
        assert_eq!(proxy.uri(true), "http://u%40x:p%3Aw@proxy.example:3128");
        let unnamed = read("http://:secret@proxy.example:3128").expect("an http proxy");
        assert_eq!(
            unnamed.credentials,
            Some((String::new(), "secret".to_owned()))
        );
    }

    #[test]
    fn a_socks_proxy_written_without_a_port_listens_on_1080() {
        let socks5h = read("socks5h://proxy.example").expect("a socks5 proxy");
        let socks4a = read("socks4a://[::1]:9050").expect("a socks4a proxy");
        assert_eq!((socks5h.scheme, socks5h.port), (Scheme::Socks5, SOCKS_PORT));
        assert_eq!(socks5h.uri(true), "socks5://proxy.example:1080");
        assert_eq!(socks4a.uri(false), "socks4a://[::1]:9050");
        assert_eq!(
            read("http://proxy.example").map(|proxy| proxy.port).ok(),
            Some(80)
        );
    }

    #[test]
    fn a_proxy_no_window_can_speak_to_keeps_the_window_shut() {
        assert!(read("https://proxy.example").is_err());
    }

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
