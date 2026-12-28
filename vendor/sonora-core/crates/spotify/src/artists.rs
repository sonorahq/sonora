use std::collections::{HashMap, HashSet};

use crate::session::Session;
use anyhow::{Context as _, Result};
use futures::{StreamExt as _, stream};
use jiff::civil::Date;
use spotiffi::proto::extended_metadata::{
    Album as AlbumMessage, AlbumGroup, Artist as ArtistMessage, ArtistHeadline, Image,
    RelatedCreators, RelatedEntities, Reputation, VisualIdentity,
};

use crate::{albums, collection, collection::take, wire};
use music::{
    Album, AlbumCatalogue, Artist, ArtistCatalogue, ArtistProfile, ItemId, ReleaseDate,
    SUGGESTIONS, SavedArtist, Track, UpcomingRelease, editions,
};
use spotiffi::proto::extended_metadata::{ExtensionKind, MetadataKey, MetadataPayload};

const ARTIST_PREFIX: &str = "spotify:artist:";
const ALBUM_PREFIX: &str = "spotify:album:";
const UNKNOWN: &str = "Unknown";
const OVERVIEW_RELEASES: usize = 24;
/// How many related releases an album page reads for each one it shows, since several of them can
/// be one album.
const RELATED_SPARE: usize = 3;
/// The most of an artist's releases an album page looks for versions among. Each comes with its
/// whole track list, so a long discography would hold the page up.
const VERSION_LISTING: usize = 100;
/// How many releases of each own group a feed read hydrates in its first round.
const FEED_HEAD: usize = 8;
const ARTIST_OVERVIEW: &[ExtensionKind] = &[
    ExtensionKind::ArtistV4,
    ExtensionKind::VisualIdentity,
    ExtensionKind::OnPlatformReputation,
    ExtensionKind::ArtistHeadline,
];

/// Reads the profile and official ranking before hydrating tracks and releases together.
pub async fn artist(session: &Session, artist_id: &str) -> Result<Artist> {
    let uri = format!("{ARTIST_PREFIX}{artist_id}");
    let requests = [(uri.as_str(), ARTIST_OVERVIEW)];
    let mut data = collection::extended_batch(session, &requests).await?;
    let artist: ArtistMessage = take(&mut data, ExtensionKind::ArtistV4, &uri)
        .context("Spotify omitted the artist metadata")?;
    let audience: Option<Reputation> = take(&mut data, ExtensionKind::OnPlatformReputation, &uri);
    let banner = take::<VisualIdentity>(&mut data, ExtensionKind::VisualIdentity, &uri)
        .and_then(|visual| visual.wide_full_bleed_image)
        .and_then(|image| {
            image
                .instances
                .into_iter()
                .filter_map(|instance| Some((instance.size, instance.flat_file?.cdn_url)))
                .filter(|(_, url)| wire::fetchable(url))
                .max_by_key(|(size, _)| *size)
                .map(|(_, url)| url)
        });
    let profile = profile_from(&artist);
    let releases = release_uris(&artist)
        .into_iter()
        .take(OVERVIEW_RELEASES)
        .collect::<Vec<_>>();
    let promoted = take::<ArtistHeadline>(&mut data, ExtensionKind::ArtistHeadline, &uri)
        .and_then(|headline| headline.release)
        .map(|release| release.uri)
        .filter(|uri| {
            uri.strip_prefix(ALBUM_PREFIX)
                .and_then(spotiffi::id::raw_id)
                .is_some()
        });
    let ranked = ranked_tracks(session, &artist).await;
    let (top_tracks, albums, upcoming_release) =
        overview_cards(session, &ranked, &releases, promoted.as_deref()).await?;
    Ok(Artist {
        name: profile.name,
        cover_large: profile.cover_large,
        banner,
        biography: profile.biography,
        monthly_listeners: audience
            .as_ref()
            .and_then(|stats| audience_count(stats.monthly_listeners)),
        followers: audience
            .and_then(|stats| audience_count(stats.total_established_user_relationships)),
        top_tracks,
        albums,
        upcoming_release,
    })
}

