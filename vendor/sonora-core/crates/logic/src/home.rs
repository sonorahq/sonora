//! What the home page is made of: the provider's shelves without their empty cards, the shelves
//! Sonora adds among them and the Quick picks mixed from the library.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::sync::{Arc, Once};
use std::time::Duration;

use futures::{StreamExt as _, stream};
use music::features::{AiMarks, Radio, SmartPlaylists};
use music::{
    Album, GenreDetail, GenreItem, GenreSection, ItemId, Playlist, ReleaseType, SectionLink, Track,
    TrackId,
};

use crate::ai::drop_marked;
use crate::matching::fold;
use crate::station;

/// How many rows a mix of the library has at most.
const LIMIT: usize = PICKS_LIMIT;
/// How many rows of a mix share one album, which is a column of the deck.
const ALBUM_EVERY: usize = 5;
/// How many of a mix's rows are albums.
const ALBUM_COUNT: usize = LIMIT / ALBUM_EVERY;
/// How many of a mix's rows are songs the library does not have.
const SIMILAR_COUNT: usize = 12;
/// How many stretches of radio a mix reads at most to find songs the library does not have.
const SIMILAR_STRETCHES: usize = 3;
/// How long a mix waits for the radio before it makes do with what came.
const SIMILAR_WAIT: Duration = Duration::from_secs(6);

/// How long to wait before asking for the feed again after nothing of it arrived, per try;
/// a provider that answers 503 for a moment is usually back by the second one.
pub const RETRIES: [Duration; 3] = [
    Duration::from_secs(3),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

/// How many rows Quick picks holds at most: the provider's own recent items first, then its
/// picks up to here.
pub const PICKS_LIMIT: usize = 30;

/// How many of the provider's recent items lead Quick picks at most, whatever the provider
/// lists.
pub const RECENT_LIMIT: usize = 10;

/// How many cards a shelf holds that Sonora adds to the provider's feed.
pub const ADDED_LIMIT: usize = 20;

/// The Fluent keys the added shelves are titled with, the names of the pages they open.
pub const RELEASES_TITLE: &str = "nav-releases";
pub const EDITORS_TITLE: &str = "nav-new";

/// The Fluent key over the shelf of playable stations and smart playlists.
pub const STATIONS_TITLE: &str = "home-stations";

/// How many smart-playlist rules requests may be in flight at once.
const RULE_READS: usize = 4;

/// The deadline gives each provider enough time for a rules read and any follow-up requests
/// it needs, while bounding how long a stalled response blocks the other cards.
const RULE_WAIT: Duration = Duration::from_secs(6);
/// Stop the whole pass even when few candidates answer, and keep its unanswered work.
const RULE_SCAN_WAIT: Duration = Duration::from_secs(8);

/// The Fluent key over the shelf of what was played lately. A provider that puts it over a shelf of
/// its own vouches that the shelf holds what Sonora played too.
pub const PLAYED_TITLE: &str = "home-recently-played";

/// The Fluent key over the newest releases a provider has, whoever they are by.
pub const NEWEST_TITLE: &str = "home-newest-releases";

/// What services call a shelf of what was played lately. Sonora reads every feed in English.
const PLAYED_NAMES: [&str; 3] = [
    "recently played",
    "continue streaming",
    "continue listening",
];
/// What services call a shelf of new releases.
const RELEASES_NAMES: [&str; 3] = ["new releases", "new releases for you", "newest releases"];

/// The shelves every home page opens with, in this order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lead {
    Played,
    Releases,
    Picks,
}

impl Lead {
    /// Which of them `section` is, whether Sonora made it or the provider did.
    fn of(section: &GenreSection) -> Option<Self> {
        match (&section.more, section.title.as_str()) {
            (Some(SectionLink::Releases), _) | (_, NEWEST_TITLE) => return Some(Self::Releases),
            (Some(SectionLink::Picks), _) => return Some(Self::Picks),
            (_, PLAYED_TITLE) => return Some(Self::Played),
            _ => {}
        }
        let name = section.title.trim().to_lowercase();
        if PLAYED_NAMES.contains(&name.as_str()) {
            return Some(Self::Played);
        }
        RELEASES_NAMES
            .contains(&name.as_str())
            .then_some(Self::Releases)
    }

    /// Takes the provider's shelves of this kind off `page` and answers with the one shelf that
    /// stands for them: `added`, unless the provider's own is known to say more, or whatever the
    /// provider had when there is nothing to add.
    fn taken(
        self,
        page: &mut Vec<GenreSection>,
        added: Option<GenreSection>,
    ) -> Option<GenreSection> {
        let own = page
            .extract_if(.., |section| Self::of(section) == Some(self))
            .reduce(|first, _| first);
        match own {
            Some(own) if own.more.is_some() || own.title == PLAYED_TITLE => Some(own),
            own => added.or(own),
        }
    }
}

/// Whether a card has nothing to show yet, as a playlist does that came without its name.
pub fn blank(item: &GenreItem) -> bool {
    match item {
        GenreItem::Playlist(playlist) => playlist.name.is_empty(),
        _ => false,
    }
}

/// The shelves without their blank cards, and without the shelves that leaves empty.
pub fn pruned(sections: &[GenreSection]) -> Vec<GenreSection> {
    sections
        .iter()
        .filter_map(|section| {
            let items: Vec<GenreItem> = section
                .items
                .iter()
                .filter(|item| !blank(item))
                .cloned()
                .collect();

            (!items.is_empty()).then(|| GenreSection {
                title: section.title.clone(),
                items,
                more: section.more.clone(),
            })
        })
        .collect()
}

/// The shelf of editors' picks a provider's page of them makes: what the page leads with, or
/// its first shelf when it leads with nothing. `None` for a page with neither.
pub fn editors_shelf(detail: GenreDetail) -> Option<GenreSection> {
    let mut items: Vec<GenreItem> = detail
        .featured
        .into_iter()
        .map(|featured| featured.item)
        .collect();
    if items.is_empty() {
        items = detail
            .sections
            .into_iter()
            .find(|section| !section.items.is_empty())?
            .items;
    }
    items.truncate(ADDED_LIMIT);

    Some(GenreSection {
        title: EDITORS_TITLE.to_owned(),
        items,
        more: Some(SectionLink::Picks),
    })
}

