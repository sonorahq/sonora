//! What the page of an album shows beside its songs: its other versions and more by the artist.

use anyhow::{Context as _, Result};
use music::{Album, AlbumCatalogue, ItemId, ReleaseType, SUGGESTIONS, editions};
use serde_json::{Value, json};
use ytmusic::nav::Nav as _;
use ytmusic::{AlbumKind, Client, YtMusic, parse};

use crate::{genres, wire};

/// The shelf of an album page with its other versions. The client reads every page in English.
const OTHER_VERSIONS: &str = "Other versions";

/// The other versions of an album and more by the artist it is from. YouTube Music names some
/// versions on the album's own page, mostly the clean or explicit twin its discographies leave
/// out, and the names in the discography tell the rest. A failed read of either only costs what it
/// holds, and nothing read at all is an error, so the catalog does not keep an empty page.
pub async fn catalogue(
    api: &YtMusic,
    album_id: &str,
    artist_id: Option<&str>,
) -> Result<AlbumCatalogue> {
    let (page, releases) = tokio::join!(
        api.execute("browse", Client::Music, json!({ "browseId": album_id })),
        async {
            match artist_id {
                Some(artist_id) => releases(api, artist_id).await.map(Some),
                None => Ok(None),
            }
        },
    );
    let (page, releases) = match (page, releases) {
        (Err(error), Ok(None)) => {
            return Err(error).context("cannot read the versions of the album");
        }
        (Err(_), Err(error)) => return Err(error),
        pair => pair,
    };
    let page = page.unwrap_or_else(|error| {
        log::warn!("youtube: cannot read the versions of album {album_id}: {error:#}");
        Value::Null
    });
    let releases = releases.unwrap_or_else(|error| {
        log::warn!("youtube: cannot read more by the artist of album {album_id}: {error:#}");
        None
    });
    let id = ItemId::provider(album_id);
    Ok(arrange(&id, &page, releases.unwrap_or_default()))
}

/// Every release of an artist. The artist page stands in for a discography that fails or is
/// empty, since it holds ten albums and ten singles of its own.
async fn releases(api: &YtMusic, artist_id: &str) -> Result<Vec<Album>> {
    let releases = match api.discography(artist_id).await {
        Ok(releases) if !releases.is_empty() => releases,
        read => {
            if let Err(error) = read {
                log::warn!("youtube: cannot read the discography of {artist_id}: {error:#}");
            }
            let artist = api
                .artist(artist_id)
                .await
                .with_context(|| format!("cannot load more from artist {artist_id}"))?;
            artist.albums.into_iter().chain(artist.singles).collect()
        }
    };
    Ok(releases.into_iter().map(wire::album).collect())
}

/// Sorts `releases` and the versions `page` names into the shelves of the album `id`. The rest
/// of the artist's work goes albums first, the way the artist page lists it.
fn arrange(id: &ItemId, page: &Value, mut releases: Vec<Album>) -> AlbumCatalogue {
    let named = other_versions(page);
    for album in named.iter().cloned().chain(shown(id, page)) {
        match releases.iter_mut().find(|listed| listed.id == album.id) {
            Some(listed) => listed.explicit |= album.explicit,
            None => releases.push(album),
        }
    }
    // the cards on the album's page carry no year, which the discography does
    let named = named
        .into_iter()
        .map(|album| {
            let listed = releases.iter().find(|listed| listed.id == album.id);
            listed.cloned().unwrap_or(album)
        })
        .collect();
    let name = releases
        .iter()
        .find(|album| album.id == *id)
        .map_or("", |album| album.name.as_str());
    let mut versions = editions::merged(name, named, editions::versions(&releases, id));
    versions.retain(|album| album.id != *id);

    releases
        .retain(|album| album.id != *id && !versions.iter().any(|version| version.id == album.id));
    let mut also_like = editions::distinct(releases);
    also_like
        .sort_by_key(|album| matches!(album.release_type, ReleaseType::Single | ReleaseType::Ep));
    also_like.truncate(SUGGESTIONS);
    AlbumCatalogue {
        versions,
        also_like,
        similar: Vec::new(),
    }
}

