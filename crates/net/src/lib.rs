//! How every connection the app opens reaches the network: straight, or through a proxy. The
//! proxy chosen in Settings wins over the one the environment names in `ALL_PROXY`,
//! `HTTPS_PROXY` or `HTTP_PROXY`. A raw connection or a web socket looks it up as it opens, a
//! plain http client keeps the one in force when it was built, and a [`Http`] builds its client
//! again on its first request after a change.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use http::Uri;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::connect::proxy::{SocksV4, SocksV5, Tunnel};
use hyper_util::client::proxy::matcher::{Intercept, Matcher};
use hyper_util::rt::TokioIo;
pub use reqwest::Url;
use reqwest::{IntoUrl, Method, Request, RequestBuilder};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::UrlError;
use tokio_tungstenite::tungstenite::handshake::client::Response;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tower_service::Service as _;

/// What a chosen proxy leaves alone unless Settings name another list: this machine, the private
/// and shared ranges, which Tailscale's addresses are in, the names home networks use and the
/// ones Tailscale gives, where a listener's own Jellyfin, Subsonic or Plex server sits and a
/// proxy elsewhere could not reach it. Written as `NO_PROXY` is, with [`LOCAL`] besides.
pub const DIRECT: &str = "<local>,localhost,.local,.lan,.home.arpa,.internal,.ts.net,\
                          127.0.0.0/8,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,100.64.0.0/10,\
                          169.254.0.0/16,::1,fc00::/7,fe80::/10";
/// The entry of a list that leaves alone every name written without a dot, such as `nas`, which
/// only the local network can answer for, as Windows writes it in its own list.
const LOCAL: &str = "<local>";
/// What the name Plex gives a server's secure connections ends with. Its first label is the
/// server's address, so that is what says whether the server is on the local network.
const PLEX_DIRECT: &str = ".plex.direct";
/// The port a SOCKS proxy written without one listens on, as reqwest takes it.
const SOCKS_PORT: u16 = 1080;
/// The schemes a proxy may be written with: the ones both reqwest and [`connect`] speak.
const SCHEMES: [&str; 5] = ["http", "socks4", "socks4a", "socks5", "socks5h"];
/// The address of [`Proxy::nowhere`]: port 0 of this machine, which no connection can reach, so
/// every one fails at once without a name for a resolver to answer or a packet leaving it.
const NOWHERE: &str = "http://127.0.0.1:0";

/// The route through the proxy chosen in Settings, which wins over the environment's while it
/// is set.
static CHOSEN: RwLock<Option<Arc<Route>>> = RwLock::new(None);
/// The route the environment names, read once since nothing changes it while the app runs.
static ENVIRONMENT: LazyLock<Arc<Route>> = LazyLock::new(|| Arc::new(Route::from_env()));
/// How many times the way out was chosen, which tells an [`Http`] that its client was built for
/// an older one.
static CHOICES: AtomicU64 = AtomicU64::new(0);

/// A web socket opened by [`websocket`].
pub type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// An HTTP client kept for as long as the app runs, built again on its first request after the
/// way out changed, so that none of the connections it keeps open outlives the route it was
/// opened on. It takes the requests reqwest's `Client` takes, and its clones share one client.
#[derive(Clone)]
pub struct Http(Arc<Kept>);

/// How an [`Http`] makes its client.
type Build = Box<dyn Fn() -> reqwest::Result<reqwest::Client> + Send + Sync>;

struct Kept {
    build: Build,
    built: Mutex<Built>,
}

/// The client an [`Http`] hands out, how many times the way out had been chosen when it was
/// built, and the last attempt to build it again that failed: for which choice, and when.
struct Built {
    choices: u64,
    client: reqwest::Client,
    failed: Option<(u64, Instant)>,
}

/// How long an [`Http`] whose client could not be built again for a new way out waits before it
/// tries again, so that a build that keeps failing does not run on every request.
const REBUILD: Duration = Duration::from_secs(30);

/// Whether a client built for the choice `built` counted is built again for `choices` at `now`:
/// at once for a choice not yet tried, and [`REBUILD`] after an attempt for it that `failed`.
fn due(built: u64, failed: Option<(u64, Instant)>, choices: u64, now: Instant) -> bool {
    built != choices
        && failed.is_none_or(|(tried, at)| tried != choices || now.duration_since(at) >= REBUILD)
}

/// A proxy address the app can go through, checked once where it is typed, and the hosts it
/// leaves alone.
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    url: Url,
    direct: String,
}

/// Which proxy carries a connection, by the scheme of where it goes, and which hosts it leaves
/// alone.
struct Route {
    matcher: Matcher,
    local: bool,
    http: Option<Url>,
    https: Option<Url>,
}

impl Proxy {
    /// Reads a typed address, which leaves [`DIRECT`] alone. `None` when it names no host, a
    /// scheme the app cannot speak or a host the route cannot carry, such as a SOCKS name outside
    /// ASCII, since a proxy skipped in silence would send every request straight out.
    pub fn parse(typed: &str) -> Option<Self> {
        let url = Url::parse(typed.trim()).ok()?;
        let carried = url.as_str().parse::<Uri>().is_ok();
        (SCHEMES.contains(&url.scheme()) && url.has_host() && carried).then(|| Self {
            url,
            direct: DIRECT.to_owned(),
        })
    }