/// The shelf of what `plays` came from, the newest play first: each album once, and the song itself
/// where it names no album. `None` when nothing was played.
pub fn played_shelf(plays: &[Track]) -> Option<GenreSection> {
    let mut albums = HashSet::new();
    let mut songs = HashSet::new();
    let items: Vec<GenreItem> = plays
        .iter()
        .filter_map(|track| match record_of(track) {
            Some(album) => albums
                .insert(album.id.clone())
                .then_some(GenreItem::Album(album)),
            None => songs
                .insert(track.id.clone()?)
                .then(|| GenreItem::Track(track.clone())),
        })
        .take(ADDED_LIMIT)
        .collect();

    (!items.is_empty()).then(|| GenreSection {
        title: PLAYED_TITLE.to_owned(),
        items,
        more: None,
    })
}

/// A mix for a provider that picks nothing itself: songs of the library, songs like them that are
/// not in it, and albums of both. What is not in the library comes from the radios of a few of its
/// `songs`. Without a `radio`, or when it brings nothing within [`SIMILAR_WAIT`], the library fills
/// the mix alone. Songs `marks` says are made by AI are left out of what the radio brought.
pub async fn library_mix(
    songs: &[Track],
    albums: &[Album],
    radio: Option<&dyn Radio>,
    marks: Option<Arc<dyn AiMarks>>,
) -> Vec<GenreItem> {
    let similar = match radio {
        Some(radio) => similar(radio, songs, marks).await,
        None => Vec::new(),
    };
    mixed(songs, albums, &similar, fastrand::u64(..))
}

/// Songs from the radios of a few of `songs` that are not among them.
async fn similar(
    radio: &dyn Radio,
    songs: &[Track],
    marks: Option<Arc<dyn AiMarks>>,
) -> Vec<Track> {
    let seeds: Vec<String> = songs
        .iter()
        .filter(|song| song.playable)
        .filter_map(|song| song.provider_id().map(str::to_owned))
        .collect();
    if seeds.is_empty() {
        return Vec::new();
    }
    let mut known: HashSet<TrackId> = songs.iter().filter_map(|song| song.id.clone()).collect();
    let mut titles: HashSet<(String, String)> = songs.iter().map(title_key).collect();
    let mut found = Vec::new();
    let search = async {
        let mut from = None;
        for _ in 0..SIMILAR_STRETCHES {
            let (mut tracks, next) = match station::songs_radio(radio, &seeds, from.as_ref()).await
            {
                Ok(stretch) => stretch,
                Err(error) => {
                    log::warn!("home: no radio to mix from: {error:#}");
                    return;
                }
            };
            station::unheard(&mut tracks, &known);
            tracks.retain(|track| titles.insert(title_key(track)));
            drop_marked(marks.clone(), &mut tracks).await;
            known.extend(tracks.iter().filter_map(|track| track.id.clone()));
            found.extend(tracks);
            if found.len() >= SIMILAR_COUNT || next.is_none() {
                return;
            }
            from = next;
        }
    };
    if tokio::time::timeout(SIMILAR_WAIT, search).await.is_err() {
        log::warn!("home: the radio took too long, mixing with what it brought");
    }
    found
}

/// The mix of the library's `songs` and `albums` with the songs `similar` to them. Every five rows
/// hold an album as long as there are any. The same `seed` gives the same mix.
fn mixed(songs: &[Track], albums: &[Album], similar: &[Track], seed: u64) -> Vec<GenreItem> {
    let mut random = fastrand::Rng::with_seed(seed);
    let mut songs: Vec<&Track> = songs
        .iter()
        .filter(|track| track.playable && track.id.is_some())
        .collect();
    // Deezer lists its songs by name. A list without dates comes newest first and stays as it is.
    songs.sort_by_key(|track| Reverse(track.added_at));
    let mut similar: Vec<&Track> = similar.iter().collect();
    random.shuffle(&mut similar);

    let albums = mixed_albums(albums, &similar, &songs, &mut random);
    let room = LIMIT - albums.len();
    let mut artists = HashSet::new();
    let mut tracks = own_tracks(
        &songs,
        room - SIMILAR_COUNT.min(similar.len()),
        &mut artists,
        &mut random,
    );
    let left = room - tracks.len();
    tracks.extend(varied(similar, left, &mut artists));
    random.shuffle(&mut tracks);

    let mut tracks = tracks.into_iter().cloned().map(GenreItem::Track);
    let mut mix = Vec::with_capacity(LIMIT);
    for album in albums {
        let mut rows: Vec<GenreItem> = tracks.by_ref().take(ALBUM_EVERY - 1).collect();
        rows.insert(random.usize(..=rows.len()), GenreItem::Album(album));
        mix.append(&mut rows);
    }
    mix.extend(tracks);
    mix
}

/// Up to `count` of the library's songs: a third the latest, a third at random and the rest by
/// artists not among them yet.
fn own_tracks<'a>(
    songs: &[&'a Track],
    count: usize,
    artists: &mut HashSet<&'a str>,
    random: &mut fastrand::Rng,
) -> Vec<&'a Track> {
    let group = count.div_ceil(3);
    let (latest, rest) = songs.split_at(group.min(songs.len()));
    let mut rest = rest.to_vec();
    random.shuffle(&mut rest);
    let mut selected = latest.to_vec();
    selected.extend(rest.drain(..group.min(rest.len())));
    selected.truncate(count);
    artists.extend(selected.iter().map(|track| artist_key(track)));
    let left = count - selected.len();
    selected.extend(varied(rest, left, artists));
    selected
}

/// Up to `count` tracks of `pool`, the ones by artists not among `artists` first. The artists of
/// those are added to `artists`.
fn varied<'a>(
    pool: Vec<&'a Track>,
    count: usize,
    artists: &mut HashSet<&'a str>,
) -> Vec<&'a Track> {
    let mut selected = Vec::new();
    let mut others = Vec::new();
    for track in pool {
        match selected.len() < count && artists.insert(artist_key(track)) {
            true => selected.push(track),
            false => others.push(track),
        }
    }
    others.truncate(count - selected.len());
    selected.extend(others);
    selected
}