/// The versions the page of an album names itself. Their cards carry no year.
fn other_versions(page: &Value) -> Vec<Album> {
    parse::find_renderers(page, "musicCarouselShelfRenderer")
        .into_iter()
        .filter(|shelf| genres::shelf_title(shelf).as_deref() == Some(OTHER_VERSIONS))
        .flat_map(|shelf| shelf.items(&["contents"]))
        .filter_map(wire::album_card)
        .collect()
}

/// The album `page` is about, as far as finding its versions takes. A clean version needs this,
/// since the discography of its artist leaves it out. Like the cards of a listing it has no
/// number of tracks.
fn shown(id: &ItemId, page: &Value) -> Option<Album> {
    let header = parse::find_renderer(page, "musicResponsiveHeaderRenderer")?;
    let texts = || {
        header
            .runs(&["subtitle"])
            .iter()
            .filter_map(|run| run.str_at(&["text"]))
    };
    Some(wire::album(ytmusic::Album {
        browse_id: id.as_str().to_owned(),
        playlist_id: None,
        title: header.run_text(&["title"])?,
        artists: Vec::new(),
        kind: texts()
            .find_map(parse::album_kind)
            .unwrap_or(AlbumKind::Album),
        year: texts().find_map(ytmusic::util::parse_year),
        track_count: None,
        explicit: parse::explicit(header),
        thumbnails: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(id: &str, name: &str, year: i32, release_type: ReleaseType) -> Album {
        Album {
            id: ItemId::provider(id),
            name: name.into(),
            year,
            release_type,
            ..Album::default()
        }
    }

    fn card(id: &str, name: &str, explicit: bool) -> Value {
        let badges = match explicit {
            true => json!([{ "musicInlineBadgeRenderer": {
                "icon": { "iconType": "MUSIC_EXPLICIT_BADGE" }
            } }]),
            false => json!([]),
        };
        json!({ "musicTwoRowItemRenderer": {
            "title": { "runs": [{ "text": name }] },
            "subtitle": { "runs": [{ "text": "Album" }, { "text": " • " }, {
                "text": "Taylor Swift",
                "navigationEndpoint": { "browseEndpoint": { "browseId": "UCswift" } }
            }] },
            "subtitleBadges": badges,
            "navigationEndpoint": { "browseEndpoint": { "browseId": id } }
        } })
    }

    fn shelf(title: &str, cards: Vec<Value>) -> Value {
        json!({ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": {
                "title": { "runs": [{ "text": title }] }
            } },
            "contents": cards
        } })
    }

    fn ids(albums: &[Album]) -> Vec<&str> {
        albums.iter().map(|album| album.id.as_str()).collect()
    }

    /// The clean Midnights, as its page answers, is missing from the discography, so its
    /// explicit twin comes from the page and the 3am Edition from the names.
    #[test]
    fn a_clean_album_finds_its_twin_and_the_editions_of_it() {
        let page = json!({ "contents": [
            { "musicResponsiveHeaderRenderer": {
                "title": { "runs": [{ "text": "Midnights" }] },
                "subtitle": { "runs": [
                    { "text": "Album" }, { "text": " • " }, { "text": "2022" }
                ] }
            } },
            shelf("Other versions", vec![card("MPREb_explicit", "Midnights", true)]),
            shelf("Releases for you", vec![card("MPREb_other", "Golden Hour", false)]),
        ] });
        let releases = vec![
            release("MPREb_single", "Anti-Hero", 2022, ReleaseType::Single),
            release(
                "MPREb_3am",
                "Midnights (3am Edition)",
                2022,
                ReleaseType::Album,
            ),
            release("MPREb_explicit", "Midnights", 2022, ReleaseType::Album),
            release(
                "MPREb_deluxe",
                "Red (Deluxe Edition)",
                2012,
                ReleaseType::Album,
            ),
            release("MPREb_red", "Red", 2012, ReleaseType::Album),
        ];
        let catalogue = arrange(&ItemId::provider("MPREb_clean"), &page, releases);
        assert_eq!(ids(&catalogue.versions), ["MPREb_explicit", "MPREb_3am"]);
        assert!(catalogue.versions[0].explicit);
        assert_eq!(catalogue.versions[0].year, 2022);
        assert_eq!(ids(&catalogue.also_like), ["MPREb_red", "MPREb_single"]);
    }
}
