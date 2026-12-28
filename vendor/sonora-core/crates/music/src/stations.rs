//! Lists of internet radio stations as other players share them, `.m3u` and `.pls` files, and
//! what a station says it plays. It also tells a station the listener picked from one another
//! listener shared, which may not reach into this listener's network.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use anyhow::Result;
use reqwest::redirect::Policy;
use reqwest::{Client, Url};
use sound::radio::{self, Fence, Tuned};

use crate::fitted;
use crate::picture::{self, PublicOnly};
use crate::{RadioStation, StationDraft, Track, tls};

/// What a station's note puts between the artist and the title, by the convention most follow.
const ARTIST_TITLE: &str = " - ";
/// The last part of names that only mean something on a home or office network.
const HOME_NAMES: [&str; 7] = [
    "arpa",
    "home",
    "internal",
    "lan",
    "local",
    "localdomain",
    "localhost",
];

/// The addresses of the stations other listeners shared since the app started.
static SHARED: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(RwLock::default);
/// Connects only to public addresses. `None` when it cannot be built, and then no shared station
/// plays.
static GUARDED: LazyLock<Option<Client>> = LazyLock::new(|| {
    radio::patient(tls::preconfigure(Client::builder()))
        .redirect(Policy::none())
        .dns_resolver(Arc::new(PublicOnly))
        .build()
        .inspect_err(|error| log::error!("stations: cannot build the client: {error}"))
        .ok()
});

/// Whether the station at `address` can play for people elsewhere. One on this machine, on the
/// network around it or on a server the listener signed in to cannot.
pub fn is_open(address: &str) -> bool {
    let address = address.trim();
    address.len() <= picture::LONGEST
        && Url::parse(address).is_ok_and(|url| {
            let host = url.host_str().unwrap_or_default().trim_end_matches('.');
            let home = match host.rsplit_once('.') {
                Some((_, last)) => HOME_NAMES.contains(&last),
                None => !host.starts_with('['),
            };
            !home && picture::is_foreign(&url)
        })
}

/// Notes that another listener shared the station at `address`, so [`tune`] keeps it to public
/// addresses until the app closes, even when the listener keeps the same station.
pub fn note_shared(address: &str) {
    SHARED
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(address.trim().to_owned());
}

/// Whether another listener shared the station at `address`.
pub fn is_shared(address: &str) -> bool {
    SHARED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(address.trim())
}

/// Tunes in to the station at `address`, which is held to public addresses when another listener
/// shared it.
pub async fn tune(address: &str) -> Result<Tuned> {
    let fence: Option<Fence> = match is_shared(address) {
        true => Some(|request| Box::pin(picture::follow(request, None, GUARDED.as_ref(), true))),
        false => None,
    };
    radio::tune(address, fence).await
}

/// The stations an `.m3u`, `.m3u8` or `.pls` file lists. An `#EXTINF` line names the stream
/// after it and may carry its logo as `tvg-logo`, and a `.pls` file names each `FileN` with
/// its `TitleN`. A stream with no name is named after its address.
pub fn read_list(text: &str) -> Vec<StationDraft> {
    let text = text.trim_start_matches('\u{feff}');
    match text
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("[playlist]")
    {
        true => read_pls(text),
        false => read_m3u(text),
    }
}

/// The host of a web address without its `www.`, which is all a station's card has room for.
pub fn host(address: &str) -> Option<&str> {
    let rest = address.split_once("://").map_or(address, |(_, rest)| rest);
    let host = rest.split(['/', '?', '#', ':']).next()?.trim();
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

/// The track `station` shows while it says it plays `title`: the song as the name, its artist
/// where the note follows `Artist - Title`, and the station where the album goes, so it stays in
/// sight. A note that only names the station, or nothing, leaves the station as it is.
pub fn on_air(station: &Track, title: &str) -> Track {
    let title = title.trim();
    if title.is_empty() || title.eq_ignore_ascii_case(station.name.trim()) {
        return station.clone();
    }
    let (artists, name) = match title.split_once(ARTIST_TITLE) {
        Some((artist, song)) if !artist.trim().is_empty() && !song.trim().is_empty() => {
            (artist.trim().to_owned(), song.trim().to_owned())
        }
        _ => (String::new(), title.to_owned()),
    };
    Track {
        name,
        artists: artists.into(),
        album: station.name.as_str().into(),
        ..station.clone()
    }
}

/// An extended `.m3u` file of `stations`, which other players and Sonora read back alike. A logo
/// that only lives on this computer is left out.
pub fn write_list(stations: &[RadioStation]) -> String {
    let mut list = String::from("#EXTM3U\n");
    for station in stations {
        let logo = station
            .cover
            .as_deref()
            .filter(|cover| cover.starts_with("http://") || cover.starts_with("https://"));
        let name = station.name.replace(['\n', '\r'], " ");
        match logo {
            Some(logo) => list.push_str(&format!(
                "#EXTINF:-1 tvg-logo=\"{}\",{name}\n",
                logo.replace('"', "%22")
            )),
            None => list.push_str(&format!("#EXTINF:-1,{name}\n")),
        }
        list.push_str(station.address.trim());
        list.push('\n');
    }
    list
}

/// A `.pls` file of `stations`, for a listener who saves the list under that name.
pub fn write_pls(stations: &[RadioStation]) -> String {
    let mut list = String::from("[playlist]\n");
    for (index, station) in stations.iter().enumerate() {
        let number = index + 1;
        let name = station.name.replace(['\n', '\r'], " ");
        list.push_str(&format!("File{number}={}\n", station.address.trim()));
        list.push_str(&format!("Title{number}={name}\nLength{number}=-1\n"));
    }
    list.push_str(&format!("NumberOfEntries={}\nVersion=2\n", stations.len()));
    list
}

fn read_m3u(text: &str) -> Vec<StationDraft> {
    let mut stations = Vec::new();
    let mut pending: Option<(String, Option<String>)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            let (attributes, name) = split_info(info);
            pending = Some((name.trim().to_owned(), attribute(attributes, "tvg-logo")));
            continue;
        }
        if line.is_empty() || line.starts_with('#') || !on_web(line) {
            continue;
        }
        let (name, cover) = pending.take().unwrap_or_default();
        stations.push(draft(name, line, cover));
    }
    stations
}

