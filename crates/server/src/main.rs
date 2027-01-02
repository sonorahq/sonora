//! Starts the headless Sonora server that serves the PWA, this computer's audio files and the
//! playback session every client shares. It also has one-shot commands to sign a source in or
//! out in the backend, so clients only ever present the server token.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use clap::Parser;
use music::features::Streams;
use music::{MusicProvider as _, SignIn, Track};
use ring::rand::{SecureRandom as _, SystemRandom};
use server::sources::{SourceAction, SourceStatus, Sources};
use server_core::Session;
use subsonic::SubsonicProvider;
use tokio::net::TcpListener;

use server::{Config, serve};

/// Long enough for one listening session, short enough that a leaked link outlives no one by much.
const STREAM_TTL: Duration = Duration::from_secs(6 * 60 * 60);
/// Cookie header for a signed-in YouTube Music account.
const YOUTUBE_COOKIES: &str = "SONORA_YOUTUBE_COOKIES";
/// Path to a file holding that Cookie header, for a `.env` or service unit.
const YOUTUBE_COOKIE_FILE: &str = "SONORA_YOUTUBE_COOKIE_FILE";

#[derive(Parser)]
struct Args {
    /// Folder whose audio files the server lists and streams. Required when serving.
    #[arg(long)]
    root: Option<PathBuf>,
    /// Address to listen on. Loopback keeps the server off every other interface.
    #[arg(long, default_value = "127.0.0.1")]
    bind: IpAddr,
    /// Port to listen on.
    #[arg(long, default_value_t = 8080)]
    port: u16,
    /// Require `Authorization: Bearer <token>` on the API. Without it the API is open to whoever
    /// can reach the port.
    #[arg(long)]
    token: Option<String>,
    /// SQLite file where the server keeps its queue. Separate from the desktop app's database.
    #[arg(long)]
    state: Option<PathBuf>,
    /// Seconds a playing session lasts without a client heartbeat before pausing itself.
    #[arg(long, default_value_t = 15)]
    grace: u64,
    /// Subsonic or Navidrome server address. The username and password come from
    /// SONORA_SUBSONIC_USER and SONORA_SUBSONIC_PASSWORD so they stay out of the process list.
    #[arg(long)]
    subsonic: Option<String>,
    /// Sign in to a source in the backend and exit, such as `youtube`, `spotify`, `tidal`,
    /// `subsonic`, `jellyfin`, `plex`, `soundcloud`, `deezer` or `apple`.
    #[arg(long, value_name = "SOURCE")]
    login: Option<String>,
    /// With `--login`, start the source as a guest instead of signing in with the browser.
    #[arg(long)]
    guest: bool,
    /// File holding the Cookie header for `--login`, instead of opening the browser sign-in.
    #[arg(long, value_name = "PATH")]
    cookies_file: Option<PathBuf>,
    /// Remove a source's stored backend sign-in and exit.
    #[arg(long, value_name = "SOURCE")]
    logout: Option<String>,
    /// Server address for a credentials source such as Subsonic or Jellyfin.
    #[arg(long, value_name = "URL")]
    server: Option<String>,
    /// Username for a credentials source.
    #[arg(long)]
    username: Option<String>,
    /// Password for a credentials source.
    #[arg(long)]
    password: Option<String>,
}

