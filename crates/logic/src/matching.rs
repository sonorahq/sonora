//! Finding a song shared from another service on the listener's own provider. The sender's copy
//! plays as is when both are on the same service. Otherwise the song is looked up by its ISRC
//! where the provider can, and searched by its name where it cannot or the code finds nothing,
//! and only a candidate that is plainly the same recording is taken.

use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use music::features::IsrcLookup;
use music::{MusicApi, SongRef, Track};

/// How far a found song's length may stray from the shared one before it is taken for another
/// recording, such as a radio edit or an extended mix.
const DRIFT: Duration = Duration::from_secs(10);
/// How close the lengths are for the two to count as the same cut.
const CLOSE: Duration = Duration::from_secs(3);
/// Words in a title's brackets or after its dash that make it another recording of the song.
/// A remaster or a year is left out, since it is the same performance.
const VERSIONS: &[&str] = &[
    "acapella",
    "acoustic",
    "cover",
    "demo",
    "extended",
    "instrumental",
    "karaoke",
    "live",
    "nightcore",
    "orchestral",
    "remix",
    "reverb",
    "slowed",
    "sped",
    "unplugged",
];

/// The provider the listener is signed in to, as far as finding a song needs it.
pub struct Here<'a> {
    /// The provider's kind, as [`music::MusicProvider::kind`] names it.
    pub provider: &'a str,
    pub api: &'a dyn MusicApi,
    /// The provider's ISRC lookup, when it has one.
    pub isrc: Option<&'a dyn IsrcLookup>,
}

/// What vouches for a candidate being the shared song.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Proof {
    /// The provider listed it under the song's ISRC, so its name may differ, as a title
    /// localised for another storefront does.
    Isrc,
    /// It only came up in a search, so its name, artist and length have to agree.
    Name,
}

/// A title split into what names the song and the version words its decoration carries.
#[derive(Debug, PartialEq, Eq)]
struct Title {
    base: String,
    versions: BTreeSet<&'static str>,
}

/// Finds `song` on the provider `here`, or `None` when nothing there is plainly the same
/// recording. A failed ISRC lookup falls back to the search, and only a failed search fails.
pub async fn find(song: &SongRef, here: Here<'_>) -> Result<Option<Track>> {
    if let Some(origin) = &song.origin
        && origin.provider == here.provider
    {
        match here.api.track(&origin.id).await {
            Ok(track) if track.playable => return Ok(Some(track)),
            Ok(_) => log::debug!("matching: the shared copy does not play here, looking further"),
            Err(error) => log::debug!("matching: cannot read the shared copy: {error:#}"),
        }
    }
    if let (Some(isrc), Some(lookup)) = (&song.isrc, here.isrc) {
        match lookup.by_isrc(isrc).await {
            Ok(found) => {
                if let Some(track) = best(song, found, Proof::Isrc) {
                    return Ok(Some(track));
                }
            }
            Err(error) => log::debug!("matching: cannot look {isrc} up: {error:#}"),
        }
    }
    let found = here.api.search(&query(song)).await?;
    Ok(best(song, found, Proof::Name))
}

/// The search that finds `song` by name: its main artist and its title without decoration, the
/// way a person would type it. Decoration such as a featured artist often hides the song.
fn query(song: &SongRef) -> String {
    let title = bare(&song.title);
    match song.artist() {
        "" => title.to_owned(),
        artist => format!("{artist} {title}"),
    }
}

/// The best of `found` that is `song`, by how much more than the essentials agrees.
fn best(song: &SongRef, found: Vec<Track>, proof: Proof) -> Option<Track> {
    let wanted = Title::read(&song.title);
    found
        .into_iter()
        .filter_map(|track| Some((fit(song, &wanted, &track, proof)?, track)))
        .max_by_key(|(score, _)| *score)
        .map(|(_, track)| track)
}

