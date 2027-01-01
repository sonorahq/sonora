//! Listening figures drawn from the plays Sonora has kept on this device.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use music::{ItemId, Track, TrackId};

/// How far back a stats page counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsRange {
    Week,
    Month,
    #[default]
    All,
}

impl StatsRange {
    pub const ALL: [Self; 3] = [Self::Week, Self::Month, Self::All];

    pub fn key(self) -> &'static str {
        match self {
            Self::Week => "stats-range-week",
            Self::Month => "stats-range-month",
            Self::All => "stats-range-all",
        }
    }
}

/// One song, artist or album and how often it was played in the chosen range.
#[derive(Clone, Debug)]
pub struct RankedPlay {
    pub name: String,
    pub detail: String,
    pub plays: usize,
    pub listened: Duration,
    pub cover: Option<String>,
    pub track: Option<TrackId>,
    pub item: Option<ItemId>,
}

/// What the kept plays add up to.
#[derive(Clone, Debug, Default)]
pub struct ListeningStats {
    pub plays: usize,
    pub tracks: usize,
    pub artists: usize,
    pub albums: usize,
    pub listened: Duration,
    /// Days in a row, ending today or yesterday, with at least one kept play.
    pub streak: usize,
    pub today_plays: usize,
    pub today_listened: Duration,
    pub top_tracks: Vec<RankedPlay>,
    pub top_artists: Vec<RankedPlay>,
    pub top_albums: Vec<RankedPlay>,
    /// Plays on each weekday, Monday first.
    pub weekdays: [usize; 7],
    /// Plays in each hour of the day.
    pub hours: [usize; 24],
}

const TOP: usize = 8;

/// Adds up `tracks`, newest or oldest alike, for `range` as of `now` in `zone`.
pub fn listening_stats(
    tracks: &[Track],
    range: StatsRange,
    now: Timestamp,
    zone: &TimeZone,
) -> ListeningStats {
    let today = now.to_zoned_datetime(zone.clone()).date();
    let mut stats = ListeningStats {
        streak: streak(tracks, today, zone),
        ..ListeningStats::default()
    };
    let mut track_plays: HashMap<String, RankedPlay> = HashMap::new();
    let mut artist_plays: HashMap<String, RankedPlay> = HashMap::new();
    let mut album_plays: HashMap<String, RankedPlay> = HashMap::new();
    let mut seen_tracks = HashSet::new();
    let mut seen_artists = HashSet::new();
    let mut seen_albums = HashSet::new();

    for track in tracks {
        if let Some(at) = track.added_at
            && let Some(day) = day_of(at, zone)
            && day == today
        {
            stats.today_plays += 1;
            stats.today_listened = stats.today_listened.saturating_add(track.duration);
        }
        if !in_range(track.added_at, range, now) {
            continue;
        }
        stats.plays += 1;
        stats.listened = stats.listened.saturating_add(track.duration);

        let track_key = track
            .id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{}\u{1f}{}", track.name, track.artists));
        seen_tracks.insert(track_key.clone());
        bump(
            &mut track_plays,
            track_key,
            RankedPlay {
                name: track.name.clone(),
                detail: track.artists.to_string(),
                plays: 0,
                listened: Duration::ZERO,
                cover: track.cover.as_ref().map(ToString::to_string),
                track: track.id.clone(),
                item: track.album_id.clone(),
            },
            track.duration,
        );

        let (artist_key, artist) = artist_of(track);
        if !artist_key.is_empty() {
            seen_artists.insert(artist_key.clone());
            bump(&mut artist_plays, artist_key, artist, track.duration);
        }

        let album_name = track.album.trim();
        if !album_name.is_empty() {
            let album_key = track
                .album_id
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| album_name.to_owned());
            seen_albums.insert(album_key.clone());
            bump(
                &mut album_plays,
                album_key,
                RankedPlay {
                    name: album_name.to_owned(),
                    detail: match track.album_artist.is_empty() {
                        true => track.artists.to_string(),
                        false => track.album_artist.to_string(),
                    },
                    plays: 0,
                    listened: Duration::ZERO,
                    cover: track.cover.as_ref().map(ToString::to_string),
                    track: None,
                    item: track.album_id.clone(),
                },
                track.duration,
            );
        }

        if let Some(at) = track.added_at
            && let Some(stamp) = Timestamp::new(at, 0).ok()
        {
            let zoned = stamp.to_zoned_datetime(zone.clone());
            let weekday = zoned.date().weekday().to_monday_zero_offset() as usize;
            if weekday < 7 {
                stats.weekdays[weekday] += 1;
            }
            let hour = zoned.hour() as usize;
            if hour < 24 {
                stats.hours[hour] += 1;
            }
        }
    }

    stats.tracks = seen_tracks.len();
    stats.artists = seen_artists.len();
    stats.albums = seen_albums.len();
    stats.top_tracks = ranked(track_plays);
    stats.top_artists = ranked(artist_plays);
    stats.top_albums = ranked(album_plays);
    stats
}