    /// A proxy no connection gets through, the local network's included, for when the one asked
    /// for cannot be read: no network at all is better than one that goes around the proxy.
    pub fn nowhere() -> Self {
        Self {
            url: Url::parse(NOWHERE).expect("a constant address"),
            direct: String::new(),
        }
    }

    /// The same proxy, leaving alone what `direct` names, written as `NO_PROXY` is, in place of
    /// [`DIRECT`]. An empty list sends everything through it.
    pub fn past(self, direct: &str) -> Self {
        Self {
            direct: direct.to_owned(),
            ..self
        }
    }
}

/// Written without the user name and password, which must not reach the log.
impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (url, direct) = (&self.url, &self.direct);
        let host = url.host_str().unwrap_or_default();
        match url.port() {
            Some(port) => write!(f, "{}://{host}:{port}", url.scheme()),
            None => write!(f, "{}://{host}", url.scheme()),
        }?;
        write!(f, ", past {direct}")
    }
}

impl Http {
    /// A client that `build` makes, and makes again once the way out changes.
    pub fn new(build: impl Fn() -> reqwest::Client + Send + Sync + 'static) -> Self {
        let choices = generation();
        Self::kept(choices, build(), move || Ok(build()))
    }

    /// A client that `build` makes, or its error. Should it fail to make one again once the way
    /// out changes, the client before is kept until an attempt [`REBUILD`] later or for another
    /// change succeeds, as one that skips the settings `build` gives could do worse than reach a
    /// few hosts the old way.
    pub fn try_new(
        build: impl Fn() -> reqwest::Result<reqwest::Client> + Send + Sync + 'static,
    ) -> reqwest::Result<Self> {
        let choices = generation();
        Ok(Self::kept(choices, build()?, build))
    }

    /// Keeps `client`, built for the way out `choices` counted, read before it was built: a
    /// choice made meanwhile then builds it again rather than leaving it on the old way.
    fn kept(
        choices: u64,
        client: reqwest::Client,
        build: impl Fn() -> reqwest::Result<reqwest::Client> + Send + Sync + 'static,
    ) -> Self {
        Self(Arc::new(Kept {
            build: Box::new(build),
            built: Mutex::new(Built {
                choices,
                client,
                failed: None,
            }),
        }))
    }

    /// The client for the way out in force. A request already sent keeps the one it was sent
    /// with. While it cannot be built again for a new way out, the one before is handed out.
    /// Callers wait on the one build after a change, which each of them needs, rather than each
    /// building its own.
    pub fn client(&self) -> reqwest::Client {
        let mut built = self.0.built.lock().unwrap_or_else(PoisonError::into_inner);
        // read under the lock, so a caller that waited cannot record an older way out's failure
        let (choices, now) = (generation(), Instant::now());
        if due(built.choices, built.failed, choices, now) {
            match (self.0.build)() {
                Ok(client) => {
                    *built = Built {
                        choices,
                        client,
                        failed: None,
                    }
                }
                Err(error) => {
                    built.failed = Some((choices, Instant::now()));
                    log::warn!("net: cannot build a client again, keeping the one before: {error}");
                }
            }
        }
        built.client.clone()
    }

    pub fn get(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().get(url)
    }

    pub fn post(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().post(url)
    }

    pub fn put(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().put(url)
    }

    pub fn patch(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().patch(url)
    }

    pub fn delete(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().delete(url)
    }

    pub fn head(&self, url: impl IntoUrl) -> RequestBuilder {
        self.client().head(url)
    }

    pub fn request(&self, method: Method, url: impl IntoUrl) -> RequestBuilder {
        self.client().request(method, url)
    }

    pub fn execute(
        &self,
        request: Request,
    ) -> impl Future<Output = reqwest::Result<reqwest::Response>> {
        self.client().execute(request)
    }
}

impl fmt::Debug for Http {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Http").finish_non_exhaustive()
    }
}

impl Route {
    /// The route through the proxy chosen in Settings, past what its list names. The list stands
    /// for `NO_PROXY` too, so that nothing the listener cannot see in Settings is left alone.
    fn chosen(proxy: &Proxy) -> Self {
        let url = Some(proxy.url.clone());
        Self::new(url.clone(), url, &proxy.direct)
    }

    /// The route the environment names.
    fn from_env() -> Self {
        Self::named(
            &variable(&["ALL_PROXY", "all_proxy"]),
            &variable(&["HTTP_PROXY", "http_proxy"]),
            &variable(&["HTTPS_PROXY", "https_proxy"]),
            &variable(&["NO_PROXY", "no_proxy"]),
        )
    }

    /// The route `ALL_PROXY`, `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` name, read the way
    /// reqwest reads them: a proxy for one scheme stands in for `all`, unless nothing here speaks
    /// its own scheme, which would otherwise send that scheme's requests straight out.
    fn named(all: &str, http: &str, https: &str, exempt: &str) -> Self {
        let all = spoken(all);
        Self::new(
            spoken(http).or_else(|| all.clone()),
            spoken(https).or(all),
            exempt,
        )
    }

    fn new(http: Option<Url>, https: Option<Url>, exempt: &str) -> Self {
        let mut matcher = Matcher::builder().no(exempt);
        if let Some(url) = &http {
            matcher = matcher.http(url.as_str());
        }
        if let Some(url) = &https {
            matcher = matcher.https(url.as_str());
        }
        Self {
            matcher: matcher.build(),
            local: exempt.split(',').any(|entry| entry.trim() == LOCAL),
            http,
            https,
        }
    }

