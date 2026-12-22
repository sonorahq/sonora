//! Lists of internet radio stations as other players share them, `.m3u` and `.pls` files, and
//! what a station says it plays.

use crate::{RadioStation, StationDraft, Track};

/// What a station's note puts between the artist and the title, by the convention most follow.
const ARTIST_TITLE: &str = " - ";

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
pub(crate) fn on_web(address: &str) -> bool {
    let lower = address.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn draft(name: String, address: &str, cover: Option<String>) -> StationDraft {
    let name = match name.is_empty() {
        true => address.to_owned(),
        false => name,
    };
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