#[tokio::main]
async fn main() -> Result<()> {
    env_logger::init();
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let args = Args::parse();
    let env = dotenv();
    let state = state_path(args.state.clone());
    let sources = Arc::new(Sources::all(&state));

    if let Some(source) = args.login.as_deref() {
        return login_source(&sources, source, &args, &env).await;
    }
    if let Some(source) = args.logout.as_deref() {
        return logout_source(&sources, source).await;
    }
    if args.guest || args.cookies_file.is_some() {
        log::warn!("server: --guest and --cookies-file only work together with --login");
    }

    let root_arg = args
        .root
        .as_deref()
        .context("--root is required when serving")?;
    let argument_root = std::fs::canonicalize(root_arg)
        .with_context(|| format!("cannot open the library folder {}", root_arg.display()))?;
    let store = Arc::new(server::store::LibraryStore::open(state.clone()));
    let root = match store.library_root() {
        Ok(Some(saved)) => match std::fs::canonicalize(&saved) {
            Ok(path) if path.is_dir() => path,
            _ => {
                log::warn!(
                    "server: the saved library folder {saved} is gone; using {}",
                    argument_root.display()
                );
                argument_root
            }
        },
        _ => argument_root,
    };
    if !args.bind.is_loopback() && args.token.is_none() {
        log::warn!(
            "server: listening on {} without a token; anyone who can reach it can read the library",
            args.bind
        );
    }

    sources.restore().await;
    apply_env_youtube(&sources, &env).await;
    let (streams, subsonic_tracks) = match args.subsonic.as_deref() {
        Some(server) => {
            let (streams, tracks) = subsonic_library(server, &env).await?;
            (Some(streams), tracks)
        }
        None => (None, Vec::new()),
    };
    let covers = state
        .parent()
        .map(|folder| folder.join("covers"))
        .unwrap_or_else(|| std::env::temp_dir().join("sonora-server").join("covers"));
    let mut provider_tracks = subsonic_tracks.clone();
    provider_tracks.extend(sources.tracks());
    let mut library = server::library::scan(&root, &covers, &provider_tracks)
        .with_context(|| format!("cannot scan the library folder {}", root.display()))?;
    if let Ok(stations) = store.radio_stations() {
        for station in stations {
            library.tracks.push(station.track());
        }
    }
    let session = Arc::new(Session::open_at(state, Duration::from_secs(args.grace)));
    let catalog = Arc::new(Mutex::new(library));
    session.set_library(
        catalog
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .tracks
            .clone(),
    );
    let mut secret = vec![0u8; 32];
    SystemRandom::new()
        .fill(&mut secret)
        .map_err(|_| anyhow::anyhow!("cannot generate the signing secret"))?;
    let listener = TcpListener::bind((args.bind, args.port))
        .await
        .with_context(|| format!("cannot listen on {}:{}", args.bind, args.port))?;
    let addr = listener
        .local_addr()
        .context("cannot read the listening address")?;
    log::info!("server: serving {} at http://{addr}/", root.display());
    let updates = Arc::new(tokio::sync::watch::channel(0u64).0);
    let clients = Arc::new(server::clients::Clients::new(updates.clone()));
    let owner = Arc::new(Mutex::new(None));
    let sessions = server::sessions::Sessions::new(
        session.clone(),
        catalog.clone(),
        Some(sources.clone()),
        owner.clone(),
        updates.clone(),
    );
    let equalizer = store.equalizer().unwrap_or_default();
    let config = Arc::new(Config {
        root: Arc::new(Mutex::new(root)),
        equalizer: Arc::new(Mutex::new(server::equalizer_writer(&equalizer))),
        covers,
        library: catalog,
        store,
        token: args.token,
        secret,
        ttl: STREAM_TTL,
        streams,
        provider_tracks: subsonic_tracks,
        capture: Some(local::playback_factory()),
        sources: Some(sources),
        owner,
        clients,
        sessions: Some(sessions),
        updates,
    });
    serve(listener, config, session).await;
    Ok(())
}

/// The SQLite file shared by the server, its queue and backend source accounts.
fn state_path(state: Option<PathBuf>) -> PathBuf {
    state.unwrap_or_else(|| {
        dirs::data_local_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("sonora-server")
            .join("state.sqlite")
    })
}