/// How well `track` fits `song`, or `None` when it cannot be the same recording. A track
/// carrying the song's ISRC is the recording whatever `proof` says.
fn fit(song: &SongRef, wanted: &Title, track: &Track, proof: Proof) -> Option<u32> {
    if !track.playable {
        return None;
    }
    let same_isrc = song
        .isrc
        .as_ref()
        .zip(track.meta.isrc.as_deref().and_then(music::Isrc::read))
        .is_some_and(|(wanted, found)| *wanted == found);
    let proof = match same_isrc {
        true => Proof::Isrc,
        false => proof,
    };
    let title = Title::read(&track.name);
    let drift = match (song.duration.is_zero(), track.duration.is_zero()) {
        (false, false) => Some(song.duration.abs_diff(track.duration)),
        _ => None,
    };
    let named = alike(&title.base, &wanted.base);
    let credited = credited(&song.artists, track);
    if proof == Proof::Name
        && (!named || !credited || title.versions != wanted.versions || drift > Some(DRIFT))
    {
        return None;
    }

    let mut score = 0;
    score += u32::from(same_isrc) * 100;
    score += u32::from(title.versions == wanted.versions) * 40;
    score += match drift {
        Some(drift) if drift <= CLOSE => 30,
        Some(drift) if drift <= DRIFT => 10,
        _ => 0,
    };
    score += u32::from(named) * 20;
    score += u32::from(credited) * 20;
    score +=
        u32::from(!song.album.is_empty() && alike(&fold(&track.album), &fold(&song.album))) * 20;
    score += u32::from(track.explicit == song.explicit) * 10;
    Some(score)
}

/// Whether any of `artists` is credited on `track`.
fn credited(artists: &[String], track: &Track) -> bool {
    let named: Vec<String> = match track.artist_refs.is_empty() {
        true => track
            .artists
            .split([',', '&', ';'])
            .map(fold)
            .filter(|name| !name.is_empty())
            .collect(),
        false => track
            .artist_refs
            .iter()
            .map(|artist| fold(&artist.name))
            .collect(),
    };
    artists
        .iter()
        .map(|artist| fold(artist))
        .any(|artist| named.iter().any(|name| alike(name, &artist)))
}

impl Title {
    /// Splits `title` into the text outside brackets and before a ` - `, which names the song,
    /// and the version words found in the rest.
    fn read(title: &str) -> Self {
        let base = fold(bare(title));
        let decoration = &title[bare(title).len()..];
        let spaced = fold_spaced(decoration);
        let versions = spaced
            .split_whitespace()
            .filter_map(|word| VERSIONS.iter().find(|version| word.starts_with(**version)))
            .copied()
            .collect();
        Self { base, versions }
    }
}

/// `title` up to its first bracket or ` - `, so `Song (feat. X) - Live` names `Song`. A title
/// that opens with a bracket keeps its whole text, since nothing before it names the song.
fn bare(title: &str) -> &str {
    let end = [title.find(" - "), title.find(['(', '['])]
        .into_iter()
        .flatten()
        .filter(|&end| !title[..end].trim().is_empty())
        .min()
        .unwrap_or(title.len());
    title[..end].trim_end()
}

/// Whether two folded names are the same: equal, or one holding the other where the shorter is
/// at least half the longer, which forgives a dropped article or a trailing word.
fn alike(left: &str, right: &str) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let (short, long) = match left.len() <= right.len() {
        true => (left, right),
        false => (right, left),
    };
    long.contains(short) && short.len() * 2 >= long.len()
}

/// `text` folded for comparison: transliterated to ASCII, so an accent or a script does not
/// tell two spellings apart, and kept to lowercase letters and digits.
fn fold(text: &str) -> String {
    deunicode::deunicode(text)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|letter| letter.to_ascii_lowercase())
        .collect()
}