fn in_range(at: Option<i64>, range: StatsRange, now: Timestamp) -> bool {
    let days = match range {
        StatsRange::All => return true,
        StatsRange::Week => 7,
        StatsRange::Month => 30,
    };
    let Some(at) = at else {
        return false;
    };
    at >= now.as_second() - days * 86_400
}

fn day_of(seconds: i64, zone: &TimeZone) -> Option<Date> {
    Timestamp::new(seconds, 0)
        .ok()
        .map(|stamp| stamp.to_zoned_datetime(zone.clone()).date())
}

fn streak(tracks: &[Track], today: Date, zone: &TimeZone) -> usize {
    let days: HashSet<Date> = tracks
        .iter()
        .filter_map(|track| track.added_at.and_then(|at| day_of(at, zone)))
        .collect();
    let mut cursor = match days.contains(&today) {
        true => today,
        false => match today.yesterday() {
            Ok(yesterday) if days.contains(&yesterday) => yesterday,
            _ => return 0,
        },
    };
    let mut streak = 0;
    while days.contains(&cursor) {
        streak += 1;
        let Ok(previous) = cursor.yesterday() else {
            break;
        };
        cursor = previous;
    }
    streak
}

fn artist_of(track: &Track) -> (String, RankedPlay) {
    if let Some(artist) = track.artist_refs.first() {
        let key = artist
            .id
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_else(|| artist.name.clone());
        return (
            key,
            RankedPlay {
                name: artist.name.clone(),
                detail: String::new(),
                plays: 0,
                listened: Duration::ZERO,
                cover: None,
                track: None,
                item: artist.id.clone(),
            },
        );
    }
    let name = track.artists.trim();
    (
        name.to_owned(),
        RankedPlay {
            name: name.to_owned(),
            detail: String::new(),
            plays: 0,
            listened: Duration::ZERO,
            cover: None,
            track: None,
            item: None,
        },
    )
}

fn bump(
    into: &mut HashMap<String, RankedPlay>,
    key: String,
    mut row: RankedPlay,
    duration: Duration,
) {
    match into.entry(key) {
        std::collections::hash_map::Entry::Occupied(mut occupied) => {
            let entry = occupied.get_mut();
            entry.plays += 1;
            entry.listened = entry.listened.saturating_add(duration);
            if entry.cover.is_none() {
                entry.cover = row.cover.take();
            }
        }
        std::collections::hash_map::Entry::Vacant(vacant) => {
            row.plays = 1;
            row.listened = duration;
            vacant.insert(row);
        }
    }
}

fn ranked(plays: HashMap<String, RankedPlay>) -> Vec<RankedPlay> {
    let mut rows: Vec<_> = plays.into_values().collect();
    rows.sort_by(|left, right| {
        right
            .plays
            .cmp(&left.plays)
            .then_with(|| right.listened.cmp(&left.listened))
            .then_with(|| left.name.cmp(&right.name))
    });
    rows.truncate(TOP);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn track(name: &str, artist: &str, album: &str, at: i64, secs: u64) -> Track {
        Track {
            name: name.to_owned(),
            artists: Arc::from(artist),
            album: Arc::from(album),
            duration: Duration::from_secs(secs),
            added_at: Some(at),
            playable: true,
            ..Track::default()
        }
    }

    #[test]
    fn ranks_the_song_played_most_and_counts_a_streak() {
        // Midday, so a play a minute earlier is still the same local day.
        let now = Timestamp::new(1_704_110_400, 0).expect("a fixed instant");
        let day = 86_400;
        let tracks = [
            track("Night", "Ada", "Blue", now.as_second() - 60, 120),
            track("Night", "Ada", "Blue", now.as_second() - day, 120),
            track("Day", "Bea", "Red", now.as_second() - 120, 60),
        ];
        let stats = listening_stats(&tracks, StatsRange::All, now, &TimeZone::UTC);
        assert_eq!(stats.plays, 3);
        assert_eq!(stats.top_tracks[0].name, "Night");
        assert_eq!(stats.top_tracks[0].plays, 2);
        assert_eq!(stats.streak, 2);
        assert_eq!(stats.today_plays, 2);
    }

    #[test]
    fn a_week_leaves_out_an_older_play() {
        let now = Timestamp::new(1_704_110_400, 0).expect("a fixed instant");
        let tracks = [
            track("Now", "Ada", "Blue", now.as_second() - 60, 30),
            track("Then", "Ada", "Blue", now.as_second() - 10 * 86_400, 30),
        ];
        let stats = listening_stats(&tracks, StatsRange::Week, now, &TimeZone::UTC);
        assert_eq!(stats.plays, 1);
        assert_eq!(stats.top_tracks[0].name, "Now");
    }
}
