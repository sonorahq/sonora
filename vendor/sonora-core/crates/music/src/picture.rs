//! Fetches the pictures Sonora draws. An address can come from a stranger in a session or from a
//! server's answer, so a request reaches the local network only on a server the listener signed in to.

use std::collections::HashSet;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{AUTHORIZATION, COOKIE, LOCATION};
use reqwest::redirect::Policy;
use reqwest::{Client, Method, Request, Response, StatusCode, Url};

use crate::tls;

/// How many redirects a picture may take, the same as reqwest's default policy.
const REDIRECTS: usize = 10;
/// The longest address taken from another listener, the same as the session server's limit.
pub(crate) const LONGEST: usize = 2048;
/// How long this machine may take to look a name up before the proxy is left to do it.
const LOOKUP: Duration = Duration::from_secs(3);
/// The most bytes a picture may take. The body can come from a stranger's server and never end.
const LARGEST: usize = 32 * 1024 * 1024;
/// The same for a picture another listener picked. A whole queue of them arrives unasked.
const LARGEST_SENT: usize = 8 * 1024 * 1024;
/// How long the bytes of one picture may take to arrive.
const PATIENCE: Duration = Duration::from_secs(5 * 60);
/// The variables reqwest reads a proxy from.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// The origins of the servers the listener signed in to.
static SERVERS: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// The hosts of the pictures somebody else picked.
static DISTRUSTED: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(RwLock::default);
/// The hosts of the proxies the environment names, in lower case.
static PROXIES: LazyLock<Vec<String>> = LazyLock::new(|| {
    PROXY_VARIABLES
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter_map(|proxy| proxy_host(&proxy))
        .collect()
});
/// Connects anywhere, for the listener's own servers. `None` when it cannot be built, since a
/// default client would follow redirects unchecked.
static OPEN: LazyLock<Option<Client>> = LazyLock::new(|| {
    tls::preconfigure(Client::builder())
        .redirect(Policy::none())
        .build()
        .inspect_err(|error| log::error!("picture: cannot build the client: {error}"))
        .ok()
});
/// Connects only to public addresses. `None` when it cannot be built, since a client without the
/// resolver would connect anywhere.
static GUARDED: LazyLock<Option<Client>> = LazyLock::new(|| {
    tls::preconfigure(Client::builder())
        .redirect(Policy::none())
        .dns_resolver(Arc::new(PublicOnly))
        .build()
        .inspect_err(|error| log::error!("picture: cannot build the client: {error}"))
        .ok()
});

/// Resolves a name to its public addresses alone. The connection goes to exactly what was checked,
/// so a name that answers differently the second time gains nothing.
pub(crate) struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            // a proxy usually runs on this machine, and `check` keeps pictures from naming it
            let proxy = names_proxy(name.as_str());
            let kept: Vec<SocketAddr> = found
                .filter(|address| proxy || is_public(address.ip()))
                .collect();
            if kept.is_empty() {
                return Err(io::Error::other("the host has no public address").into());
            }
            Ok(Box::new(kept.into_iter()) as Addrs)
        })
    }
}

/// Lets pictures load from `server`, an address the listener signed in to, wherever it is. It stays
/// trusted until the app closes.
pub fn trust(server: &str) {
    let Some(origin) = Url::parse(server)
        .ok()
        .filter(on_web)
        .map(|url| origin(&url))
    else {
        return;
    };
    if !is_trusted(&origin) {
        SERVERS
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .push(origin);
    }
}

/// Notes that somebody else picked the picture at `address`. A proxy looks names up itself, so
/// behind one the names of such a host are looked up here first. Pictures from a provider are spared
/// that, since some networks answer the names of the services they block with private addresses.
pub fn distrust(address: &str) {
    if let Some(host) = host_of(address)
        && !is_distrusted(address)
    {
        DISTRUSTED
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host);
    }
}

/// Whether [`distrust`] was told of the host of `address`.
pub fn is_distrusted(address: &str) -> bool {
    host_of(address).is_some_and(|host| {
        DISTRUSTED
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&host)
    })
}

/// Whether a picture address another listener sent may be used at all. It has to be a short https
/// one that names neither a private address nor a server of this listener's own.
pub fn accepts(address: &str) -> bool {
    address.len() <= LONGEST
        && Url::parse(address).is_ok_and(|url| url.scheme() == "https" && is_foreign(&url))
}