/// Loads the remaining releases after the artist overview appears.
pub async fn catalogue(
    session: &Session,
    artist_id: &str,
    top_tracks: Vec<Track>,
    mut preview: Option<tokio::sync::mpsc::Sender<ArtistCatalogue>>,
) -> Result<ArtistCatalogue> {
    let artist = metadata(session, artist_id).await?;
    let releases = release_uris(&artist);
    let own: HashSet<_> = releases.iter().map(String::as_str).collect();
    let appearances = group_uris(&artist.appears_on_group)
        .filter(|uri| !own.contains(uri.as_str()))
        .collect::<Vec<_>>();
    let uris = releases
        .iter()
        .chain(&appearances)
        .cloned()
        .collect::<Vec<_>>();
    let requests: Vec<_> = uris
        .chunks(albums::ALBUM_BATCH)
        .map(|batch| albums::metadata(session, batch))
        .collect();
    let batches = stream::iter(requests).buffered(2);
    tokio::pin!(batches);
    let mut known = HashMap::new();
    while let Some(batch) = batches.next().await {
        known.extend(batch?);
        if uris.len() > albums::ALBUM_BATCH
            && let Some(preview) = preview.take()
        {
            let _ = preview.try_send(catalogue_from(&releases, &appearances, &known, Vec::new()));
        }
    }
    Ok(catalogue_from(&releases, &appearances, &known, top_tracks))
}

/// Reads the feed releases of several artists in one metadata request per round, one answer per
/// id in order. Spotify lists an artist's own albums, singles and compilations newest first but
/// leaves their dates out of the artist record, so each group is hydrated from its head, `FEED_HEAD`
/// releases at first and twice as many each round, until one older than `since` turns up.
/// Appearances come in no order, so they are hydrated whole and only when `appearances` asks.
pub(crate) async fn releases_since(
    session: &Session,
    artist_ids: &[String],
    since: Date,
    appearances: bool,
) -> Result<Vec<Result<(ArtistCatalogue, bool)>>> {
    let uris: Vec<_> = artist_ids
        .iter()
        .map(|id| format!("{ARTIST_PREFIX}{id}"))
        .collect();
    let mut artists = collection::project(
        session,
        &uris,
        ExtensionKind::ArtistV4,
        uris.len().max(1),
        |_, artist: ArtistMessage| Some(artist),
    )
    .await
    .context("cannot read artist metadata")?;
    let mut feeds: Vec<_> = uris
        .iter()
        .map(|uri| {
            artists
                .remove(uri)
                .map(|artist| Feed::new(&artist, appearances))
        })
        .collect();

    let mut known = HashMap::new();
    let mut head = FEED_HEAD;
    let mut first = true;
    loop {
        let mut wanted = Vec::new();
        for feed in feeds.iter_mut().flatten() {
            for group in feed.groups.iter().filter(|group| !group.done) {
                wanted.extend(group.uris[group.read..].iter().take(head).cloned());
            }
            if first {
                wanted.extend(feed.appearances.iter().cloned());
            }
        }
        if wanted.is_empty() {
            break;
        }
        known.extend(albums::metadata(session, &wanted).await?);
        for feed in feeds.iter_mut().flatten() {
            feed.advance(head, since, &known);
        }
        first = false;
        head *= 2;
    }

    Ok(feeds
        .into_iter()
        .zip(artist_ids)
        .map(|(feed, id)| {
            let feed =
                feed.with_context(|| format!("Spotify omitted the metadata of artist {id}"))?;
            let releases: Vec<_> = feed
                .groups
                .iter()
                .flat_map(|group| &group.uris[..group.read])
                .cloned()
                .collect();
            // Appearances keep every release, since two artists' records can share a title.
            let catalogue = ArtistCatalogue {
                albums: newest_first(releases.iter().filter_map(|uri| known.get(uri).cloned())),
                appears_on: feed
                    .appearances
                    .iter()
                    .filter_map(|uri| known.get(uri).cloned())
                    .collect(),
                ..ArtistCatalogue::default()
            };
            Ok((catalogue, feed.older))
        })
        .collect())
}