    /// The proxy that carries a connection to `destination`, if any. A Plex server is also left
    /// alone by the address its name stands for, and a name without a dot while the list names
    /// [`LOCAL`].
    fn intercept(&self, destination: &Uri) -> Option<Intercept> {
        let host = destination.host()?;
        if self.local && !host.contains(['.', ':']) || self.leaves_plex_alone(destination, host) {
            return None;
        }
        self.matcher.intercept(destination)
    }

    /// Whether `host` is a Plex `plex.direct` name for an address this route leaves alone, reached
    /// by the scheme `destination` names.
    fn leaves_plex_alone(&self, destination: &Uri, host: &str) -> bool {
        plex_address(host)
            .and_then(|address| {
                let scheme = destination.scheme_str()?;
                format!("{scheme}://{address}/").parse::<Uri>().ok()
            })
            .is_some_and(|address| self.matcher.intercept(&address).is_none())
    }

    /// The proxy for `destination`, with its credentials, as reqwest takes it.
    fn proxy_for(&self, destination: &Url) -> Option<Url> {
        let uri = destination.as_str().parse::<Uri>().ok()?;
        self.intercept(&uri)?;
        match destination.scheme() {
            "http" => self.http.clone(),
            _ => self.https.clone(),
        }
    }
}

/// How many times the way out has been chosen. A client built when it was lower was built for a
/// way out that no longer stands.
pub fn generation() -> u64 {
    CHOICES.load(Ordering::Acquire)
}

/// Makes `proxy` the one every new client and connection goes through, or, with `None`, hands
/// the choice back to the environment. A client already built keeps the way it was built for,
/// unless an [`Http`] keeps it, which builds it again.
pub fn choose(proxy: Option<Proxy>) {
    match &proxy {
        Some(proxy) => log::info!("net: going through {proxy:?}"),
        None => log::info!("net: going through the environment's proxy, if it names one"),
    }
    *CHOSEN.write().unwrap_or_else(PoisonError::into_inner) =
        proxy.as_ref().map(|proxy| Arc::new(Route::chosen(proxy)));
    CHOICES.fetch_add(1, Ordering::Release);
}

/// Hands `builder` the way out in force, which the client keeps for as long as it lives. reqwest
/// reads its proxy once to add a proxy's credentials to a plain http request and again to open a
/// connection, and pools connections whichever way they were opened, so a way out that changed
/// under a client could hand those credentials to a server over a connection opened straight.
/// A client that must follow a change is a [`Http`], or one built again as an account's session
/// is. It stands in for reqwest's own reading of the environment, which [`Route::from_env`] does
/// in its place.
pub fn proxied(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    let route = route();
    builder.proxy(reqwest::Proxy::custom(move |destination| {
        route.proxy_for(destination)
    }))
}

/// A client with reqwest's defaults that goes through the proxy, where `reqwest::Client::new`
/// would follow only the environment's. Like it, it panics when TLS cannot be set up.
pub fn client() -> reqwest::Client {
    proxied(reqwest::Client::builder())
        .build()
        .expect("cannot build an http client")
}

/// The proxy, with its credentials, that a request for `address` goes through on the way out in
/// force, for what opens its own connections but can be handed a proxy: a browser window.
pub fn proxy_for(address: &str) -> Option<Url> {
    route().proxy_for(&Url::parse(address).ok()?)
}

/// Opens a TCP connection to `host` on `port`, through the proxy when one carries it, for what
/// reqwest does not open: web sockets and raw protocols. It takes the route of an https request
/// to the same host.
pub async fn connect(host: &str, port: u16) -> io::Result<TcpStream> {
    open(&route(), "https", host, port).await
}

/// Whether `host` answers on `port` the way out in force, which tells the app its network is
/// back. An https proxy carries http requests alone, which all go to it, so behind one it is
/// whether the proxy answers.
pub async fn reachable(host: &str, port: u16) -> bool {
    reaches(&route(), host, port).await
}

/// [`reachable`] the way the environment names, whatever proxy Settings chose, to check what
/// reaches the network outside the app's own clients: YouTube Music's, which ytmusic-rs builds
/// to read the environment alone.
pub async fn reachable_by_environment(host: &str, port: u16) -> bool {
    reaches(&ENVIRONMENT, host, port).await
}

async fn reaches(route: &Route, host: &str, port: u16) -> bool {
    let https = destination("https", host, port)
        .ok()
        .and_then(|destination| route.intercept(&destination))
        .filter(|proxy| proxy.uri().scheme_str() == Some("https"));
    match https {
        Some(proxy) => {
            let uri = proxy.uri();
            let host = uri.host().unwrap_or_default().trim_matches(['[', ']']);
            TcpStream::connect((host, uri.port_u16().unwrap_or(443)))
                .await
                .is_ok()
        }
        None => open(route, "https", host, port).await.is_ok(),
    }
}

/// Opens a web socket as `tokio_tungstenite::connect_async` does, through the proxy when one
/// carries it.
pub async fn websocket(
    request: impl IntoClientRequest,
) -> Result<(Socket, Response), tungstenite::Error> {
    let request = request.into_client_request()?;
    let uri = request.uri();
    let host = uri
        .host()
        .ok_or(tungstenite::Error::Url(UrlError::NoHostName))?
        .to_owned();
    let (scheme, port) = match uri.scheme_str() {
        Some("wss") => ("https", 443),
        _ => ("http", 80),
    };
    let stream = open(&route(), scheme, &host, uri.port_u16().unwrap_or(port)).await?;
    tokio_tungstenite::client_async_tls(request, stream).await
}