fn read_pls(text: &str) -> Vec<StationDraft> {
    let entries: Vec<(String, String)> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    entries
        .iter()
        .filter_map(|(key, address)| {
            let number = key.strip_prefix("file")?;
            on_web(address).then_some((number, address))
        })
        .map(|(number, address)| {
            let title = format!("title{number}");
            let name = entries
                .iter()
                .find(|(key, _)| *key == title)
                .map(|(_, name)| name.clone())
                .unwrap_or_default();
            draft(name, address, None)
        })
        .collect()
}

/// Whether `address` is on the web, the only kind a station streams from or has a website at.
pub fn on_web(address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn draft(name: String, address: &str, cover: Option<String>) -> StationDraft {
    let mut name = match name.is_empty() {
        true => address.to_owned(),
        false => name,
    };
    fitted::name(&mut name);
    StationDraft {
        name,
        address: address.to_owned(),
        homepage: None,
        cover: cover.filter(|cover| on_web(cover)),
    }
}

/// An `#EXTINF` line's attributes and name, split at the first comma outside the quotes of an
/// attribute, since a logo's address may hold a comma of its own.
fn split_info(info: &str) -> (&str, &str) {
    let mut quoted = false;
    for (at, character) in info.char_indices() {
        match character {
            '"' => quoted = !quoted,
            ',' if !quoted => return (&info[..at], &info[at + 1..]),
            _ => {}
        }
    }
    (info, "")
}

/// The value of `key="value"` among the attributes of an `#EXTINF` line.
fn attribute(attributes: &str, key: &str) -> Option<String> {
    let start = attributes.find(&format!("{key}=\""))? + key.len() + 2;
    let rest = &attributes[start..];
    let value = &rest[..rest.find('"')?];
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::time::Duration;

    use reqwest::dns::{Name, Resolve, Resolving};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn only_a_station_on_the_web_is_open_to_others() {
        for open in [
            "http://ice1.somafm.com/groovesalad-128-mp3",
            " https://1.1.1.1:8000/live ",
            "http://[2606:4700::1111]/live",
        ] {
            assert!(is_open(open), "{open}");
        }
        for shut in [
            "http://127.0.0.1:8000/",
            "http://192.168.1.1/reboot",
            "http://[fd00::1]/",
            "http://localhost:631/",
            "http://nas:8000/live",
            "http://radio.lan/live",
            "http://radio.home.arpa./live",
            "file:///etc/passwd",
            "",
        ] {
            assert!(!is_open(shut), "{shut}");
        }
    }

    #[tokio::test]
    async fn a_shared_station_never_reaches_this_machine() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}/live", listener.local_addr().unwrap());
        note_shared(&address);
        assert!(tune(&address).await.is_err());
        let asked = tokio::time::timeout(Duration::from_millis(200), listener.accept());
        assert!(asked.await.is_err());
    }

    /// The client of a shared station, for which every name leads to this machine.
    static OUTSIDE: LazyLock<Option<Client>> = LazyLock::new(|| {
        tls::preconfigure(Client::builder())
            .redirect(Policy::none())
            .dns_resolver(Arc::new(Here))
            .build()
            .ok()
    });

    /// Resolves every name to this machine.
    struct Here;

    impl Resolve for Here {
        fn resolve(&self, _: Name) -> Resolving {
            let here = SocketAddr::from(([127, 0, 0, 1], 0));
            Box::pin(async move { Ok(Box::new(std::iter::once(here)) as _) })
        }
    }

    /// Serves a redirect at `/moved` and a playlist everywhere else, both naming a private
    /// address, and keeps the first line of every request.
    async fn serve() -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0; 2048];
                let read = stream.read(&mut request).await.unwrap_or_default();
                let request = String::from_utf8_lossy(&request[..read]).into_owned();
                let line = request.lines().next().unwrap_or_default().to_owned();
                let inside = format!("http://127.0.0.1:{port}/secret");
                let (head, body) = match line.contains("/moved") {
                    true => (format!("302 Found\r\nLocation: {inside}"), String::new()),
                    false => ("200 OK\r\nContent-Type: audio/x-mpegurl".to_owned(), inside),
                };
                let length = body.len();
                let answer = format!(
                    "HTTP/1.1 {head}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
                seen.lock().unwrap().push(line);
                stream.write_all(answer.as_bytes()).await.ok();
            }
        });
        (port, asked)
    }

    /// A station can point elsewhere by a redirect or a playlist, and neither leads past the fence.
    #[tokio::test]
    async fn a_fenced_station_leads_nowhere_the_fence_forbids() {
        let (port, asked) = serve().await;
        let fence: Fence =
            |request| Box::pin(picture::follow(request, None, OUTSIDE.as_ref(), true));
        for (host, path) in [
            ("127.0.0.1", "secret"),
            ("outside.test", "moved"),
            ("outside.test", "list.m3u"),
        ] {
            let address = format!("http://{host}:{port}/{path}");
            assert!(
                radio::tune(&address, Some(fence)).await.is_err(),
                "{address}"
            );
        }
        let asked = asked.lock().unwrap();
        assert_eq!(*asked, ["GET /moved HTTP/1.1", "GET /list.m3u HTTP/1.1"]);
    }
}