/// One artist's feed read: its own groups, each read from the head, and its appearances.
struct Feed {
    groups: [FeedGroup; 3],
    appearances: Vec<String>,
    /// Whether a group reached a release older than the cutoff.
    older: bool,
}

/// One of an artist's own release groups, newest first, and how far it has been read.
struct FeedGroup {
    uris: Vec<String>,
    read: usize,
    done: bool,
}

impl Feed {
    fn new(artist: &ArtistMessage, appearances: bool) -> Self {
        let mut seen = HashSet::new();
        let groups = [
            &artist.album_group,
            &artist.single_group,
            &artist.compilation_group,
        ]
        .map(|groups| {
            let uris: Vec<_> = group_uris(groups)
                .filter(|uri| seen.insert(uri.clone()))
                .collect();
            FeedGroup {
                done: uris.is_empty(),
                uris,
                read: 0,
            }
        });
        let appearances = match appearances {
            true => group_uris(&artist.appears_on_group)
                .filter(|uri| !seen.contains(uri))
                .collect(),
            false => Vec::new(),
        };
        Self {
            groups,
            appearances,
            older: false,
        }
    }

    /// Moves each unfinished group past the `head` releases just hydrated, closing it at the end
    /// of the group or at a release older than `since`.
    fn advance(&mut self, head: usize, since: Date, known: &HashMap<String, Album>) {
        for group in self.groups.iter_mut().filter(|group| !group.done) {
            let end = (group.read + head).min(group.uris.len());
            let crossed = group.uris[group.read..end].iter().any(|uri| {
                known
                    .get(uri)
                    .and_then(|album| album.release_date)
                    .and_then(ReleaseDate::full_day)
                    .is_some_and(|day| day < since)
            });
            group.read = end;
            group.done = crossed || end == group.uris.len();
            self.older |= crossed;
        }
    }
}

fn catalogue_from(
    releases: &[String],
    appearances: &[String],
    known: &HashMap<String, Album>,
    top_tracks: Vec<Track>,
) -> ArtistCatalogue {
    let sorted =
        |uris: &[String]| newest_first(uris.iter().filter_map(|uri| known.get(uri).cloned()));
    ArtistCatalogue {
        albums: sorted(releases),
        appears_on: sorted(appearances),
        top_tracks,
        ..ArtistCatalogue::default()
    }
}

/// The songs Play on an artist starts with. When the releases cannot be read, Spotify's ranked
/// tracks alone are enough.
pub async fn tracks(session: &Session, artist_id: &str) -> Result<Vec<Track>> {
    let (tracks, _, release_error) = songs(session, artist_id).await?;
    let tracks = music::artist_songs(tracks, artist_id);
    if let Some(error) = release_error {
        if tracks.is_empty() {
            return Err(error);
        }
        log::warn!("artists: cannot read releases for {artist_id}: {error:#}");
    }
    Ok(tracks)
}

/// Every song of the artist, or an error when the releases cannot be read, so a page never takes
/// the ranked tracks for all of them.
pub async fn all_tracks(session: &Session, artist_id: &str) -> Result<Vec<Track>> {
    match songs(session, artist_id).await? {
        (tracks, releases, None) => Ok(music::discography(
            music::credited(tracks, artist_id),
            &music::newest_first(releases),
        )),
        (.., Some(error)) => Err(error),
    }
}