/// Opens a TCP connection to `host` on `port` by the route an http or https request there
/// takes on `route`, as `scheme` says.
async fn open(route: &Route, scheme: &str, host: &str, port: u16) -> io::Result<TcpStream> {
    let bare = host.trim_matches(['[', ']']);
    let destination = destination(scheme, bare, port)?;
    match route.intercept(&destination) {
        Some(proxy) => through(&proxy, destination, bare, port).await,
        None => TcpStream::connect((bare, port)).await,
    }
}

/// The address of an http or https request to `host` on `port`, as `scheme` says.
fn destination(scheme: &str, host: &str, port: u16) -> io::Result<Uri> {
    let bare = host.trim_matches(['[', ']']);
    match bare.contains(':') {
        true => format!("{scheme}://[{bare}]:{port}"),
        false => format!("{scheme}://{bare}:{port}"),
    }
    .parse::<Uri>()
    .map_err(io::Error::other)
}

/// Opens a TCP connection to `destination` through `proxy`, in the protocol its scheme names,
/// or none where the proxy speaks none the app can open a tunnel with.
async fn through(
    proxy: &Intercept,
    destination: Uri,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let mut connector = HttpConnector::new();
    // the connector is handed the proxy's own address, whose scheme may be socks
    connector.enforce_http(false);
    let address = with_port(proxy.uri());
    let opened = match proxy.uri().scheme_str() {
        Some("http") => {
            let mut tunnel = Tunnel::new(address, connector);
            if let Some(auth) = proxy.basic_auth() {
                tunnel = tunnel.with_auth(auth.clone());
            }
            tunnel.call(destination).await.map_err(io::Error::other)
        }
        Some(scheme @ ("socks5" | "socks5h")) => {
            let mut socks = SocksV5::new(address, connector).local_dns(scheme == "socks5");
            if let Some((user, password)) = proxy.raw_auth() {
                socks = socks.with_auth(user.to_owned(), password.to_owned());
            }
            socks.call(destination).await.map_err(io::Error::other)
        }
        Some(scheme @ ("socks4" | "socks4a")) => SocksV4::new(address, connector)
            .local_dns(scheme == "socks4")
            .call(destination)
            .await
            .map_err(io::Error::other),
        // only the environment can name an https proxy, and what reaches it here cannot speak
        // tls to it, so it is not reached at all rather than straight out
        _ => {
            log::warn!("net: an https proxy carries http requests only, so {host} is not reached");
            return Err(io::Error::other(format!(
                "an https proxy cannot carry a connection to {host}:{port}"
            )));
        }
    };
    opened.map(TokioIo::into_inner)
}

/// The proxy's address with its port written out. A SOCKS proxy written without one listens on
/// [`SOCKS_PORT`], where the connector would otherwise knock on port 80.
fn with_port(proxy: &Uri) -> Uri {
    let socks = proxy
        .scheme_str()
        .is_some_and(|scheme| scheme.starts_with("socks"));
    match (socks, proxy.port(), proxy.host()) {
        (true, None, Some(host)) => {
            let scheme = proxy.scheme_str().unwrap_or_default();
            format!("{scheme}://{host}:{SOCKS_PORT}/")
                .parse()
                .unwrap_or_else(|_| proxy.clone())
        }
        _ => proxy.clone(),
    }
}

/// The address a Plex `plex.direct` name stands for, written in its first label with dashes for
/// the dots of an IPv4 address or the colons of an IPv6 one, bracketed as a URL takes it.
fn plex_address(host: &str) -> Option<String> {
    let (label, _) = host.strip_suffix(PLEX_DIRECT)?.split_once('.')?;
    match label.replace('-', ".").parse::<Ipv4Addr>() {
        Ok(address) => Some(address.to_string()),
        Err(_) => Some(format!(
            "[{}]",
            label.replace('-', ":").parse::<Ipv6Addr>().ok()?
        )),
    }
}

/// The route in force: the chosen one, or the environment's.
fn route() -> Arc<Route> {
    let chosen = CHOSEN.read().unwrap_or_else(PoisonError::into_inner);
    chosen.as_ref().unwrap_or(&ENVIRONMENT).clone()
}

/// The first of `names` set in the environment, or an empty string.
fn variable(names: &[&str]) -> String {
    names
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .unwrap_or_default()
}