/// Like [`fold`], but with a space wherever anything else stood, so the words stay apart.
fn fold_spaced(text: &str) -> String {
    deunicode::deunicode(text)
        .chars()
        .map(|letter| match letter.is_ascii_alphanumeric() {
            true => letter.to_ascii_lowercase(),
            false => ' ',
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use music::{ArtistRef, Isrc, TrackMeta};

    use super::*;

    fn song(title: &str, artist: &str, secs: u64) -> SongRef {
        SongRef {
            title: title.into(),
            artists: vec![artist.into()],
            album: String::new(),
            duration: Duration::from_secs(secs),
            isrc: None,
            explicit: false,
            origin: None,
        }
    }

    fn track(title: &str, artist: &str, secs: u64) -> Track {
        Track {
            name: title.into(),
            artist_refs: vec![ArtistRef {
                name: artist.into(),
                ..ArtistRef::default()
            }]
            .into(),
            duration: Duration::from_secs(secs),
            playable: true,
            ..Track::default()
        }
    }

    fn picked(song: &SongRef, found: Vec<Track>, proof: Proof) -> Option<String> {
        best(song, found, proof).map(|track| track.name)
    }

    #[test]
    fn a_live_or_remixed_cut_is_another_recording() {
        let wanted = song("Blue Monday", "New Order", 447);
        let found = vec![
            track("Blue Monday (Live)", "New Order", 447),
            track("Blue Monday - Remix", "New Order", 447),
        ];
        assert_eq!(picked(&wanted, found, Proof::Name), None);
    }

    #[test]
    fn a_remaster_or_a_feature_is_the_same_song() {
        let wanted = song("Blue Monday", "New Order", 447);
        let found = vec![track(
            "Blue Monday (feat. Arthur Baker) - 2015 Remaster",
            "New Order",
            448,
        )];
        assert!(picked(&wanted, found, Proof::Name).is_some());
    }

    #[test]
    fn version_words_in_the_title_itself_do_not_count() {
        let wanted = song("Live and Let Die", "Wings", 192);
        let found = vec![track("Live and Let Die", "Wings", 192)];
        assert!(picked(&wanted, found, Proof::Name).is_some());
    }

    #[test]
    fn a_search_hit_of_another_length_or_artist_is_dropped() {
        let wanted = song("Hurt", "Johnny Cash", 218);
        let found = vec![
            track("Hurt", "Nine Inch Nails", 373),
            track("Hurt", "Johnny Cash", 260),
        ];
        assert_eq!(picked(&wanted, found, Proof::Name), None);
    }

    #[test]
    fn an_isrc_hit_is_taken_under_a_localised_title() {
        let wanted = song("Plastic Love", "Mariya Takeuchi", 294);
        let found = vec![track("プラスティック・ラブ", "竹内まりや", 294)];
        assert_eq!(picked(&wanted, found.clone(), Proof::Name), None);
        assert!(picked(&wanted, found, Proof::Isrc).is_some());
    }

    #[test]
    fn a_search_hit_carrying_the_isrc_wins_over_a_lookalike() {
        let mut wanted = song("Song", "Artist", 200);
        wanted.isrc = Isrc::read("GBAAP0300011");
        let mut proven = track("Song", "Artist", 200);
        proven.meta = TrackMeta {
            isrc: Some("GBAAP0300011".into()),
            ..TrackMeta::default()
        }
        .into();
        let mut lookalike = track("Song", "Artist", 200);
        lookalike.name = "Song ".into();
        let found = vec![lookalike, proven];
        assert_eq!(picked(&wanted, found, Proof::Name).as_deref(), Some("Song"));
    }

    #[test]
    fn accents_and_scripts_fold_together() {
        let wanted = song("Déjà Vu", "Beyoncé", 240);
        let found = vec![track("Deja Vu", "Beyonce", 241)];
        assert!(picked(&wanted, found, Proof::Name).is_some());
    }

    #[test]
    fn the_album_breaks_a_tie_between_releases() {
        let mut wanted = song("Song", "Artist", 200);
        wanted.album = "The Album".into();
        let mut single = track("Song", "Artist", 200);
        single.album = "Song - Single".into();
        let mut album = track("Song", "Artist", 200);
        album.album = "The Album".into();
        album.name = "Song".into();
        album.track_number = 3;
        let found = vec![single, album];
        let chosen = best(&wanted, found, Proof::Isrc).unwrap();
        assert_eq!(chosen.track_number, 3);
    }

    #[test]
    fn the_query_drops_decoration() {
        let wanted = song("Song (feat. Someone) - Radio Edit", "Artist", 200);
        assert_eq!(query(&wanted), "Artist Song");
        assert_eq!(bare("(Interlude)"), "(Interlude)");
    }
}