/// Keeps Spotify's ranked tracks first, then adds the artist's playable discography, each song as
/// often as it was released. The releases come beside the tracks, or else an error that says they
/// are missing from them.
async fn songs(
    session: &Session,
    artist_id: &str,
) -> Result<(Vec<Track>, Vec<Album>, Option<anyhow::Error>)> {
    let artist = metadata(session, artist_id).await?;
    let mut ranked = ranked_tracks(session, &artist).await;
    let uris = release_uris(&artist);
    let (mut known, mut release_error) = match albums::project(session, &uris, |uri, album| {
        let songs: Vec<_> = albums::track_uris(album).collect();
        (albums::album_from(uri, album), songs)
    })
    .await
    {
        Ok(releases) => (releases, None),
        Err(error) if !ranked.is_empty() => (Default::default(), Some(error)),
        Err(error) => return Err(error),
    };
    let (releases, listed): (Vec<Album>, Vec<Vec<String>>) =
        uris.iter().filter_map(|uri| known.remove(uri)).unzip();

    let mut seen: HashSet<_> = ranked.iter().cloned().collect();
    let ranked_count = ranked.len();
    ranked.extend(
        listed
            .into_iter()
            .flatten()
            .filter(|uri| seen.insert(uri.clone())),
    );
    let mut known = collection::metadata(session, &ranked)
        .await
        .map_err(|error| release_error.take().unwrap_or(error))?;
    let (ranked_uris, other_uris) = ranked.split_at(ranked_count);
    let mut ranked: Vec<_> = ranked_uris
        .iter()
        .filter_map(|uri| known.remove(uri))
        .collect();
    let mut other: Vec<_> = other_uris
        .iter()
        .filter_map(|uri| known.remove(uri))
        .filter(|track| track.playable && track.id.is_some())
        .collect();
    other.sort_by_key(|track| std::cmp::Reverse(track.popularity));
    ranked.extend(other);
    Ok((ranked, releases, release_error))
}

pub async fn profile(session: &Session, artist_id: &str) -> Result<ArtistProfile> {
    Ok(profile_from(&metadata(session, artist_id).await?))
}

/// ArtistV4 normally returns a ranking scoped to the request's market.
async fn ranked_tracks(session: &Session, artist: &ArtistMessage) -> Vec<String> {
    let mut rankings = artist.top_tracks.iter().filter_map(|group| {
        let mut seen = HashSet::new();
        let tracks: Vec<_> = group
            .tracks
            .iter()
            .filter_map(|track| spotiffi::id::base62(track.gid()))
            .map(|id| format!("spotify:track:{id}"))
            .filter(|uri| seen.insert(uri.clone()))
            .collect();
        (!tracks.is_empty()).then_some((group.country(), tracks))
    });
    let Some(first) = rankings.next() else {
        return Vec::new();
    };
    let others: Vec<_> = rankings.collect();
    if others.iter().all(|(_, tracks)| *tracks == first.1) {
        return first.1;
    }

    let market = session
        .api()
        .account_market()
        .await
        .inspect_err(|error| {
            log::debug!("spotify: cannot read the market for artist rankings: {error:#}")
        })
        .ok();
    let mut fallback = Vec::new();
    for (country, tracks) in std::iter::once(first).chain(others) {
        if market.is_some_and(|market| country.eq_ignore_ascii_case(market)) {
            return tracks;
        }
        if country.is_empty() && fallback.is_empty() {
            fallback = tracks;
        }
    }
    fallback
}

/// Hydrates tracks, play counts, and release cards in one request per batch.
async fn overview_cards(
    session: &Session,
    ranked: &[String],
    releases: &[String],
    promoted: Option<&str>,
) -> Result<(Vec<Track>, Vec<Album>, Option<UpcomingRelease>)> {
    let requests = ranked
        .iter()
        .map(|uri| (uri.as_str(), collection::TRACK_DETAILS))
        .chain(
            releases
                .iter()
                .map(String::as_str)
                .chain(promoted)
                .map(|uri| (uri, &[ExtensionKind::AlbumV4][..])),
        )
        .collect::<Vec<_>>();
    let mut data = collection::extended_batch(session, &requests).await?;
    let ranked = ranked
        .iter()
        .filter_map(|uri| collection::take_track(&mut data, uri))
        .collect();
    let upcoming = promoted.and_then(|uri| {
        let album: AlbumMessage = data
            .get(&(ExtensionKind::AlbumV4, uri.to_owned()))?
            .decode()
            .ok()?;
        Some(UpcomingRelease {
            album: albums::album_from(uri, &album),
            release_at: albums::prerelease_end(&album)?,
        })
    });
    let albums = newest_first(release_cards(releases, &mut data));
    Ok((ranked, albums, upcoming))
}