/// Up to [`ALBUM_COUNT`] albums, half of them saved ones other than singles and half the albums
/// `similar` songs are on. Where one half is short the other fills it, and the albums of the
/// library's own songs come last.
fn mixed_albums(
    saved: &[Album],
    similar: &[&Track],
    songs: &[&Track],
    random: &mut fastrand::Rng,
) -> Vec<Album> {
    let mut seen: HashSet<ItemId> = HashSet::new();
    let mut kept: Vec<Album> = random
        .choose_multiple(
            saved.iter().filter(|album| {
                matches!(
                    album.release_type,
                    ReleaseType::Album | ReleaseType::Ep | ReleaseType::Compilation
                )
            }),
            ALBUM_COUNT,
        )
        .into_iter()
        .filter(|album| seen.insert(album.id.clone()))
        .cloned()
        .collect();
    random.shuffle(&mut kept);
    let owned: HashSet<&ItemId> = saved.iter().map(|album| &album.id).collect();
    let fresh = similar
        .iter()
        .filter_map(|track| album_of(track))
        .filter(|album| !owned.contains(&album.id));

    let mut spare = kept.split_off(kept.len().min(ALBUM_COUNT / 2)).into_iter();
    let mut albums = kept;
    for album in fresh {
        if albums.len() == ALBUM_COUNT {
            break;
        }
        if seen.insert(album.id.clone()) {
            albums.push(album);
        }
    }
    while albums.len() < ALBUM_COUNT
        && let Some(album) = spare.next()
    {
        albums.push(album);
    }
    if albums.len() < ALBUM_COUNT {
        let mut own: Vec<Album> = songs.iter().filter_map(|track| album_of(track)).collect();
        random.shuffle(&mut own);
        own.retain(|album| seen.insert(album.id.clone()));
        own.truncate(ALBUM_COUNT - albums.len());
        albums.append(&mut own);
    }
    random.shuffle(&mut albums);
    albums
}

/// The album `track` is on, unless it is called like the song, since that is mostly a single.
fn album_of(track: &Track) -> Option<Album> {
    let (title, _) = track.title_parts();
    let (name, title) = (fold(&track.album), fold(title));
    if !title.is_empty() && name.starts_with(&title) {
        return None;
    }
    record_of(track)
}

/// The release `track` is on, as far as the track tells. `None` when it names none.
fn record_of(track: &Track) -> Option<Album> {
    let id = track.album_id.clone()?;
    if track.album.trim().is_empty() {
        return None;
    }
    let credited = !track.album_artist.is_empty() && track.album_artist != track.artists;
    Some(Album {
        id,
        name: track.album.to_string(),
        artists: match credited {
            true => track.album_artist.to_string(),
            false => track.artists.to_string(),
        },
        artist_refs: match credited {
            true => Vec::new(),
            false => track.artist_refs.to_vec(),
        },
        cover: track.cover.as_deref().map(str::to_owned),
        year: track.release_date.map_or(0, |date| date.year() as i32),
        release_date: track.release_date,
        ..Album::default()
    })
}

/// What tells a song by its name: the same song often has one id in the library and another in the
/// catalog a radio draws from.
fn title_key(track: &Track) -> (String, String) {
    let artist = track
        .artist_refs
        .first()
        .map_or(&*track.artists, |artist| &artist.name);
    (fold(&track.name), fold(artist))
}

fn artist_key(track: &Track) -> &str {
    track
        .artist_refs
        .first()
        .map(|artist| {
            artist
                .id
                .as_ref()
                .map(ItemId::as_str)
                .unwrap_or(&artist.name)
        })
        .unwrap_or(&track.artists)
}

/// The page made of the provider's `sections`, opened by what was `played` lately, the new releases
/// and the editors' picks. A shelf the provider has of one of these gives way to Sonora's, so none
/// is there twice, and leads the page itself where Sonora has none. `drawn` is the page the
/// listener looks at. A shelf already drawn there stays where it is with the cards it has, and one
/// that only arrives now goes to the end, so nothing moves under their eyes. `stations` follows what
/// was played and the new releases, and is the one shelf that takes new cards at its end while it is
/// drawn. A shelf of nothing but stations that are all on it gives way to it, unless it opens a page of
/// its own.
pub fn composed(
    sections: &[GenreSection],
    played: Option<&GenreSection>,
    released: &[Album],
    editors: Option<&GenreSection>,
    stations: Option<GenreSection>,
    drawn: Option<&[GenreSection]>,
) -> Vec<GenreSection> {
    let shown = drawn.and_then(|page| {
        let at = page
            .iter()
            .position(|section| section.title == STATIONS_TITLE)?;
        Some((&page[..at], &page[at], &page[at + 1..]))
    });
    let row = match shown {
        Some((_, shelf, _)) => Some(extended_stations(shelf, stations)),
        None => stations,
    };
    let Some(row) = row else {
        return led(sections, played, released, editors, drawn);
    };
    let sections: Vec<GenreSection> = sections
        .iter()
        .filter(|section| {
            section.more.is_some()
                || !section
                    .items
                    .iter()
                    .all(|item| matches!(item, GenreItem::Station(_)) && holds(&row, item))
        })
        .cloned()
        .collect();
    // The other shelves know their places on a page without Stations.
    let others = match shown {
        Some((before, _, after)) => Some([before, after].concat()),
        None => drawn.map(<[GenreSection]>::to_vec),
    };
    let others = others.as_deref().filter(|page| !page.is_empty());
    let mut page = led(&sections, played, released, editors, others);
    let at = match (shown, drawn) {
        (Some((before, ..)), _) => stations_position(before, &page),
        (None, Some(_)) => page.len(),
        (None, None) => page
            .iter()
            .take_while(|section| matches!(Lead::of(section), Some(Lead::Played | Lead::Releases)))
            .count(),
    };
    page.insert(at, row);
    page
}

/// Where Stations goes back on a page: after the closest shelf that preceded it and is still there,
/// or first if none is.
fn stations_position(preceding: &[GenreSection], page: &[GenreSection]) -> usize {
    preceding
        .iter()
        .rev()
        .find_map(|section| {
            page.iter()
                .position(|kept| kept == section)
                .or_else(|| page.iter().position(|kept| kept.title == section.title))
        })
        .map_or(0, |position| position + 1)
}