/// Signs one source in and keeps the result in the backend, then exits.
async fn login_source(
    sources: &Sources,
    source: &str,
    args: &Args,
    env: &HashMap<String, String>,
) -> Result<()> {
    let kind = sources
        .sign_in_kind(source)
        .with_context(|| format!("unknown source {source}"))?;
    let action = match args.guest {
        true => SourceAction::Guest,
        false => match kind {
            "credentials" => {
                let prefix = format!("SONORA_{}_", source.to_uppercase().replace('-', "_"));
                let server = args
                    .server
                    .clone()
                    .or_else(|| env.get(&format!("{prefix}SERVER")).cloned())
                    .with_context(|| format!("--server is required for {source}"))?;
                let username = args
                    .username
                    .clone()
                    .or_else(|| env.get(&format!("{prefix}USERNAME")).cloned())
                    .unwrap_or_default();
                let password = args
                    .password
                    .clone()
                    .or_else(|| env.get(&format!("{prefix}PASSWORD")).cloned())
                    .unwrap_or_default();
                SourceAction::Credentials {
                    server,
                    username,
                    password,
                }
            }
            "cookie" => {
                let prefix = format!("SONORA_{}_COOKIES", source.to_uppercase().replace('-', "_"));
                let secret = match args.cookies_file.as_deref() {
                    Some(path) => {
                        let body = std::fs::read_to_string(path).with_context(|| {
                            format!("cannot read the cookie file {}", path.display())
                        })?;
                        if body.trim().is_empty() {
                            bail!("the cookie file {} is empty", path.display());
                        }
                        body
                    }
                    None => match env.get(&prefix).cloned() {
                        Some(secret) => secret,
                        None => browser_login(sources, source)?,
                    },
                };
                SourceAction::Secret { secret }
            }
            _ => SourceAction::Default,
        },
    };
    let status = sources.act(source, action).await?;
    print_status(&status);
    println!("Restart the running Sonora server to use this sign-in.");
    Ok(())
}

/// Removes one source's stored backend sign-in and exits.
async fn logout_source(sources: &Sources, source: &str) -> Result<()> {
    let status = sources.act(source, SourceAction::Disconnect).await?;
    print_status(&status);
    Ok(())
}

/// Opens the provider's sign-in page in a native browser window and waits for its cookie header.
/// The window runs the platform event loop on the main thread, so a terminal sign-in needs no
/// manual Cookie extraction. Closing the window cancels the sign-in.
fn browser_login(sources: &Sources, source: &str) -> Result<String> {
    let sign_in = sources
        .web_sign_in(source)
        .with_context(|| format!("{source} has no browser sign-in"))?;
    let label = match source {
        "youtube" => "YouTube Music",
        "soundcloud" => "SoundCloud",
        "deezer" => "Deezer",
        "apple" => "Apple Music",
        other => other,
    };
    let title = format!("Sign in to {label}");
    let target = webview::Target {
        url: sign_in.url.to_owned(),
        landing: sign_in.landing.to_owned(),
        domain: sign_in.domain.to_owned(),
        proof: sign_in.proof.iter().map(ToString::to_string).collect(),
        title,
        agent: sign_in.agent.map(str::to_owned),
        script: None,
        style: sign_in.style.map(str::to_owned),
        shown: true,
        sign_in: true,
    };
    eprintln!(
        "Opening a browser window for {label} sign-in. Finish signing in there; the window closes by itself."
    );
    let env_name = format!("SONORA_{}_COOKIES", source.to_uppercase().replace('-', "_"));
    match webview::sign_in_blocking(target).with_context(|| {
        format!("cannot open the sign-in window; pass --cookies-file or set {env_name} instead")
    })? {
        Some(header) => Ok(header),
        None => bail!("the sign-in window closed before finishing"),
    }
}

/// Signs in YouTube from `.env`/process variables when no authenticated sign-in is stored yet.
async fn apply_env_youtube(sources: &Sources, env: &HashMap<String, String>) {
    let secret = match youtube_secret(env) {
        Ok(Some(secret)) => secret,
        Ok(None) => return,
        Err(error) => {
            log::warn!("server: cannot read YouTube cookies from the environment: {error:#}");
            return;
        }
    };
    let already_signed_in = sources
        .statuses()
        .into_iter()
        .any(|status| status.id == "youtube" && status.connected && !status.guest);
    if already_signed_in {
        return;
    }
    match sources
        .act("youtube", SourceAction::Secret { secret })
        .await
    {
        Ok(status) => log::info!(
            "server: youtube signed in from the environment with {} tracks",
            status.tracks
        ),
        Err(error) => log::warn!("server: cannot sign in YouTube from the environment: {error:#}"),
    }
}