fn release_cards<'a>(
    uris: &'a [String],
    data: &'a mut HashMap<MetadataKey, MetadataPayload>,
) -> impl Iterator<Item = Album> + 'a {
    uris.iter().filter_map(move |uri| {
        let album = take(data, ExtensionKind::AlbumV4, uri)?;
        Some(albums::album_from(uri, &album))
    })
}

fn audience_count(value: Option<i64>) -> Option<u64> {
    value.and_then(|value| u64::try_from(value).ok())
}

/// Loads Spotify’s related releases and creators with the artist's own listing, then hydrates them.
/// The listing tells the versions of the album and is read apart from the rest, so a failure there
/// only costs that shelf, which also stays empty without an artist or its record.
pub(super) async fn album_catalogue(
    session: &Session,
    album_id: &str,
    artist_id: Option<&str>,
) -> Result<AlbumCatalogue> {
    let album_uri = format!("{ALBUM_PREFIX}{album_id}");
    let artist_uri = artist_id.map(|id| format!("{ARTIST_PREFIX}{id}"));
    let mut requests = vec![(album_uri.as_str(), &[ExtensionKind::RelatedReleases][..])];
    if let Some(uri) = artist_uri.as_deref() {
        requests.push((
            uri,
            &[
                ExtensionKind::RelatedCreatorsSection,
                ExtensionKind::ArtistV4,
            ],
        ));
    }
    let mut data = collection::extended_batch(session, &requests).await?;
    let mut seen = HashSet::from([album_uri.clone()]);
    let related: Option<RelatedEntities> =
        take(&mut data, ExtensionKind::RelatedReleases, &album_uri);
    let related: Vec<_> = related
        .into_iter()
        .flat_map(|related| related.entities)
        .map(|entry| entry.uri)
        .filter(|uri| uri.starts_with(ALBUM_PREFIX) && seen.insert(uri.clone()))
        .take(SUGGESTIONS * RELATED_SPARE)
        .collect();
    let artist: Option<ArtistMessage> = artist_uri
        .as_deref()
        .and_then(|uri| take(&mut data, ExtensionKind::ArtistV4, uri));
    let siblings = artist
        .as_ref()
        .map(|artist| siblings(artist, &album_uri))
        .unwrap_or_default();
    // The album's own group comes first, so the cap on a large listing never cuts it off.
    let mut seen = HashSet::new();
    let listed: Vec<_> = std::iter::once(album_uri.clone())
        .chain(siblings.iter().cloned())
        .chain(
            artist
                .as_ref()
                .map(|artist| beside(artist, &album_uri))
                .unwrap_or_default(),
        )
        .filter(|uri| seen.insert(uri.clone()))
        .take(VERSION_LISTING)
        .collect();
    let mut seen: HashSet<_> = artist_id.into_iter().collect();
    let creators = artist_uri.as_deref().and_then(|uri| {
        take::<RelatedCreators>(&mut data, ExtensionKind::RelatedCreatorsSection, uri)
    });
    let artist_uris = creators
        .iter()
        .flat_map(|creators| &creators.sections)
        .flat_map(|section| &section.entities)
        .map(|entry| entry.uri.as_str())
        .filter(|uri| {
            uri.strip_prefix(ARTIST_PREFIX)
                .is_some_and(|id| seen.insert(id))
        })
        .take(SUGGESTIONS)
        .collect::<Vec<_>>();
    // Without a listing the album still has to be there for its versions among the related ones.
    let alone = (listed.len() == 1).then_some(&album_uri);
    let requests: Vec<_> = artist_uris
        .iter()
        .map(|&uri| (uri, &[ExtensionKind::ArtistV4][..]))
        .chain(
            related
                .iter()
                .chain(alone)
                .map(|uri| (uri.as_str(), &[ExtensionKind::AlbumV4][..])),
        )
        .collect();
    let (data, mut own) = tokio::join!(collection::extended_batch(session, &requests), async {
        match listed.len() {
            1 => HashMap::new(),
            _ => albums::metadata(session, &listed)
                .await
                .unwrap_or_else(|error| {
                    log::warn!("spotify: cannot read the versions of {album_id}: {error:#}");
                    HashMap::new()
                }),
        }
    });
    let mut data = data?;
    own.extend(alone.and_then(|uri| {
        let album = release_cards(std::slice::from_ref(uri), &mut data).next()?;
        Some((uri.clone(), album))
    }));
    let mut releases: Vec<_> = listed.iter().filter_map(|uri| own.remove(uri)).collect();
    let mut seen: HashSet<_> = releases.iter().map(|album| album.id.clone()).collect();
    releases
        .extend(release_cards(&related, &mut data).filter(|album| seen.insert(album.id.clone())));
    let (versions, also_like) = album_shelves(&releases, &album_uri, &siblings, &related);
    let similar = artist_uris
        .into_iter()
        .filter_map(|uri| {
            let artist = take(&mut data, ExtensionKind::ArtistV4, uri)?;
            artist_card(uri, &artist)
        })
        .collect();
    Ok(AlbumCatalogue {
        versions,
        also_like,
        similar,
    })
}