/// The drawn Stations shelf with the cards of `fresh` it lacks at its end. No card on it moves or
/// changes.
fn extended_stations(shown: &GenreSection, fresh: Option<GenreSection>) -> GenreSection {
    let mut shelf = shown.clone();
    for item in fresh.into_iter().flat_map(|fresh| fresh.items) {
        if shelf.items.len() >= ADDED_LIMIT {
            break;
        }
        if !holds(&shelf, &item) {
            shelf.items.push(item);
        }
    }
    shelf
}

/// Whether a card of the same station or playlist is on `shelf`, whatever cover and name it has there.
fn holds(shelf: &GenreSection, item: &GenreItem) -> bool {
    shelf.items.iter().any(|card| match (card, item) {
        (GenreItem::Station(card), GenreItem::Station(item)) => card.id == item.id,
        (GenreItem::Playlist(card), GenreItem::Playlist(item)) => card.id == item.id,
        _ => false,
    })
}

/// The page [`composed`] makes, before Stations goes on it.
fn led(
    sections: &[GenreSection],
    played: Option<&GenreSection>,
    released: &[Album],
    editors: Option<&GenreSection>,
    drawn: Option<&[GenreSection]>,
) -> Vec<GenreSection> {
    let mut page = sections.to_vec();
    let releases = (!released.is_empty()).then(|| GenreSection {
        title: RELEASES_TITLE.to_owned(),
        items: released
            .iter()
            .take(ADDED_LIMIT)
            .cloned()
            .map(GenreItem::Album)
            .collect(),
        more: Some(SectionLink::Releases),
    });
    let leads = [
        (Lead::Played, played.cloned()),
        (Lead::Releases, releases),
        (Lead::Picks, editors.cloned()),
    ]
    .map(|(lead, added)| (lead, lead.taken(&mut page, added)));

    let Some(drawn) = drawn else {
        let leads = leads.into_iter().filter_map(|(_, shelf)| shelf);
        return leads.chain(page).collect();
    };
    let mut leads = leads.map(|(lead, shelf)| {
        let place = drawn
            .iter()
            .position(|section| Lead::of(section) == Some(lead));
        (place, shelf)
    });
    // The drawn ones go back first and from the top down, so each lands where it was.
    leads.sort_by_key(|(place, _)| place.unwrap_or(usize::MAX));
    for (place, shelf) in leads {
        match place {
            Some(at) => page.insert(at.min(page.len()), drawn[at].clone()),
            None => page.extend(shelf),
        }
    }
    page
}

/// What Quick picks shows: the recent items, then the picks that are not among them already, up to
/// [`PICKS_LIMIT`].
pub fn quick_picks(recent: &[GenreItem], picks: &[GenreItem]) -> Vec<GenreItem> {
    let fresh = picks.iter().filter(|pick| {
        !recent.iter().any(|item| match (item, pick) {
            (GenreItem::Track(played), GenreItem::Track(pick)) => {
                pick.id.is_some() && played.id == pick.id
            }
            (GenreItem::Album(played), GenreItem::Album(pick)) => played.id == pick.id,
            _ => false,
        })
    });
    recent
        .iter()
        .chain(fresh)
        .take(PICKS_LIMIT)
        .cloned()
        .collect()
}

/// The verified cards and unresolved rule lookups in the order the provider listed them.
#[derive(Clone, Default)]
pub struct SmartPlaylistScan {
    entries: Vec<PlaylistRules>,
}

#[derive(Clone)]
struct PlaylistRules {
    playlist: Playlist,
    state: RuleRead,
}

#[derive(Clone, Copy)]
enum RuleRead {
    Pending(usize),
    Confirmed,
    Absent,
}

impl SmartPlaylistScan {
    /// The playlists whose rules the provider confirmed.
    pub fn playlists(&self) -> impl Iterator<Item = &Playlist> {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state, RuleRead::Confirmed))
            .map(|entry| &entry.playlist)
    }

    /// Whether a rule read failed or ran out of time and can be tried again.
    pub fn incomplete(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| matches!(entry.state, RuleRead::Pending(_)))
    }

    /// Tries the unresolved reads again while retaining the positions of verified cards.
    pub async fn retry(self, smart: &dyn SmartPlaylists) -> Self {
        read_playlist_rules(self.entries, smart).await
    }
}

/// Read-only is also used for ordinary playlists that the user cannot edit. Ask the rules API
/// before showing one, keeping the listing order and limiting the number of concurrent reads.
pub async fn smart_playlists(
    playlists: Vec<Playlist>,
    smart: &dyn SmartPlaylists,
) -> SmartPlaylistScan {
    let mut seen = HashSet::new();
    let candidates = playlists
        .into_iter()
        .filter(|playlist| playlist.read_only && !playlist.name.is_empty())
        .filter(|playlist| seen.insert(playlist.id.clone()))
        .map(|playlist| PlaylistRules {
            playlist,
            state: RuleRead::Pending(0),
        })
        .collect();
    read_playlist_rules(candidates, smart).await
}