/// The Cookie header from the process environment or the `.env` file, in that order.
fn youtube_secret(env: &HashMap<String, String>) -> Result<Option<String>> {
    if let Some(secret) = setting(env, YOUTUBE_COOKIES) {
        return Ok(Some(secret));
    }
    if let Some(path) = setting(env, YOUTUBE_COOKIE_FILE) {
        let body = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {YOUTUBE_COOKIE_FILE} at {path}"))?;
        if body.trim().is_empty() {
            bail!("{YOUTUBE_COOKIE_FILE} is empty");
        }
        return Ok(Some(body));
    }
    Ok(None)
}

/// Prints one source's backend status in a human-readable CLI line.
fn print_status(status: &SourceStatus) {
    if !status.connected {
        println!("{}: disconnected", status.id);
    } else if status.guest {
        println!(
            "{}: connected as guest ({} tracks)",
            status.id, status.tracks
        );
    } else {
        println!(
            "{}: connected as {} ({} tracks)",
            status.id,
            status.account.as_deref().unwrap_or("account"),
            status.tracks
        );
    }
}

/// Values from `.env` in the current directory, when there is one. Process environment wins.
fn dotenv() -> HashMap<String, String> {
    let path = std::env::current_dir()
        .map(|cwd| cwd.join(".env"))
        .unwrap_or_else(|_| PathBuf::from(".env"));
    std::fs::read_to_string(path)
        .map(|text| parse_env(&text))
        .unwrap_or_default()
}

/// Parses simple `KEY=value` lines, optional `export` prefix, comments and single/double quotes.
fn parse_env(text: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((key, raw_value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            continue;
        }
        let raw_value = raw_value.trim();
        let value = unquote(raw_value);
        values.insert(key.to_owned(), value);
    }
    values
}

fn unquote(raw: &str) -> String {
    if raw.len() >= 2 {
        let bytes = raw.as_bytes();
        let (first, last) = (bytes[0], bytes[raw.len() - 1]);
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            return raw[1..raw.len() - 1].to_owned();
        }
    }
    raw.to_owned()
}

/// One setting from the process environment, falling back to `.env`, trimmed and empty as absent.
fn setting(env: &HashMap<String, String>, key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .or_else(|| env.get(key).cloned())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Signs in to a Subsonic server and reads its whole library, with the capability that proxies
/// a track's bytes to the browser.
async fn subsonic_library(
    server: &str,
    env: &HashMap<String, String>,
) -> Result<(Arc<dyn Streams>, Vec<Track>)> {
    let username = setting(env, "SONORA_SUBSONIC_USER")
        .context("SONORA_SUBSONIC_USER must name the Subsonic account")?;
    let password = setting(env, "SONORA_SUBSONIC_PASSWORD")
        .context("SONORA_SUBSONIC_PASSWORD must hold the Subsonic password")?;
    let provider = SubsonicProvider::new();
    let (_sender, input) = tokio::sync::mpsc::unbounded_channel();
    let prompt: music::PromptSink = Arc::new(|_| {});
    let session = provider
        .sign_in(
            SignIn::Credentials {
                server: server.to_owned(),
                username,
                password,
                name: None,
            },
            prompt,
            input,
        )
        .await
        .context("cannot sign in to the Subsonic server")?;
    let streams = session
        .features
        .get::<dyn Streams>()
        .context("the Subsonic session offers no browser streams")?;
    let tracks = session
        .api
        .all_tracks()
        .await
        .context("cannot read the Subsonic library")?;
    log::info!(
        "server: {} tracks read from the Subsonic server",
        tracks.len()
    );
    Ok((streams, tracks))
}

#[cfg(test)]
mod tests {
    use super::parse_env;

    #[test]
    fn dotenv_reads_quotes_export_and_comments() {
        let env = parse_env(
            "# backend secrets\nexport SONORA_YOUTUBE_COOKIES=\"SAPISID=abc; SID=def\"\n\
             SONORA_YOUTUBE_COOKIE_FILE='cookies.txt'\nnot a setting\n=ignored\n",
        );
        assert_eq!(
            env.get("SONORA_YOUTUBE_COOKIES"),
            Some(&"SAPISID=abc; SID=def".to_owned())
        );
        assert_eq!(
            env.get("SONORA_YOUTUBE_COOKIE_FILE"),
            Some(&"cookies.txt".to_owned())
        );
        assert_eq!(env.len(), 2);
    }
}