/// The releases Spotify puts into one group with `album_uri` in the artist's own listing.
fn siblings(artist: &ArtistMessage, album_uri: &str) -> Vec<String> {
    artist
        .album_group
        .iter()
        .chain(&artist.single_group)
        .chain(&artist.compilation_group)
        .map(|group| group_uris([group]).collect::<Vec<_>>())
        .find(|uris| uris.iter().any(|uri| uri == album_uri))
        .into_iter()
        .flatten()
        .filter(|uri| uri != album_uri)
        .collect()
}

/// The artist's releases of the kind `album_uri` is of, since a version of an album is seldom filed
/// under singles. All of them when the artist's own listing does not hold it.
fn beside(artist: &ArtistMessage, album_uri: &str) -> Vec<String> {
    [
        &artist.album_group,
        &artist.single_group,
        &artist.compilation_group,
    ]
    .into_iter()
    .map(|groups| group_uris(groups).collect::<Vec<_>>())
    .find(|uris| uris.iter().any(|uri| uri == album_uri))
    .unwrap_or_else(|| release_uris(artist))
}

/// The versions of an album and the related releases beside them, both picked out of the hydrated
/// `releases`. The `siblings` Spotify groups with the album join the versions the names tell, and
/// the plainest version of a related album stands in for it.
fn album_shelves(
    releases: &[Album],
    album_uri: &str,
    siblings: &[String],
    related: &[String],
) -> (Vec<Album>, Vec<Album>) {
    let known: HashMap<_, _> = releases.iter().map(|album| (&album.id, album)).collect();
    let album_id = release_id(album_uri);
    let own = siblings
        .iter()
        .filter_map(|uri| known.get(&release_id(uri)).copied().cloned())
        .collect();
    let name = known.get(&album_id).map_or("", |album| album.name.as_str());
    let versions = editions::merged(name, own, editions::versions(releases, &album_id));
    let mut seen: HashSet<_> = versions.iter().map(|album| album.id.clone()).collect();
    seen.insert(album_id);
    let repeats = editions::repeats(releases);
    let also_like = related
        .iter()
        .filter_map(|uri| {
            let id = release_id(uri);
            match repeats.contains(&id) {
                true => editions::versions(releases, &id).into_iter().next(),
                false => known.get(&id).copied().cloned(),
            }
        })
        .filter(|album| seen.insert(album.id.clone()))
        .take(SUGGESTIONS)
        .collect();
    (versions, also_like)
}

fn release_id(uri: &str) -> ItemId {
    ItemId::provider(uri.strip_prefix(ALBUM_PREFIX).unwrap_or(uri))
}