/// A proxy the environment names, read as reqwest reads it: over `http` when no scheme is
/// written, and none when nothing here speaks its scheme.
fn spoken(value: &str) -> Option<Url> {
    let url = match value.trim() {
        "" => return None,
        value if value.contains("://") => Url::parse(value).ok()?,
        value => Url::parse(&format!("http://{value}")).ok()?,
    };
    (url.scheme() == "https" || SCHEMES.contains(&url.scheme())).then_some(url)
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
    use std::time::Duration;

    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;
    use tokio::sync::{Mutex, mpsc};
    use tokio::task::JoinHandle;

    use super::*;

    /// The tests that choose a proxy take turns, since the choice is the whole app's.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

    /// What a stand-in proxy was asked: where to, and with which credentials.
    #[derive(Debug, PartialEq)]
    struct Asked {
        to: String,
        auth: Option<String>,
    }

    #[derive(Clone, Copy)]
    enum Speaks {
        Http,
        Socks4,
        Socks5,
    }

    fn parsed(typed: &str) -> Proxy {
        Proxy::parse(typed).expect("a proxy the app can go through")
    }

    fn goes_through(proxy: &Proxy, destination: &str) -> bool {
        let destination = Url::parse(destination).expect("a url");
        Route::chosen(proxy).proxy_for(&destination).is_some()
    }

    /// A proxy on a free port of this machine that answers one connection as one speaking
    /// `speaks` would, then hands back what it was asked and the open connection, which stands
    /// in for the destination.
    async fn stand_in(speaks: Speaks) -> (SocketAddr, JoinHandle<(Asked, TcpStream)>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("its address");
        let answered = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("a connection");
            let asked = match speaks {
                Speaks::Http => http(&mut stream).await,
                Speaks::Socks4 => socks4(&mut stream).await,
                Speaks::Socks5 => socks5(&mut stream).await,
            };
            (asked, stream)
        });
        (address, answered)
    }

    async fn http(stream: &mut TcpStream) -> Asked {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.expect("a request"));
        }
        let head = String::from_utf8(head).expect("text");
        stream
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .expect("an answer");
        Asked {
            to: head.split(' ').nth(1).unwrap_or_default().to_owned(),
            auth: head.lines().find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("proxy-authorization")
                    .then(|| value.to_owned())
            }),
        }
    }

    async fn socks4(stream: &mut TcpStream) -> Asked {
        let mut head = [0; 8];
        stream.read_exact(&mut head).await.expect("a request");
        let port = u16::from_be_bytes([head[2], head[3]]);
        until_nul(stream).await;
        let host = match head[4..7] {
            [0, 0, 0] => until_nul(stream).await,
            _ => Ipv4Addr::new(head[4], head[5], head[6], head[7]).to_string(),
        };
        stream
            .write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0])
            .await
            .expect("an answer");
        Asked {
            to: format!("{host}:{port}"),
            auth: None,
        }
    }

    async fn socks5(stream: &mut TcpStream) -> Asked {
        let mut greeting = [0; 2];
        stream.read_exact(&mut greeting).await.expect("a greeting");
        let mut methods = vec![0; usize::from(greeting[1])];
        stream.read_exact(&mut methods).await.expect("its methods");
        let auth = match methods.contains(&2) {
            true => {
                stream.write_all(&[5, 2]).await.expect("an answer");
                stream.read_u8().await.expect("a version");
                let user = short(stream).await;
                let password = short(stream).await;
                stream.write_all(&[1, 0]).await.expect("an answer");
                Some(format!("{user}:{password}"))
            }
            false => {
                stream.write_all(&[5, 0]).await.expect("an answer");
                None
            }
        };
        let mut request = [0; 4];
        stream.read_exact(&mut request).await.expect("a request");
        let host = match request[3] {
            1 => {
                let mut ip = [0; 4];
                stream.read_exact(&mut ip).await.expect("an address");
                Ipv4Addr::from(ip).to_string()
            }
            4 => {
                let mut ip = [0; 16];
                stream.read_exact(&mut ip).await.expect("an address");
                Ipv6Addr::from(ip).to_string()
            }
            _ => short(stream).await,
        };
        let port = stream.read_u16().await.expect("a port");
        stream
            .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .expect("an answer");
        Asked {
            to: format!("{host}:{port}"),
            auth,
        }
    }

    async fn short(stream: &mut TcpStream) -> String {
        let mut text = vec![0; usize::from(stream.read_u8().await.expect("a length"))];
        stream.read_exact(&mut text).await.expect("the text");
        String::from_utf8(text).expect("text")
    }

    async fn until_nul(stream: &mut TcpStream) -> String {
        let mut text = Vec::new();
        loop {
            match stream.read_u8().await.expect("a byte") {
                0 => return String::from_utf8(text).expect("text"),
                byte => text.push(byte),
            }
        }
    }

    /// A server on a free port of this machine that answers every request with an empty page and
    /// keeps the connection open for the next, as a web server does.
    async fn keeps_alive() -> SocketAddr {
        keeps_alive_hearing().await.0
    }

    /// [`keeps_alive`], handing out the head of every request it hears.
    async fn keeps_alive_hearing() -> (SocketAddr, mpsc::UnboundedReceiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let address = listener.local_addr().expect("its address");
        let (heard, hearing) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let heard = heard.clone();
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while let Ok(byte) = stream.read_u8().await {
                        head.push(byte);
                        if head.ends_with(b"\r\n\r\n") {
                            heard.send(String::from_utf8_lossy(&head).into_owned()).ok();
                            head.clear();
                            let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";
                            if stream.write_all(answer).await.is_err() {
                                return;
                            }
                        }
                    }
                });
            }
        });
        (address, hearing)
    }

    /// Opens a connection to `host` on `port` while `proxy` answers it, and checks that what is
    /// written on one end comes out of the other.
    async fn open_through(proxy: JoinHandle<(Asked, TcpStream)>, host: &str, port: u16) -> Asked {
        let (opened, answered) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(connect(host, port), proxy)
        })
        .await
        .expect("the connection reached the proxy");
        let (asked, mut far) = answered.expect("the proxy answered");
        let mut near = opened.expect("a connection through the proxy");
        near.write_all(b"ping").await.expect("a write");
        let mut read = [0; 4];
        far.read_exact(&mut read).await.expect("a read");
        assert_eq!(&read, b"ping");
        asked
    }

    #[test]
    fn only_a_scheme_the_app_speaks_with_a_host_is_a_proxy() {
        for typed in [
            "http://proxy.example:3128",
            "socks4://proxy.example",
            "socks4a://proxy.example:1080",
            "socks5://proxy.example:1080",
            " socks5h://user:secret@proxy.example:1080 ",
        ] {
            assert!(Proxy::parse(typed).is_some(), "{typed}");
        }
        for typed in [
            "",
            "proxy.example:3128",
            "https://proxy.example",
            "ftp://proxy.example",
            "socks5h:proxy.example",
            "socks5h://büro.example:1080",
        ] {
            assert!(Proxy::parse(typed).is_none(), "{typed}");
        }
    }

    #[test]
    fn a_proxy_is_logged_without_its_credentials() {
        let proxy = parsed("socks5h://u%40x:p%3Aw@proxy.example:1080").past("music.example");
        assert_eq!(
            format!("{proxy:?}"),
            "socks5h://proxy.example:1080, past music.example"
        );
        assert_eq!(
            format!("{:?}", parsed("http://proxy.example")),
            format!("http://proxy.example, past {DIRECT}")
        );
    }

    #[test]
    fn a_chosen_proxy_leaves_this_machine_and_the_local_network_alone() {
        let proxy = parsed("socks5h://proxy.example:1080");
        assert!(goes_through(&proxy, "https://music.example/"));
        assert!(goes_through(&proxy, "http://8.8.8.8/"));
        for local in [
            "http://localhost:4533/",
            "http://127.0.0.1:8096/",
            "http://[::1]:8096/",
            "http://192.168.1.20:8096/",
            "http://10.0.0.2/",
            "http://100.101.102.103/",
            "http://nas.local/",
            "http://server.lan/",
            "https://nas.tail1234.ts.net/",
        ] {
            assert!(!goes_through(&proxy, local), "{local}");
        }
    }

    #[test]
    fn a_plex_server_is_left_alone_by_the_address_its_name_stands_for() {
        let proxy = parsed("socks5h://proxy.example:1080");
        assert!(!goes_through(
            &proxy,
            "https://192-168-1-10.0123abcd.plex.direct:32400/"
        ));
        assert!(!goes_through(
            &proxy,
            "https://fd00--1.0123abcd.plex.direct:32400/"
        ));
        assert!(goes_through(
            &proxy,
            "https://203-0-113-7.0123abcd.plex.direct:32400/"
        ));
        let listed = parsed("socks5h://proxy.example:1080").past("0123abcd.plex.direct");
        assert!(!goes_through(
            &listed,
            "https://203-0-113-7.0123abcd.plex.direct:32400/"
        ));
    }

    #[test]
    fn a_plex_server_reached_over_http_keeps_the_http_proxy_by_its_public_address() {
        let route = Route::new(Url::parse("http://proxy.example:3128").ok(), None, "");
        let page = Url::parse("http://203-0-113-7.0123abcd.plex.direct:32400/").expect("a url");
        assert!(route.proxy_for(&page).is_some());
    }

    #[test]
    fn an_environment_proxy_of_a_scheme_nothing_speaks_gives_way_to_all_proxy() {
        let host = |route: &Route, page: &str| {
            let page = Url::parse(page).expect("a url");
            route
                .proxy_for(&page)
                .and_then(|url| url.host_str().map(str::to_owned))
        };
        let all = "socks5h://all.example:1080";
        let unusable = Route::named(all, "ftp://ftp.example:21", "ftp://ftp.example:21", "");
        assert_eq!(
            host(&unusable, "http://music.example/").as_deref(),
            Some("all.example")
        );
        assert_eq!(
            host(&unusable, "https://music.example/").as_deref(),
            Some("all.example")
        );
        let usable = Route::named(all, "", "http://https.example:3128", "");
        assert_eq!(
            host(&usable, "http://music.example/").as_deref(),
            Some("all.example")
        );
        assert_eq!(
            host(&usable, "https://music.example/").as_deref(),
            Some("https.example")
        );
    }

    #[tokio::test]
    async fn a_client_that_could_not_be_built_again_keeps_the_one_before_until_it_is_due() {
        let _turn = ONE_AT_A_TIME.lock().await;
        // the app installs one at start; another test may have already done it here
        let _ = rustls::crypto::ring::default_provider().install_default();
        let builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = builds.clone();
        let http = Http::try_new(move || match counted.fetch_add(1, Ordering::SeqCst) {
            1 => reqwest::Proxy::all("http://[").map(|_| reqwest::Client::new()),
            _ => Ok(reqwest::Client::new()),
        })
        .expect("a client");
        choose(None);
        http.client();
        http.client();
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        choose(None);
        http.client();
        assert_eq!(builds.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_client_that_could_not_be_built_again_is_tried_again_once_due() {
        let at = std::time::Instant::now();
        assert!(!due(1, None, 1, at));
        assert!(due(1, None, 2, at));
        assert!(!due(1, Some((2, at)), 2, at + Duration::from_secs(1)));
        assert!(due(1, Some((2, at)), 2, at + REBUILD));
        assert!(due(1, Some((2, at)), 3, at));
    }

    #[test]
    fn a_name_without_a_dot_is_left_alone_while_the_list_names_local() {
        let proxy = parsed("socks5h://proxy.example:1080");
        assert!(!goes_through(&proxy, "http://nas:8096/"));
        assert!(goes_through(
            &proxy.clone().past("music.example"),
            "http://nas:8096/"
        ));
        assert!(!goes_through(
            &proxy.past("music.example, <local>"),
            "http://nas:8096/"
        ));
    }

    #[test]
    fn a_bypass_list_takes_the_place_of_the_built_in_one() {
        let proxy = parsed("socks5h://proxy.example:1080").past("music.example");
        assert!(!goes_through(&proxy, "https://music.example/"));
        assert!(goes_through(&proxy, "http://localhost:4533/"));
        let everything = parsed("socks5h://proxy.example:1080").past("");
        assert!(goes_through(&everything, "http://192.168.1.20:8096/"));
        let unreadable = parsed("socks5h://proxy.example:1080").past("<unreadable>");
        assert!(goes_through(&unreadable, "http://192.168.1.20:8096/"));
        assert!(goes_through(&unreadable, "https://music.example/"));
    }

    #[test]
    fn a_proxied_request_is_handed_the_proxy_with_its_credentials() {
        let proxy = parsed("http://user:secret@proxy.example:3128");
        let destination = Url::parse("http://music.example/").expect("a url");
        assert_eq!(
            Route::chosen(&proxy).proxy_for(&destination),
            Some(proxy.url.clone())
        );
    }

    #[test]
    fn a_socks_proxy_written_without_a_port_listens_on_1080() {
        let port = |typed: &str| with_port(&typed.parse().expect("a uri")).port_u16();
        assert_eq!(port("socks5h://proxy.example"), Some(SOCKS_PORT));
        assert_eq!(port("socks4://proxy.example"), Some(SOCKS_PORT));
        assert_eq!(port("socks5://proxy.example:9050"), Some(9050));
        assert_eq!(port("http://proxy.example"), None);
    }

    #[test]
    fn the_environment_names_an_http_proxy_when_it_writes_no_scheme() {
        let read = |value: &str| spoken(value).map(String::from);
        assert_eq!(
            read(" proxy.example:3128 ").as_deref(),
            Some("http://proxy.example:3128/")
        );
        assert_eq!(
            read("socks5h://proxy.example:1080").as_deref(),
            Some("socks5h://proxy.example:1080")
        );
        assert_eq!(read(""), None);
    }

    #[tokio::test]
    async fn socks5h_hands_the_proxy_the_name_and_the_decoded_credentials() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Socks5).await;
        choose(Some(parsed(&format!("socks5h://u%40x:p%3Aw@{address}"))));
        let asked = open_through(proxy, "music.example", 443).await;
        assert_eq!(
            asked,
            Asked {
                to: "music.example:443".to_owned(),
                auth: Some("u@x:p:w".to_owned()),
            }
        );
    }

    #[tokio::test]
    async fn socks5_looks_the_name_up_itself() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Socks5).await;
        choose(Some(parsed(&format!("socks5://{address}")).past("")));
        let asked = open_through(proxy, "localhost", 9).await;
        assert!(
            ["127.0.0.1:9", "::1:9"].contains(&asked.to.as_str()),
            "{asked:?}"
        );
        assert_eq!(asked.auth, None);
    }

    #[tokio::test]
    async fn socks4a_hands_the_proxy_the_name_and_socks4_an_address() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Socks4).await;
        choose(Some(parsed(&format!("socks4a://{address}")).past("")));
        assert_eq!(open_through(proxy, "localhost", 9).await.to, "localhost:9");

        let (address, proxy) = stand_in(Speaks::Socks4).await;
        choose(Some(parsed(&format!("socks4://{address}")).past("")));
        assert_eq!(open_through(proxy, "localhost", 9).await.to, "127.0.0.1:9");
    }

    #[tokio::test]
    async fn an_http_proxy_opens_a_tunnel_with_its_credentials() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Http).await;
        choose(Some(parsed(&format!("http://u%40x:p%3Aw@{address}"))));
        let asked = open_through(proxy, "music.example", 443).await;
        assert_eq!(
            asked,
            Asked {
                to: "music.example:443".to_owned(),
                auth: Some("Basic dUB4OnA6dw==".to_owned()),
            }
        );
    }

    #[tokio::test]
    async fn a_client_keeps_the_way_out_it_was_built_for_and_no_proxy_credentials_reach_a_server() {
        let _turn = ONE_AT_A_TIME.lock().await;
        // the app installs one at start; another test may have already done it here
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (address, proxy) = stand_in(Speaks::Http).await;
        let (server, mut heard) = keeps_alive_hearing().await;
        let page = format!("http://{server}/");
        choose(Some(parsed(&format!("http://{address}"))));
        let client = client();
        client
            .get(&page)
            .send()
            .await
            .expect("the page, straight from the server");

        choose(Some(parsed(&format!("http://u:p@{address}")).past("")));
        let sent = client.get(&page).send().await;
        assert!(sent.is_ok());
        let heads = tokio::time::timeout(Duration::from_secs(5), async {
            [heard.recv().await, heard.recv().await]
        })
        .await
        .expect("both requests reached the server")
        .map(Option::unwrap_or_default);
        assert!(!proxy.is_finished());
        assert!(
            heads
                .iter()
                .all(|head| !head.to_ascii_lowercase().contains("proxy-authorization"))
        );
    }

    #[tokio::test]
    async fn a_kept_client_lets_go_of_its_open_connections_once_the_way_out_changes() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (address, proxy) = stand_in(Speaks::Http).await;
        let page = format!("http://{}/", keeps_alive().await);
        choose(Some(parsed(&format!("http://{address}"))));
        let http = Http::new(client);
        http.get(&page)
            .send()
            .await
            .expect("the page, straight from the server");

        choose(Some(parsed(&format!("http://{address}")).past("")));
        let (sent, answered) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(http.get(&page).send(), proxy)
        })
        .await
        .expect("the request went through the proxy");
        let (asked, _far) = answered.expect("the proxy answered");
        assert_eq!(asked.to, page);
        assert!(sent.is_ok());
    }

    #[tokio::test]
    async fn a_client_built_while_a_proxy_is_chosen_is_built_again_for_it() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (address, proxy) = stand_in(Speaks::Http).await;
        let page = format!("http://{}/", keeps_alive().await);
        let chosen = parsed(&format!("http://{address}")).past("");
        let first = std::sync::Once::new();
        choose(None);
        let http = Http::new(move || {
            let built = client();
            first.call_once(|| choose(Some(chosen.clone())));
            built
        });
        let (sent, answered) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(http.get(&page).send(), proxy)
        })
        .await
        .expect("the request went through the proxy");
        let (asked, _far) = answered.expect("the proxy answered");
        assert_eq!(asked.to, page);
        assert!(sent.is_ok());
    }

    #[tokio::test]
    async fn nothing_gets_through_nowhere_not_even_to_this_machine() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let _ = rustls::crypto::ring::default_provider().install_default();
        let server = keeps_alive().await;
        choose(Some(Proxy::nowhere()));
        let sent = client().get(format!("http://{server}/")).send().await;
        let opened = connect("127.0.0.1", server.port()).await;
        assert!(sent.is_err());
        assert!(opened.is_err());
    }

    #[tokio::test]
    async fn behind_an_https_proxy_the_network_is_back_once_the_proxy_answers() {
        let proxy = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let gone = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let https = |listener: &TcpListener| {
            let port = listener.local_addr().expect("its address").port();
            Route::new(
                None,
                Url::parse(&format!("https://127.0.0.1:{port}")).ok(),
                "",
            )
        };
        let (answering, silent) = (https(&proxy), https(&gone));
        drop(gone);
        assert!(reaches(&answering, "music.example", 443).await);
        assert!(!reaches(&silent, "music.example", 443).await);
    }

    #[tokio::test]
    async fn an_https_proxy_lets_no_raw_connection_out() {
        let destination = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let port = destination.local_addr().expect("its address").port();
        let uri: Uri = format!("https://127.0.0.1:{port}/")
            .parse()
            .expect("an address");
        let proxy = Matcher::builder()
            .https("https://proxy.invalid:3128")
            .build()
            .intercept(&uri)
            .expect("the https proxy");
        let opened = through(&proxy, uri, "127.0.0.1", port).await;
        let reached = tokio::time::timeout(Duration::from_millis(200), destination.accept()).await;
        assert!(opened.is_err());
        assert!(reached.is_err());
    }

    #[tokio::test]
    async fn the_environment_way_out_passes_by_the_chosen_proxy() {
        let _turn = ONE_AT_A_TIME.lock().await;
        choose(Some(Proxy::nowhere()));
        let destination = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let port = destination.local_addr().expect("its address").port();
        // The environment's way is this machine's own: one that sends this address to a proxy
        // leaves nothing here to tell apart.
        let uri = super::destination("https", "127.0.0.1", port).expect("an address");
        if ENVIRONMENT.intercept(&uri).is_some() {
            return;
        }
        let (by_environment, accepted) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(
                reachable_by_environment("127.0.0.1", port),
                destination.accept()
            )
        })
        .await
        .expect("reached the environment's way");
        assert!(by_environment && accepted.is_ok());
        assert!(!reachable("127.0.0.1", port).await);
    }

    #[tokio::test]
    async fn a_window_is_handed_the_proxy_its_page_takes_with_its_credentials() {
        let _turn = ONE_AT_A_TIME.lock().await;
        choose(Some(parsed("http://u%40x:p@proxy.example:3128")));
        let proxy = proxy_for("https://accounts.example/sign-in");
        let local = proxy_for("http://192.168.1.2:8096/");
        assert_eq!(
            proxy.map(String::from),
            Some("http://u%40x:p@proxy.example:3128/".to_owned())
        );
        assert_eq!(local, None);
    }

    #[tokio::test]
    async fn what_the_proxy_leaves_alone_is_reached_directly() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Socks5).await;
        choose(Some(parsed(&format!("socks5h://{address}"))));
        let destination = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let port = destination.local_addr().expect("its address").port();
        let (opened, accepted) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(connect("127.0.0.1", port), destination.accept())
        })
        .await
        .expect("reached directly");
        assert!(opened.is_ok() && accepted.is_ok());
        assert!(!proxy.is_finished());
        proxy.abort();
    }

    #[tokio::test]
    async fn a_web_socket_goes_through_the_proxy_on_the_port_its_scheme_names() {
        let _turn = ONE_AT_A_TIME.lock().await;
        let (address, proxy) = stand_in(Speaks::Socks5).await;
        choose(Some(parsed(&format!("socks5h://{address}"))));
        let (opened, (asked, accepted)) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(websocket("ws://music.example/socket"), async {
                let (asked, far) = proxy.await.expect("the proxy answered");
                (asked, tokio_tungstenite::accept_async(far).await)
            })
        })
        .await
        .expect("the web socket reached the proxy");
        assert_eq!(asked.to, "music.example:80");
        assert!(opened.is_ok() && accepted.is_ok());
    }
}