/// Whether an app that loads pictures through its system may follow a redirect from the picture at
/// `from` to `to`. A server may always move a picture on its own host, and elsewhere only to a public
/// address that is no server of the listener's own. A public name which resolves to a private address
/// goes unnoticed.
pub fn may_redirect(from: &str, to: &str) -> bool {
    let (Ok(from), Ok(to)) = (Url::parse(from), Url::parse(to)) else {
        return false;
    };
    let stays = on_web(&to) && to.host_str() == from.host_str();
    stays || is_foreign(&to)
}

/// Fetches the picture at `address`, giving up after `timeout`, or past [`LARGEST_SENT`] for one another
/// listener picked. An answer that is not a success is an error, and no error names the address, which can
/// carry credentials.
pub async fn get(address: &str, timeout: Duration) -> Result<Vec<u8>> {
    let url = Url::parse(address).context("cannot read the picture address")?;
    let most = match is_distrusted(address) {
        true => LARGEST_SENT,
        false => LARGEST,
    };
    let fetch = async {
        let answer = send(Request::new(Method::GET, url))
            .await?
            .error_for_status()
            .map_err(reqwest::Error::without_url)?;
        crate::answer::within(answer, most).await
    };
    tokio::time::timeout(timeout, fetch)
        .await
        .context("the picture did not arrive in time")?
}

/// Reads the body of a picture's `answer`, giving up on one larger than [`LARGEST`] or slower than
/// [`PATIENCE`]. A connection lost on the way is a `reqwest::Error` at the root of the error, without
/// the address.
pub async fn read(answer: Response) -> Result<Vec<u8>> {
    tokio::time::timeout(PATIENCE, crate::answer::within(answer, LARGEST))
        .await
        .context("the picture did not arrive in time")?
}

/// Sends `request`, checking every address on the way. Only a GET or HEAD follows redirects. A failed
/// exchange is a `reqwest::Error` at the root of the error, without the address.
pub async fn send(request: Request) -> Result<Response> {
    let strict = is_distrusted(request.url().as_str());
    follow(request, OPEN.as_ref(), GUARDED.as_ref(), strict).await
}

/// Sends `request` and follows its redirects, through `open` to the listener's own servers and
/// through `guarded` to anywhere else. Without `open` the listener's own servers are refused. With
/// `strict` every name is looked up here before a proxy is asked for it.
pub(crate) async fn follow(
    mut request: Request,
    open: Option<&Client>,
    guarded: Option<&Client>,
    mut strict: bool,
) -> Result<Response> {
    let mut trusted = is_trusted(&origin(request.url()));
    for _ in 0..=REDIRECTS {
        let client = match trusted {
            true => open,
            false => {
                check(request.url())?;
                if strict && !PROXIES.is_empty() {
                    check_name(request.url()).await?;
                }
                guarded
            }
        }
        .context("the address cannot be reached safely")?;
        let from = request.url().clone();
        let again = request
            .try_clone()
            .filter(|again| matches!(*again.method(), Method::GET | Method::HEAD));
        let answer = client
            .execute(request)
            .await
            .map_err(reqwest::Error::without_url)?;
        let (Some(to), Some(mut next)) = (redirect(&from, &answer), again) else {
            return Ok(answer);
        };
        let stays = on_web(&to) && to.host_str() == from.host_str();
        let known = is_trusted(&origin(&to));
        // only the listener asks their servers for a picture, never another host
        if known && !stays {
            bail!("the address redirects to a server of the listener's own");
        }
        // a server moving a picture to another port or to https on its own host stays trusted
        let own = known || trusted && stays;
        // where a server of the listener's own sends a picture is the server's pick
        strict |= trusted && !own;
        trusted = own;
        if origin(&to) != origin(&from) {
            next.headers_mut().remove(AUTHORIZATION);
            next.headers_mut().remove(COOKIE);
        }
        *next.url_mut() = to;
        request = next;
    }
    bail!("the address redirects too often")
}

/// Where `answer` sends a request for `from`, or `None` when it is the final one.
fn redirect(from: &Url, answer: &Response) -> Option<Url> {
    let moved = matches!(
        answer.status(),
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    );
    let to = answer.headers().get(LOCATION).filter(|_| moved)?;
    from.join(to.to_str().ok()?).ok()
}

/// Refuses an address that is not on the web or names this machine or a private address. What any
/// other name resolves to is left to [`PublicOnly`].
fn check(url: &Url) -> Result<()> {
    if !on_web(url) {
        bail!("the address is not on the web");
    }
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let public = match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(ip) => is_public(ip),
        Err(_) => host != "localhost" && !host.ends_with(".localhost") && !names_proxy(host),
    };
    if !public {
        bail!("the address is private");
    }
    Ok(())
}