/// Keeps one edition per title and release type, in newest-first order.
fn newest_first(releases: impl Iterator<Item = Album>) -> Vec<Album> {
    let mut seen = HashSet::new();
    music::newest_first(
        releases
            .filter(|album| seen.insert((album.name.to_lowercase(), album.release_type)))
            .collect(),
    )
}

async fn metadata(session: &Session, artist_id: &str) -> Result<ArtistMessage> {
    let uri = format!("{ARTIST_PREFIX}{artist_id}");
    collection::read(session, &uri, ExtensionKind::ArtistV4)
        .await?
        .context("Spotify omitted the artist metadata")
}

pub async fn saved_artists(session: &Session) -> Result<Vec<SavedArtist>> {
    let items = collection::saved_items(session, collection::ARTISTS, ARTIST_PREFIX).await?;
    if items.is_empty() {
        return Ok(Vec::new());
    }

    let ids: Vec<String> = items
        .iter()
        .filter_map(|item| item.uri.strip_prefix(ARTIST_PREFIX).map(str::to_owned))
        .collect();
    let mut known = cards(session, &ids).await?;

    Ok(items
        .into_iter()
        .filter_map(|item| {
            let mut artist = known.remove(item.uri.strip_prefix(ARTIST_PREFIX)?)?;
            artist.added_at = item.added_at.map(i64::from);
            Some(artist)
        })
        .collect())
}

pub async fn images(session: &Session, ids: &[String]) -> Result<HashMap<String, String>> {
    Ok(cards(session, ids)
        .await?
        .into_iter()
        .filter_map(|(id, artist)| artist.cover.map(|url| (id, url)))
        .collect())
}

pub(super) async fn cards(
    session: &Session,
    ids: &[String],
) -> Result<HashMap<String, SavedArtist>> {
    let uris: Vec<_> = ids
        .iter()
        .map(|id| format!("{ARTIST_PREFIX}{id}"))
        .collect();
    let cards = collection::project(
        session,
        &uris,
        ExtensionKind::ArtistV4,
        collection::BATCH,
        |uri, artist| artist_card(uri, &artist),
    )
    .await
    .context("cannot read artist portraits")?;
    Ok(cards
        .into_values()
        .map(|card| (card.id.to_string(), card))
        .collect())
}

pub(super) fn artist_card(uri: &str, message: &ArtistMessage) -> Option<SavedArtist> {
    let id = uri.strip_prefix(ARTIST_PREFIX)?;
    let cover = wire::listed(portraits(message)).and_then(|image| wire::image_url(image.file_id()));
    let name = match message.name() {
        "" => UNKNOWN,
        name => name,
    };
    Some(SavedArtist {
        id: ItemId::provider(id),
        name: name.to_owned(),
        cover,
        added_at: None,
    })
}

fn profile_from(artist: &ArtistMessage) -> ArtistProfile {
    ArtistProfile {
        name: artist.name().to_owned(),
        cover_large: portraits(artist)
            .max_by_key(|image| wire::image_width(image))
            .and_then(|image| wire::image_url(image.file_id())),
        biography: artist.biography.iter().find_map(|bio| {
            bio.text
                .as_deref()
                .filter(|text| !text.is_empty())
                .map(plain_text)
                .filter(|text| !text.is_empty())
        }),
    }
}

/// Strips biography markup, keeping a space at paragraph and line breaks.
fn plain_text(mut html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    while let Some((before, tagged)) = html.split_once('<') {
        text.push_str(before);
        let Some((tag, rest)) = tagged.split_once('>') else {
            html = "";
            break;
        };
        let tag = tag.trim().to_ascii_lowercase();
        if ["br", "/p", "/li", "/div"]
            .iter()
            .any(|prefix| tag.starts_with(prefix))
            && !text.ends_with(char::is_whitespace)
        {
            text.push(' ');
        }
        html = rest;
    }
    text.push_str(html);

    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">");

    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn release_uris(artist: &ArtistMessage) -> Vec<String> {
    group_uris(
        artist
            .album_group
            .iter()
            .chain(&artist.single_group)
            .chain(&artist.compilation_group),
    )
    .collect()
}