/// Gives each pass a share of time and each candidate a turn across passes, keeping listing order
/// in the entries regardless of the order in which the provider answers.
async fn read_playlist_rules(
    mut entries: Vec<PlaylistRules>,
    smart: &dyn SmartPlaylists,
) -> SmartPlaylistScan {
    let mut confirmed = entries
        .iter()
        .filter(|entry| matches!(entry.state, RuleRead::Confirmed))
        .count();
    let warned = Once::new();
    {
        let mut pending: Vec<_> = entries
            .iter_mut()
            .filter_map(|entry| match entry.state {
                RuleRead::Pending(attempts) => Some((attempts, entry)),
                _ => None,
            })
            .collect();
        // A slow first page must not use every pass before the later candidates start.
        pending.sort_by_key(|(attempts, _)| *attempts);
        let read_rule = async |(attempts, entry): (usize, &mut PlaylistRules)| {
            entry.state = RuleRead::Pending(attempts.saturating_add(1));
            let read = smart.smart_playlist(entry.playlist.id.as_str());
            match tokio::time::timeout(RULE_WAIT, read).await {
                Ok(Ok(detail)) => {
                    entry.state = match detail.rules.is_some() {
                        true => RuleRead::Confirmed,
                        false => RuleRead::Absent,
                    };
                    matches!(entry.state, RuleRead::Confirmed)
                }
                Ok(Err(error)) => {
                    warned.call_once(|| {
                        log::warn!("home: cannot read a playlist's rules: {error:#}")
                    });
                    false
                }
                Err(_) => false,
            }
        };
        let mut pending = pending.into_iter();
        let mut checks = stream::FuturesUnordered::new();
        for entry in pending.by_ref().take(RULE_READS) {
            checks.push(read_rule(entry));
        }
        let deadline = tokio::time::sleep(RULE_SCAN_WAIT);
        tokio::pin!(deadline);
        let filling = confirmed < ADDED_LIMIT;
        let mut full = false;
        loop {
            let result = tokio::select! {
                biased;
                () = &mut deadline => break,
                result = checks.next() => result,
            };
            let Some(found) = result else { break };
            if found {
                confirmed += 1;
                full = filling && confirmed >= ADDED_LIMIT;
            }
            // Finish the reads already under way. A faster card must not displace an earlier
            // one just because it reaches the display limit first.
            if !full && let Some(entry) = pending.next() {
                checks.push(read_rule(entry));
            }
        }
    }
    let mut remaining = ADDED_LIMIT;
    entries.retain(|entry| {
        if remaining == 0 {
            return false;
        }
        match entry.state {
            RuleRead::Confirmed => {
                remaining -= 1;
                true
            }
            RuleRead::Pending(_) => true,
            RuleRead::Absent => false,
        }
    });
    SmartPlaylistScan { entries }
}