/// Refuses a name this machine resolves to a private address, for a request a proxy would look up
/// instead of [`PublicOnly`]. A name only the proxy can look up passes.
async fn check_name(url: &Url) -> Result<()> {
    let host = url.host_str().unwrap_or_default();
    let found = tokio::time::timeout(LOOKUP, tokio::net::lookup_host((host, 0))).await;
    if let Ok(Ok(mut found)) = found
        && found.any(|address| !is_public(address.ip()))
    {
        bail!("the host has a private address");
    }
    Ok(())
}

/// The host `address` names, in lower case.
fn host_of(address: &str) -> Option<String> {
    Some(Url::parse(address).ok()?.host_str()?.to_ascii_lowercase())
}

/// Whether `url` is on the web and names neither a private address nor a server of the listener's
/// own.
pub(crate) fn is_foreign(url: &Url) -> bool {
    !is_trusted(&origin(url)) && check(url).is_ok()
}

fn on_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.has_host()
}

fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn is_trusted(origin: &str) -> bool {
    SERVERS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .any(|server| server == origin)
}

fn names_proxy(host: &str) -> bool {
    PROXIES.iter().any(|proxy| proxy.eq_ignore_ascii_case(host))
}

/// The host of a proxy variable's value, which may leave its scheme out.
fn proxy_host(proxy: &str) -> Option<String> {
    let url = match proxy.contains("://") {
        true => Url::parse(proxy),
        false => Url::parse(&format!("http://{proxy}")),
    };
    Some(url.ok()?.host_str()?.to_ascii_lowercase())
}

/// Whether `ip` is reached across the internet rather than on this machine or its own network.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => is_public_v6(ip),
    }
}

/// `198.18.0.0/15` counts as public, since proxies such as Clash answer every name with an address
/// from it.
fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    let shared = a == 100 && (64..128).contains(&b);
    let assigned = (a, b, c) == (192, 0, 0);
    !(a == 0
        || a >= 224
        || shared
        || assigned
        || ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_documentation())
}