/// Lists each release ID once, retaining the service's edition order.
fn group_uris<'a>(
    groups: impl IntoIterator<Item = &'a AlbumGroup> + 'a,
) -> impl Iterator<Item = String> + 'a {
    let mut seen = HashSet::new();
    groups
        .into_iter()
        .flat_map(|group| group.album.iter())
        .filter_map(|album| spotiffi::id::base62(album.gid()))
        .filter(move |id| seen.insert(id.clone()))
        .map(|id| format!("{ALBUM_PREFIX}{id}"))
}

fn portraits(artist: &ArtistMessage) -> impl Iterator<Item = &Image> + Clone {
    artist
        .portrait_group
        .iter()
        .flat_map(|group| &group.image)
        .chain(&artist.portrait)
        .filter(|image| image.file_id.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use music::ReleaseType;

    #[test]
    fn editions_keep_their_type_and_sort_by_date() {
        let releases = [
            ("Record", ReleaseType::Album, "2020"),
            ("RECORD", ReleaseType::Album, "2019"),
            ("Record", ReleaseType::Single, "2021"),
            ("Record Deluxe", ReleaseType::Album, "2022"),
        ]
        .map(|(name, release_type, release_date)| Album {
            name: name.into(),
            release_type,
            release_date: music::ReleaseDate::parse(release_date),
            ..Album::default()
        });
        assert_eq!(
            newest_first(releases.into_iter())
                .into_iter()
                .map(|album| album.release_date.unwrap().year())
                .collect::<Vec<_>>(),
            [2022, 2021, 2020]
        );
        assert_eq!(plain_text("A &amp; B<br>Live"), "A & B Live");
    }

    #[test]
    fn an_album_page_shows_each_album_once() {
        let names = [
            ("page", "Sweet"),
            ("tour", "Sweet Tour"),
            ("deluxe", "Sweet (Deluxe)"),
            ("other", "Other"),
            ("other-deluxe", "Other (Deluxe)"),
        ];
        let releases = names.map(|(id, name)| Album {
            id: ItemId::provider(id),
            name: name.into(),
            ..Album::default()
        });
        let uris = |ids: &[&str]| -> Vec<_> {
            ids.iter().map(|id| format!("{ALBUM_PREFIX}{id}")).collect()
        };
        let (versions, also_like) = album_shelves(
            &releases,
            &uris(&["page"])[0],
            &uris(&["tour", "deluxe"]),
            &uris(&["tour", "other-deluxe", "deluxe", "other"]),
        );
        assert_eq!(versions, [releases[1].clone(), releases[2].clone()]);
        assert_eq!(also_like, [releases[3].clone()]);
    }

    #[test]
    fn siblings_are_the_rest_of_the_albums_own_group() {
        let group = |gids: &[u8]| AlbumGroup {
            album: gids
                .iter()
                .map(|&gid| AlbumMessage {
                    gid: Some(vec![gid; 16].into()),
                    ..AlbumMessage::default()
                })
                .collect(),
        };
        let uri = |gid: u8| {
            let id = spotiffi::id::base62(&[gid; 16]).unwrap();
            format!("{ALBUM_PREFIX}{id}")
        };
        let artist = ArtistMessage {
            album_group: vec![group(&[1]), group(&[2, 3, 4])],
            appears_on_group: vec![group(&[5, 6])],
            ..ArtistMessage::default()
        };
        assert_eq!(siblings(&artist, &uri(3)), [uri(2), uri(4)]);
        assert!(siblings(&artist, &uri(1)).is_empty());
        assert!(siblings(&artist, &uri(5)).is_empty());
        assert_eq!(beside(&artist, &uri(3)), [uri(1), uri(2), uri(3), uri(4)]);
        assert_eq!(beside(&artist, &uri(5)).len(), 4);
    }
}