/// Collects distinct playable stations from the feed, followed by the verified smart playlists.
/// The two keep their own card types and playback behavior.
pub fn stations_shelf<'a>(
    plays_stations: bool,
    recent: &[GenreItem],
    sections: &[GenreSection],
    smart: impl IntoIterator<Item = &'a Playlist>,
) -> Option<GenreSection> {
    let mut seen = HashSet::new();
    let stations = sections
        .iter()
        .flat_map(|section| &section.items)
        .chain(recent)
        .filter(|item| {
            plays_stations
                && matches!(item, GenreItem::Station(station) if seen.insert(station.id.clone()))
        })
        .cloned();
    let items: Vec<_> = stations
        .chain(smart.into_iter().cloned().map(GenreItem::Playlist))
        .take(ADDED_LIMIT)
        .collect();
    (!items.is_empty()).then(|| GenreSection {
        title: STATIONS_TITLE.to_owned(),
        items,
        more: None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;

    use anyhow::Result;
    use async_trait::async_trait;
    use music::features::{Radio, SmartPlaylists};
    use music::smart::{SmartPlaylist, SmartPlaylistUpdate, SmartRules};
    use music::{
        Album, ArtistRef, GenreItem, GenreSection, ItemId, Playlist, ReleaseType, SectionLink,
        Station, Track, TrackId,
    };

    use super::{
        ADDED_LIMIT, ALBUM_COUNT, ALBUM_EVERY, EDITORS_TITLE, LIMIT, NEWEST_TITLE, PLAYED_TITLE,
        RELEASES_TITLE, RULE_READS, RULE_SCAN_WAIT, RULE_WAIT, SIMILAR_COUNT, STATIONS_TITLE,
        composed, library_mix, mixed, played_shelf, quick_picks, smart_playlists, stations_shelf,
    };

    fn track(name: &str, index: usize, artist: usize) -> Track {
        Track {
            id: Some(TrackId::from(format!("{name}-{index}"))),
            name: format!("{name} {index}"),
            playable: true,
            artists: format!("Artist {artist}").into(),
            artist_refs: Arc::from([ArtistRef {
                name: format!("Artist {artist}"),
                id: Some(ItemId::provider(format!("artist-{artist}"))),
                channel: false,
            }]),
            album: format!("Record of {name} {index}").into(),
            album_id: Some(ItemId::provider(format!("album-{name}-{index}"))),
            duration: Duration::from_secs(180),
            ..Default::default()
        }
    }

    fn tracks(name: &str, count: usize) -> Vec<Track> {
        (0..count).map(|index| track(name, index, index)).collect()
    }

    fn albums(count: usize) -> Vec<Album> {
        (0..count)
            .map(|index| Album {
                id: ItemId::provider(format!("saved-{index}")),
                ..Album::default()
            })
            .collect()
    }

    fn songs(mix: &[GenreItem], name: &str) -> usize {
        let id = format!("{name}-");
        mix.iter()
            .filter(|item| match item {
                GenreItem::Track(track) => {
                    track.provider_id().is_some_and(|own| own.starts_with(&id))
                }
                _ => false,
            })
            .count()
    }

    fn album_ids(mix: &[GenreItem]) -> HashSet<&str> {
        mix.iter()
            .filter_map(|item| match item {
                GenreItem::Album(album) => Some(album.id.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_mix_holds_the_library_songs_like_it_and_albums_of_both() {
        let (own, like) = (tracks("own", 60), tracks("like", 40));
        let mix = mixed(&own, &albums(20), &like, 42);

        assert_eq!(mix, mixed(&own, &albums(20), &like, 42));
        assert_eq!(mix.len(), LIMIT);
        assert_eq!(songs(&mix, "like"), SIMILAR_COUNT);
        assert_eq!(songs(&mix, "own"), LIMIT - SIMILAR_COUNT - ALBUM_COUNT);
        let ids = album_ids(&mix);
        assert_eq!(ids.len(), ALBUM_COUNT);
        let saved = ids.iter().filter(|id| id.starts_with("saved-")).count();
        assert_eq!(saved, ALBUM_COUNT / 2);
        for rows in mix.chunks(ALBUM_EVERY) {
            assert_eq!(album_ids(rows).len(), 1, "every column has an album");
        }
        for latest in own.into_iter().take(4) {
            assert!(
                mix.contains(&GenreItem::Track(latest)),
                "the latest songs are always there"
            );
        }
    }

    #[test]
    fn what_is_missing_is_made_up_for() {
        let alone = mixed(&tracks("own", 60), &[], &[], 7);
        assert_eq!(alone.len(), LIMIT);
        assert_eq!(album_ids(&alone).len(), ALBUM_COUNT);
        assert_eq!(songs(&alone, "own"), LIMIT - ALBUM_COUNT);

        let few = mixed(&tracks("own", 3), &[], &tracks("like", 40), 7);
        assert_eq!(few.len(), LIMIT);
        assert_eq!(songs(&few, "own"), 3);

        assert!(mixed(&[], &[], &[], 7).is_empty());
        assert_eq!(mixed(&[], &albums(2), &[], 7).len(), 2);
    }

    #[test]
    fn songs_like_the_library_come_from_as_many_artists_as_they_can() {
        let own = tracks("own", 60);
        // Two songs each by artists 30 to 53, whom the library knows but the mix may not show.
        let like: Vec<Track> = (0..48)
            .map(|index| track("like", index, 30 + index / 2))
            .collect();
        for seed in 0..20 {
            let mix = mixed(&own, &[], &like, seed);
            let artists: Vec<&str> = mix
                .iter()
                .filter_map(|item| match item {
                    GenreItem::Track(track) => Some(&*track.artists),
                    _ => None,
                })
                .collect();
            let unique: HashSet<&str> = artists.iter().copied().collect();
            assert_eq!(unique.len(), artists.len());
        }
    }

    #[test]
    fn the_latest_songs_are_told_by_their_dates() {
        let mut own = tracks("own", 60);
        for (index, song) in own.iter_mut().enumerate() {
            song.added_at = Some(index as i64);
        }
        let mix = mixed(&own, &[], &[], 7);
        for latest in own.into_iter().rev().take(LIMIT.div_ceil(3) - 2) {
            assert!(mix.contains(&GenreItem::Track(latest)));
        }
    }

    #[test]
    fn unplayable_songs_and_singles_stay_out() {
        let mut own = tracks("own", 40);
        for (index, song) in own.iter_mut().enumerate() {
            song.playable = index % 2 == 0;
            song.album = format!("{} - Single", song.name).into();
        }
        let mut saved = albums(3);
        for album in &mut saved {
            album.release_type = ReleaseType::Single;
        }
        let mix = mixed(&own, &saved, &[], 7);
        assert_eq!(songs(&mix, "own"), 20);
        assert!(album_ids(&mix).is_empty());
    }

    /// A radio of the same songs whatever it is seeded with, or one that never answers.
    struct Fake(Option<Vec<Track>>);

    #[async_trait]
    impl Radio for Fake {
        async fn track_radio(
            &self,
            _: &str,
            _: Option<&str>,
        ) -> Result<(Vec<Track>, Option<String>)> {
            match &self.0 {
                Some(tracks) => Ok((tracks.clone(), None)),
                None => std::future::pending().await,
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_radio_brings_no_song_the_library_has() {
        let own = tracks("own", 30);
        let mut radio = own[..10].to_vec();
        // The catalog's copy of a song in the library, under an id of its own.
        radio.push(Track {
            id: Some(TrackId::from("like-twin".to_owned())),
            ..own[0].clone()
        });
        radio.extend(tracks("like", 2));

        let mix = library_mix(&own, &[], Some(&Fake(Some(radio))), None).await;
        assert_eq!(songs(&mix, "like"), 2);
        assert_eq!(mix.len(), LIMIT);

        let silent = library_mix(&own, &[], Some(&Fake(None)), None).await;
        assert_eq!(silent.len(), LIMIT, "the library fills in for the radio");
    }

    fn shelf(title: &str, id: usize) -> GenreSection {
        GenreSection {
            title: title.to_owned(),
            items: vec![GenreItem::Track(track(title, id, id))],
            more: None,
        }
    }

    fn titles(page: &[GenreSection]) -> Vec<&str> {
        page.iter().map(|section| section.title.as_str()).collect()
    }

    #[test]
    fn what_was_played_and_what_is_new_lead_every_page_once() {
        let played = shelf(PLAYED_TITLE, 1);
        let editors = GenreSection {
            more: Some(SectionLink::Picks),
            ..shelf(EDITORS_TITLE, 1)
        };
        let feed = [
            shelf("Mixes", 2),
            shelf("Recently Played", 2),
            shelf("New releases for you", 2),
        ];
        let page = composed(&feed, Some(&played), &albums(1), Some(&editors), None, None);
        assert_eq!(
            titles(&page),
            [PLAYED_TITLE, RELEASES_TITLE, EDITORS_TITLE, "Mixes"]
        );

        // With nothing to put in their place the service's own lead.
        let page = composed(&feed, None, &[], None, None, None);
        assert_eq!(
            titles(&page),
            ["Recently Played", "New releases for you", "Mixes"]
        );

        // A shelf the provider names by the key is its own live one.
        let own = [
            shelf("Mixes", 2),
            shelf(NEWEST_TITLE, 2),
            shelf(PLAYED_TITLE, 2),
        ];
        let page = composed(&own, Some(&played), &[], None, None, None);
        assert_eq!(titles(&page), [PLAYED_TITLE, NEWEST_TITLE, "Mixes"]);
        assert_eq!(page[0], own[2]);
    }

    #[test]
    fn a_drawn_page_keeps_its_shelves_in_place() {
        let feed = [shelf("Mixes", 2), shelf("New releases", 2)];
        let drawn = composed(&feed, None, &[], None, None, None);
        let played = shelf(PLAYED_TITLE, 1);
        let page = composed(&feed, Some(&played), &albums(1), None, None, Some(&drawn));
        assert_eq!(titles(&page), ["New releases", "Mixes", PLAYED_TITLE]);
    }

    #[test]
    fn a_shelf_of_plays_holds_each_album_once() {
        let loose = Track {
            album_id: None,
            ..track("loose", 0, 0)
        };
        let again = Track {
            id: Some(TrackId::from("another")),
            ..track("song", 1, 1)
        };
        let plays = [
            track("song", 1, 1),
            loose.clone(),
            again,
            track("song", 2, 2),
            loose,
        ];
        let shelf = played_shelf(&plays).unwrap();
        let ids: Vec<&str> = shelf
            .items
            .iter()
            .map(|item| match item {
                GenreItem::Album(album) => album.id.as_str(),
                GenreItem::Track(track) => track.provider_id().unwrap(),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(ids, ["album-song-1", "loose-0", "album-song-2"]);
        assert!(played_shelf(&[]).is_none());
        let many = played_shelf(&tracks("song", ADDED_LIMIT + 5)).unwrap();
        assert_eq!(many.items.len(), ADDED_LIMIT);
    }

    #[test]
    fn picks_leave_out_what_was_played_lately() {
        let song = GenreItem::Track(track("own", 1, 1));
        let album = GenreItem::Album(albums(1).remove(0));
        let other = GenreItem::Track(track("own", 2, 2));
        let picks = [song.clone(), other.clone(), album.clone()];
        let shown = quick_picks(&[album.clone(), song.clone()], &picks);
        assert_eq!(shown, [album, song, other]);
    }

    #[test]
    fn stations_follow_plays_and_releases_and_stay_beside_the_shelf_before() {
        let stations = || Some(shelf(STATIONS_TITLE, 1));
        let (played, editors) = (shelf(PLAYED_TITLE, 1), shelf(EDITORS_TITLE, 1));
        let own = [shelf("one", 1), shelf("New releases", 1)];
        let page = composed(&own, Some(&played), &[], Some(&editors), stations(), None);
        assert_eq!(
            titles(&page),
            [
                PLAYED_TITLE,
                "New releases",
                STATIONS_TITLE,
                EDITORS_TITLE,
                "one"
            ]
        );
        let feed = [shelf("one", 1), shelf("two", 1)];
        let page = composed(&feed, None, &[], None, stations(), None);
        assert_eq!(titles(&page), [STATIONS_TITLE, "one", "two"]);

        let drawn = composed(&feed, None, &[], None, None, None);
        let late = composed(&feed, None, &[], None, stations(), Some(&drawn));
        assert_eq!(titles(&late), ["one", "two", STATIONS_TITLE]);

        // A shelf that leaves takes its place with it, so Stations moves up beside the one before.
        let feed = [shelf("one", 1), shelf("three", 1)];
        let page = composed(&feed, None, &[], None, stations(), Some(&late));
        assert_eq!(titles(&page), ["one", STATIONS_TITLE, "three"]);

        // Where the feed failed, Stations is all there is, and what comes later lands under it.
        let alone = composed(&[], None, &[], None, stations(), None);
        let page = composed(&feed, None, &[], None, stations(), Some(&alone));
        assert_eq!(titles(&page), [STATIONS_TITLE, "one", "three"]);
    }

    #[test]
    fn a_shelf_of_the_same_stations_gives_way() {
        let mut recovered = station("a");
        if let GenreItem::Station(station) = &mut recovered {
            station.cover = Some("another".to_owned());
        }
        let section = |title: &str, items: Vec<GenreItem>| GenreSection {
            title: title.to_owned(),
            items,
            more: None,
        };
        let feed = [
            section(
                "Picks",
                vec![station("a"), GenreItem::Playlist(playlist("p", false))],
            ),
            section("Stations for You", vec![station("b"), recovered]),
        ];
        let stations = || stations_shelf(true, &[], &feed, &[]);
        let page = composed(&feed, None, &[], None, stations(), None);
        assert_eq!(titles(&page), [STATIONS_TITLE, "Picks"]);
        assert_eq!(page[0].items, [station("a"), station("b")]);
        let again = composed(&feed, None, &[], None, stations(), Some(&page));
        assert_eq!(again, page);
        let mut linked = feed.clone();
        linked[1].more = Some(SectionLink::Shelf("all".to_owned()));
        let page = composed(&linked, None, &[], None, stations(), None);
        assert_eq!(titles(&page), [STATIONS_TITLE, "Picks", "Stations for You"]);
        // A provider whose stations do not play keeps its shelf.
        let page = composed(&feed, None, &[], None, None, None);
        assert_eq!(titles(&page), ["Picks", "Stations for You"]);
    }

    #[test]
    fn drawn_stations_only_take_new_cards_at_their_end() {
        let native = station("shared id");
        let smart = playlist("shared id", true);
        let mut renamed = smart.clone();
        renamed.name = "a changed name".to_owned();
        let stations = |plays: bool, smart: &[Playlist]| {
            stations_shelf(plays, std::slice::from_ref(&native), &[], smart)
        };
        let over = |drawn: Option<GenreSection>, fresh| {
            let drawn = composed(&[], None, &[], None, drawn, None);
            let page = composed(&[], None, &[], None, fresh, Some(&drawn));
            page.into_iter().next().unwrap().items
        };

        let fresh = || stations(true, std::slice::from_ref(&renamed));
        let first = stations(false, std::slice::from_ref(&smart));
        assert_eq!(
            over(first, fresh()),
            [GenreItem::Playlist(smart), native.clone()]
        );
        assert_eq!(
            over(stations(true, &[]), fresh()),
            [native.clone(), GenreItem::Playlist(renamed.clone())]
        );

        let many: Vec<_> = (0..ADDED_LIMIT)
            .map(|index| playlist(&format!("playlist {index}"), true))
            .collect();
        let full = over(stations(true, &[]), stations(false, &many));
        assert_eq!(full.len(), ADDED_LIMIT);
        assert_eq!(full[0], native);
    }

    fn playlist(id: &str, read_only: bool) -> Playlist {
        Playlist {
            id: ItemId::provider(id),
            name: id.to_owned(),
            read_only,
            ..Playlist::default()
        }
    }

    fn station(id: &str) -> GenreItem {
        GenreItem::Station(Station {
            id: ItemId::provider(id),
            name: id.to_owned(),
            cover: None,
        })
    }

    #[test]
    fn the_shelf_keeps_item_types_and_deduplicates_stations_from_the_feed() {
        let personal = station("personal");
        let recent = [personal.clone(), station("recent")];
        let sections = [GenreSection {
            items: vec![
                GenreItem::Playlist(playlist("ordinary", false)),
                personal.clone(),
            ],
            ..GenreSection::default()
        }];
        let smart = playlist("from rules", true);
        let shelf = stations_shelf(true, &recent, &sections, std::slice::from_ref(&smart)).unwrap();
        assert_eq!(
            shelf.items,
            [personal, station("recent"), GenreItem::Playlist(smart)]
        );
        assert!(stations_shelf(false, &recent, &sections, &[]).is_none());
        assert!(stations_shelf(true, &[], &[], &[]).is_none());
    }

    #[derive(Default)]
    struct Rules {
        calls: std::sync::Mutex<Vec<String>>,
        cancelled: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl SmartPlaylists for Rules {
        async fn smart_playlist(&self, id: &str) -> anyhow::Result<SmartPlaylist> {
            let first = {
                let mut calls = self.calls.lock().unwrap();
                let first = !calls.iter().any(|called| called == id);
                calls.push(id.to_owned());
                first
            };
            if id == "slow" {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            if id.starts_with("stalled") {
                let _cancelled = std::mem::DropGuard::new(&self.cancelled, |count| {
                    count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                });
                return std::future::pending().await;
            }
            let rules = match id {
                "plain" => None,
                "first" if first => anyhow::bail!("connection reset"),
                "first" | "smart" | "later" | "slow" => Some(SmartRules::default()),
                _ if id.starts_with("recoverable") && first => anyhow::bail!("unavailable"),
                _ if id.starts_with("fast") || id.starts_with("recoverable") => {
                    Some(SmartRules::default())
                }
                _ => panic!("unexpected rules lookup: {id}"),
            };
            Ok(SmartPlaylist {
                rules,
                synced: id == "smart",
                ..SmartPlaylist::default()
            })
        }

        async fn create_smart_playlist(&self, _: &str, _: &SmartRules) -> anyhow::Result<String> {
            unreachable!();
        }

        async fn update_smart_playlist(
            &self,
            _: &str,
            _: SmartPlaylistUpdate,
        ) -> anyhow::Result<SmartPlaylist> {
            unreachable!();
        }
    }

    #[tokio::test]
    async fn a_partial_rules_scan_retries_only_failures_in_listing_order() {
        let smart = playlist("smart", true);
        let first = playlist("first", true);
        let rules = Rules::default();
        let candidates = vec![
            playlist("manual", false),
            playlist("plain", true),
            first.clone(),
            smart.clone(),
            smart.clone(),
        ];
        let scan = smart_playlists(candidates, &rules).await;
        assert!(scan.incomplete());
        assert_eq!(scan.playlists().collect::<Vec<_>>(), [&smart]);

        let scan = scan.retry(&rules).await;
        assert!(!scan.incomplete());
        assert_eq!(scan.playlists().collect::<Vec<_>>(), [&first, &smart]);
        assert_eq!(
            *rules.calls.lock().unwrap(),
            ["plain", "first", "smart", "first"]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_lookup_releases_the_cards_after_its_deadline() {
        let rules = Rules::default();
        let smart = playlist("smart", true);
        let began = tokio::time::Instant::now();
        let scan = smart_playlists(vec![playlist("stalled", true), smart.clone()], &rules).await;

        assert_eq!(began.elapsed(), RULE_WAIT);
        assert!(scan.incomplete());
        assert_eq!(scan.playlists().collect::<Vec<_>>(), [&smart]);
    }

    #[tokio::test(start_paused = true)]
    async fn fast_confirmations_do_not_displace_an_earlier_slow_card_at_the_limit() {
        let rules = Rules::default();
        let slow = playlist("slow", true);
        let candidates = [slow.clone()]
            .into_iter()
            .chain((0..ADDED_LIMIT + 20).map(|i| playlist(&format!("fast {i}"), true)))
            .collect();
        let scan = smart_playlists(candidates, &rules).await;
        assert_eq!(scan.playlists().next(), Some(&slow));
        assert_eq!(scan.playlists().count(), ADDED_LIMIT);
        assert!(!scan.incomplete());
        assert!(rules.calls.lock().unwrap().len() <= ADDED_LIMIT + RULE_READS);
    }

    #[tokio::test(start_paused = true)]
    async fn a_full_scan_retries_earlier_unresolved_cards_beyond_the_first_batch() {
        let rules = Rules::default();
        let earlier: Vec<_> = (0..12)
            .map(|i| playlist(&format!("recoverable {i}"), true))
            .collect();
        let candidates = earlier
            .iter()
            .cloned()
            .chain((0..ADDED_LIMIT).map(|i| playlist(&format!("fast {i}"), true)))
            .collect();
        let scan = smart_playlists(candidates, &rules).await;
        assert_eq!(scan.playlists().count(), ADDED_LIMIT);
        assert!(scan.incomplete());

        let scan = scan.retry(&rules).await;
        assert_eq!(
            scan.playlists().take(12).collect::<Vec<_>>(),
            earlier.iter().collect::<Vec<_>>()
        );
        assert_eq!(scan.playlists().count(), ADDED_LIMIT);
        assert!(!scan.incomplete());
    }

    #[tokio::test(start_paused = true)]
    async fn the_rules_budget_cancels_stalls_and_retries_unread_candidates_first() {
        use std::sync::atomic::Ordering;

        let rules = Rules::default();
        let smart = playlist("smart", true);
        let later = playlist("later", true);
        let stall = |i| playlist(&format!("stalled {i}"), true);
        let candidates = [stall(0), smart.clone()]
            .into_iter()
            .chain((1..8).map(stall))
            .chain([later.clone()])
            .chain((8..200).map(stall))
            .collect();
        let began = tokio::time::Instant::now();
        let scan = smart_playlists(candidates, &rules).await;

        assert_eq!(began.elapsed(), RULE_SCAN_WAIT);
        assert_eq!(scan.playlists().collect::<Vec<_>>(), [&smart]);
        assert!(scan.incomplete());
        assert_eq!(scan.entries.len(), 202);
        assert_eq!(rules.cancelled.load(Ordering::Relaxed), 8);

        let again = tokio::time::Instant::now();
        let scan = scan.retry(&rules).await;
        assert_eq!(again.elapsed(), RULE_SCAN_WAIT);
        assert_eq!(scan.playlists().collect::<Vec<_>>(), [&smart, &later]);
        assert!(scan.incomplete());
        let calls = rules.calls.lock().unwrap();
        assert_eq!(calls.iter().filter(|id| *id == "smart").count(), 1);
        assert_eq!(calls.iter().filter(|id| *id == "stalled 0").count(), 1);
        assert_eq!(calls[9], "later");
    }
}