/// Only global unicast addresses are public. One that carries an IPv4 address is as public as that.
fn is_public_v6(ip: Ipv6Addr) -> bool {
    let v4 = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match ip.segments() {
        // mapped, and translated by a NAT64 gateway
        [0, 0, 0, 0, 0, 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] => v4(high, low),
        // 6to4
        [0x2002, high, low, ..] => v4(high, low),
        // Teredo and documentation
        [0x2001, 0 | 0xdb8, ..] => false,
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(10);

    /// A server on this machine that gives every request `answer`, with its port and a count of the
    /// connections it took.
    async fn serve(answer: String) -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let seen = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                seen.fetch_add(1, Ordering::SeqCst);
                let _read = stream.read(&mut [0; 2048]).await;
                stream.write_all(answer.as_bytes()).await.ok();
            }
        });
        (port, hits)
    }

    fn picture() -> String {
        "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nimage".to_owned()
    }

    fn moved(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
    }

    #[tokio::test]
    async fn this_machine_is_never_asked_for_a_picture() {
        let (port, hits) = serve(picture()).await;
        for host in ["127.0.0.1", "localhost", "2130706433", "[::ffff:127.0.0.1]"] {
            let address = format!("http://{host}:{port}/");
            assert!(get(&address, TIMEOUT).await.is_err(), "{host}");
        }
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    /// A public name can point at a private address, which only shows once it is resolved.
    #[tokio::test]
    async fn a_name_that_resolves_to_this_machine_is_refused() {
        let (port, hits) = serve(picture()).await;
        let url = format!("http://localhost:{port}/");
        let client = GUARDED.as_ref().unwrap();
        assert!(client.get(url).send().await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    /// A proxy looks a name up itself, so a name somebody else picked is looked up here first.
    #[tokio::test]
    async fn a_private_name_is_told_before_a_proxy_is_asked() {
        let url = |address: &str| Url::parse(address).unwrap();
        assert!(check_name(&url("http://localhost/")).await.is_err());
        assert!(check_name(&url("http://1.1.1.1/")).await.is_ok());
        assert!(check_name(&url("http://nowhere.invalid/")).await.is_ok());
    }

    #[test]
    fn a_host_is_distrusted_whatever_the_picture() {
        assert!(!is_distrusted("https://pictures.example/a"));
        distrust("https://Pictures.example/a");
        assert!(is_distrusted("https://pictures.example/b?size=300"));
        assert!(!is_distrusted("https://i.scdn.co/image/a"));
    }

    #[tokio::test]
    async fn a_server_of_the_listeners_own_answers_and_may_redirect_on_its_host() {
        let (port, _) = serve(picture()).await;
        let (front, _) = serve(moved(&format!("http://127.0.0.1:{port}/"))).await;
        trust(&format!("http://127.0.0.1:{front}/music/"));
        let address = format!("http://127.0.0.1:{front}/cover");
        assert_eq!(get(&address, TIMEOUT).await.unwrap(), b"image");
        // the other port was only reached through the server
        let address = format!("http://127.0.0.1:{port}/");
        assert!(get(&address, TIMEOUT).await.is_err());
    }

    #[tokio::test]
    async fn a_trusted_server_cannot_redirect_to_another_private_host() {
        let (port, hits) = serve(picture()).await;
        let (front, _) = serve(moved(&format!("http://localhost:{port}/"))).await;
        trust(&format!("http://127.0.0.1:{front}"));
        let address = format!("http://127.0.0.1:{front}/cover");
        assert!(get(&address, TIMEOUT).await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn another_host_cannot_redirect_to_a_server_of_the_listeners_own() {
        let (port, hits) = serve(picture()).await;
        let (front, _) = serve(moved(&format!("http://127.0.0.1:{port}/rest/startScan"))).await;
        trust(&format!("http://127.0.0.1:{port}"));
        let request = Request::new(
            Method::GET,
            Url::parse(&format!("http://localhost:{front}/")).unwrap(),
        );
        trust(&format!("http://localhost:{front}"));
        assert!(send(request).await.is_err());
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn a_picture_past_its_limit_is_given_up() {
        let (port, _) = serve(picture()).await;
        let ask = || async {
            let url = format!("http://127.0.0.1:{port}/");
            OPEN.as_ref().unwrap().get(url).send().await.unwrap()
        };
        assert_eq!(
            crate::answer::within(ask().await, 5).await.unwrap(),
            b"image"
        );
        assert!(crate::answer::within(ask().await, 4).await.is_err());
    }

    #[test]
    fn a_picture_from_another_listener_is_a_public_https_one() {
        trust("https://music.example.net");
        for open in [
            "https://i.scdn.co/image/ab67616d00001e02",
            "https://1.1.1.1/cover.jpg",
        ] {
            assert!(accepts(open), "{open}");
        }
        for shut in [
            "http://i.scdn.co/image/ab67616d00001e02",
            r"file://\\203.0.113.7\share\cover.png",
            "file:///etc/passwd",
            "https://192.168.1.1/",
            "https://[fd00::1]/",
            "https://localhost./",
            "https://music.example.net/rest/deletePlaylist?id=1",
            "/cover.png",
            "",
        ] {
            assert!(!accepts(shut), "{shut}");
        }
    }

    #[test]
    fn a_system_loader_follows_no_redirect_to_another_private_host() {
        trust("http://192.168.7.8:4533");
        let (own, web) = ("http://192.168.7.7:4533/a", "https://example.com/a");
        assert!(may_redirect(own, "https://192.168.7.7/a"));
        assert!(may_redirect(own, web));
        assert!(may_redirect(web, "http://i.scdn.co/a"));
        for from in [own, web] {
            for shut in [
                "http://192.168.7.1/",
                "http://192.168.7.8:4533/rest/deletePlaylist?id=1",
                "http://localhost:631/",
                "file:///etc/passwd",
            ] {
                assert!(!may_redirect(from, shut), "{from} to {shut}");
            }
        }
    }

    #[test]
    fn private_addresses_are_told_from_public_ones() {
        for public in [
            "8.8.8.8",
            "172.32.0.1",
            "198.18.0.7",
            "2606:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(public.parse().unwrap()), "{public}");
        }
        for private in [
            "0.0.0.0",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.1.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fd00::1",
            "fe80::1",
            "ff02::1",
            "::ffff:192.168.1.1",
            "64:ff9b::a00:1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public(private.parse().unwrap()), "{private}");
        }
    }

    #[test]
    fn a_proxy_is_known_by_its_host() {
        assert_eq!(proxy_host("LocalHost:7890").as_deref(), Some("localhost"));
        assert_eq!(
            proxy_host("socks5://me:secret@proxy.lan:1080").as_deref(),
            Some("proxy.lan")
        );
    }
}
