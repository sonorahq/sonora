//! Finding a song shared from another service on the listener's own provider. The sender's copy
//! plays as is when both are on the same service. Otherwise the song is looked up by its ISRC
//! where the provider can, and searched by its name where it cannot or the code finds nothing,
//! and only a candidate that is plainly the same recording is taken.

use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

use anyhow::Result;
use music::features::IsrcLookup;
use music::{MusicApi, SongRef, Track};

/// How far a found song's length may stray from the shared one before it is taken for another
/// recording, such as a radio edit or an extended mix.
const DRIFT: Duration = Duration::from_secs(10);
/// How close the lengths are for the two to count as the same cut.
const CLOSE: Duration = Duration::from_secs(3);
/// Words that make a title or an album another recording of the song, or not the artist's own:
/// a concert, a remix, a cover. A remaster or a year is left out, since it is the same
/// performance. Each is matched as the start of a word, so `remix` also covers `remixed`, and
/// a word that has to stand whole goes into [`WHOLE`] instead.
const VERSIONS: &[&str] = &[
    "acapella",
    "acoustic",
    "bootleg",
    "cover",
    "demo",
    "drumless",
    "extended",
    "famous",
    "instrumental",
    "karaoke",
    "live",
    "nightcore",
    "orchestral",
    "rehearsal",
    "remix",
    "reverb",
    "rmx",
    "slowed",
    "sped",
    "tribute",
    "unplugged",
];
/// Version words that count only as whole words, since the start of one opens another word that
/// says nothing about the recording: `edit` would otherwise catch the `Edition` of an album.
const WHOLE: &[&str] = &["edit"];

/// The provider the listener is signed in to, as far as finding a song needs it.
#[derive(Clone, Copy)]
pub struct Here<'a> {
    /// The provider's kind, as [`music::MusicProvider::kind`] names it.
    pub provider: &'a str,
    pub api: &'a dyn MusicApi,
    /// The provider's ISRC lookup, when it has one.
    pub isrc: Option<&'a dyn IsrcLookup>,
}

/// What vouches for a candidate being the shared song, from the strongest proof down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proof {
    /// It is the very copy the sharer named, read from this provider by that id.
    Same,
    /// The provider listed it under the song's ISRC, so its name may differ, as a title
    /// localised for another storefront does.
    Isrc,
    /// It only came up in a search, so its name, artist and length have to agree.
    Name,
}

/// A song found on the provider, and how sure the match is, so a caller can say in its log why
/// the listener hears this recording and not another.
pub struct Hit {
    pub track: Track,
    /// What vouches for it being the song.
    pub proof: Proof,
    /// How far its length is from the shared song's, when both are known.
    pub drift: Option<Duration>,
    /// How well it fitted among the candidates, for a song that had to be scored at all.
    pub score: Option<u32>,
}

/// How well one candidate fits, once it can be the song at all.
struct Fit {
    score: u32,
    proof: Proof,
    drift: Option<Duration>,
}

/// A title split into what names the song, the rest of it folded, and the version words that
/// rest carries.
#[derive(Debug, PartialEq, Eq)]
struct Title {
    base: String,
    /// The song's name after a ` - `, as in `プラスティック・ラブ - Plastic Love`, where a service
    /// gives the title in two languages.
    aside: Option<String>,
    decoration: String,
    versions: BTreeSet<&'static str>,
}

/// What every candidate is held against: the shared song's title, its artists, and the version
/// words its title and album may carry anywhere, which a candidate's album is then allowed to
/// carry too.
struct Wanted<'a> {
    song: &'a SongRef,
    title: Title,
    /// Every artist folded whole and, split on `,`, `&` and `;`, part by part, since a service
    /// such as YouTube can name all of a song's artists as one.
    artists: Vec<String>,
    allowed: BTreeSet<&'static str>,
}

/// Finds `song` on the provider `here`, or `None` when nothing there is plainly the same
/// recording. A failed ISRC lookup falls back to the search, and only a failed search fails.
pub async fn find(song: &SongRef, here: Here<'_>) -> Result<Option<Hit>> {
    if let Some(origin) = &song.origin
        && origin.provider == here.provider
    {
        match here.api.track(&origin.id).await {
            Ok(track) if track.playable => {
                let drift = drift(song.duration, track.duration);
                return Ok(Some(Hit {
                    track,
                    proof: Proof::Same,
                    drift,
                    score: None,
                }));
            }
            Ok(_) => log::debug!("matching: the shared copy does not play here, looking further"),
            Err(error) => log::debug!("matching: cannot read the shared copy: {error:#}"),
        }
    }
    if let (Some(isrc), Some(lookup)) = (&song.isrc, here.isrc) {
        match lookup.by_isrc(isrc).await {
            Ok(found) => {
                if let Some(hit) = best(song, found, Proof::Isrc) {
                    return Ok(Some(hit));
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

/// The best of `found` that is `song`, and what vouches for it. Among candidates that fit, the
/// earliest release and the most popular one gain, since the artist's original comes out before
/// any compilation, cover or concert that reuses it. A tie goes to whichever the provider listed
/// first.
fn best(song: &SongRef, found: Vec<Track>, proof: Proof) -> Option<Hit> {
    let wanted = Wanted::of(song);
    let fits: Vec<(Fit, Track)> = found
        .into_iter()
        .enumerate()
        .filter_map(|(rank, track)| {
            let listed = 10u32.saturating_sub(2 * u32::try_from(rank).unwrap_or(u32::MAX));
            let fit = fit(&wanted, &track, proof)?;
            let score = fit.score + listed;
            Some((Fit { score, ..fit }, track))
        })
        .collect();
    let earliest = fits
        .iter()
        .filter_map(|(_, track)| track.release_date)
        .min()
        .map(|date| date.year());
    let popular = fits
        .iter()
        .map(|(_, track)| track.popularity)
        .max()
        .filter(|most| *most > 0);
    fits.into_iter()
        .map(|(fit, track)| {
            let original =
                earliest.is_some() && track.release_date.map(|date| date.year()) == earliest;
            let liked = popular == Some(track.popularity);
            let score = fit.score + u32::from(original) * 25 + u32::from(liked) * 15;
            (Fit { score, ..fit }, track)
        })
        .enumerate()
        .max_by_key(|(rank, (fit, _))| (fit.score, Reverse(*rank)))
        .map(|(_, (fit, track))| Hit {
            track,
            proof: fit.proof,
            drift: fit.drift,
            score: Some(fit.score),
        })
}

/// How well `track` fits the song, or `None` when it cannot be the same recording. A track
/// carrying the song's ISRC is the recording whatever `proof` says. A search hit has to carry
/// the song's name and versions, be the main artist's own, and run about as long.
fn fit(wanted: &Wanted, track: &Track, proof: Proof) -> Option<Fit> {
    let song = wanted.song;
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
    let drift = drift(song.duration, track.duration);
    let named = title.names(&wanted.title);
    let credits = credits(track);
    let leads = credits
        .first()
        .is_some_and(|lead| wanted.artists.iter().any(|artist| alike(lead, artist)));
    let credited = wanted
        .artists
        .iter()
        .any(|artist| credits.iter().any(|name| alike(name, artist)));
    let plain_album = markers(&track.album).is_subset(&wanted.allowed);
    let same_versions = title.versions == wanted.title.versions;
    if proof == Proof::Name
        && (!named
            || !leads
            || !same_versions
            || drift > Some(DRIFT)
            || (!plain_album && !song.album.is_empty()))
    {
        return None;
    }

    let mut score = 0;
    score += u32::from(same_isrc) * 100;
    score += u32::from(same_versions) * 40;
    score += u32::from(plain_album) * 30;
    score += match drift {
        Some(drift) if drift <= CLOSE => 30,
        Some(drift) if drift <= DRIFT => 10,
        _ => 0,
    };
    score += u32::from(named) * 20;
    score += u32::from(leads) * 20;
    score += u32::from(credited) * 10;
    score +=
        u32::from(!song.album.is_empty() && alike(&fold(&track.album), &fold(&song.album))) * 20;
    score += u32::from(title.decoration == wanted.title.decoration) * 15;
    score += u32::from(track.explicit == song.explicit) * 10;
    Some(Fit {
        score,
        proof,
        drift,
    })
}

/// The artists credited on `track`, folded, main artist first.
fn credits(track: &Track) -> Vec<String> {
    match track.artist_refs.is_empty() {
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
    }
}

impl fmt::Display for Proof {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Same => "the shared copy itself",
            Self::Isrc => "its ISRC",
            Self::Name => "a search",
        })
    }
}

impl<'a> Wanted<'a> {
    fn of(song: &'a SongRef) -> Self {
        let mut allowed = markers(&song.title);
        allowed.extend(markers(&song.album));
        let artists = song
            .artists
            .iter()
            .flat_map(|artist| {
                std::iter::once(artist.as_str()).chain(artist.split([',', '&', ';']))
            })
            .map(fold)
            .filter(|name| !name.is_empty())
            .collect();
        Self {
            song,
            title: Title::read(&song.title),
            artists,
            allowed,
        }
    }
}

impl Title {
    /// Splits `title` into the text outside brackets and before a ` - `, which names the song,
    /// and the rest, with the version words found in it.
    fn read(title: &str) -> Self {
        let bare = bare(title);
        let decoration = &title[bare.len()..];
        let aside = title
            .split_once(" - ")
            .map(|(_, rest)| fold(self::bare(rest)))
            .filter(|aside| !aside.is_empty());
        Self {
            base: fold(bare),
            aside,
            decoration: fold(decoration),
            versions: markers(decoration),
        }
    }

    /// Whether this title and `other` name the same song, in either language a ` - ` holds.
    fn names(&self, other: &Title) -> bool {
        self.spellings()
            .any(|mine| other.spellings().any(|name| alike(mine, name)))
    }

    fn spellings(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.base.as_str()).chain(self.aside.as_deref())
    }
}

/// The version words anywhere in `text`.
fn markers(text: &str) -> BTreeSet<&'static str> {
    fold_spaced(text)
        .split_whitespace()
        .filter_map(|word| {
            VERSIONS
                .iter()
                .find(|version| word.starts_with(**version))
                .or_else(|| WHOLE.iter().find(|version| word == **version))
        })
        .copied()
        .collect()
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

/// How far two lengths are apart, or `None` when either is unknown.
fn drift(song: Duration, track: Duration) -> Option<Duration> {
    match (song.is_zero(), track.is_zero()) {
        (false, false) => Some(song.abs_diff(track)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use music::{ArtistRef, Isrc, ReleaseDate, TrackMeta};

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
        best(song, found, proof).map(|hit| hit.track.name)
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

    /// A radio edit runs within the drift of the album version, and the two part ways at the
    /// cut, so the members would hear different audio from there on.
    #[test]
    fn a_radio_edit_is_another_cut_while_an_edition_is_not() {
        let wanted = song("Blue Monday", "New Order", 447);
        let found = vec![track("Blue Monday - Radio Edit", "New Order", 445)];
        assert_eq!(picked(&wanted, found, Proof::Name), None);
        let reissued = Track {
            album: "Power, Corruption & Lies (Deluxe Edition)".into(),
            ..track("Blue Monday", "New Order", 447)
        };
        assert!(picked(&wanted, vec![reissued], Proof::Name).is_some());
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
        assert_eq!(chosen.track.track_number, 3);
    }

    fn dated(mut track: Track, date: &str) -> Track {
        track.release_date = ReleaseDate::parse(date);
        track
    }

    fn on(mut track: Track, album: &str) -> Track {
        track.album = album.into();
        track
    }

    #[test]
    fn a_tie_goes_to_the_first_listed() {
        let wanted = song("Song", "Artist", 200);
        let mut first = track("Song", "Artist", 200);
        first.track_number = 1;
        let mut second = track("Song", "Artist", 200);
        second.track_number = 2;
        let chosen = best(&wanted, vec![first, second], Proof::Name).unwrap();
        assert_eq!(chosen.track.track_number, 1);
    }

    #[test]
    fn the_original_release_wins_over_a_later_compilation() {
        let mut wanted = song("Smells Like Teen Spirit", "Nirvana", 301);
        wanted.isrc = Isrc::read("USGF19942501");
        let found = vec![
            on(
                dated(
                    track("Smells Like Teen Spirit", "Nirvana", 301),
                    "2019-05-01",
                ),
                "Best Clean Hits",
            ),
            on(
                dated(
                    track("Smells Like Teen Spirit", "Nirvana", 301),
                    "1991-09-24",
                ),
                "Nevermind",
            ),
        ];
        let chosen = best(&wanted, found, Proof::Isrc).unwrap();
        assert_eq!(&*chosen.track.album, "Nevermind");
    }

    #[test]
    fn a_concert_album_loses_to_the_studio_one() {
        let typed = song("Bohemian Rhapsody", "Queen", 0);
        let found = vec![
            on(
                track("Bohemian Rhapsody", "Queen", 360),
                "Live at Rock in Rio",
            ),
            on(
                track("Bohemian Rhapsody", "Queen", 354),
                "A Night at the Opera",
            ),
        ];
        let chosen = best(&typed, found.clone(), Proof::Name).unwrap();
        assert_eq!(&*chosen.track.album, "A Night at the Opera");

        let mut known = song("Bohemian Rhapsody", "Queen", 354);
        known.album = "A Night at the Opera".into();
        let concert = vec![found[0].clone()];
        assert_eq!(picked(&known, concert, Proof::Name), None);
    }

    #[test]
    fn a_cover_crediting_the_original_artist_second_is_dropped() {
        let wanted = song("Bohemian Rhapsody", "Queen", 0);
        let mut cover = track("Bohemian Rhapsody", "ASU Marching Band", 300);
        cover.artist_refs = vec![
            ArtistRef {
                name: "ASU Marching Band".into(),
                ..ArtistRef::default()
            },
            ArtistRef {
                name: "Queen".into(),
                ..ArtistRef::default()
            },
        ]
        .into();
        assert_eq!(picked(&wanted, vec![cover], Proof::Name), None);
    }

    #[test]
    fn a_plain_title_wins_over_a_guest_version() {
        let wanted = song("bad guy", "Billie Eilish", 0);
        let found = vec![
            track("bad guy (with Justin Bieber)", "Billie Eilish", 195),
            track("bad guy", "Billie Eilish", 194),
        ];
        assert_eq!(
            picked(&wanted, found, Proof::Name).as_deref(),
            Some("bad guy")
        );
    }

    #[test]
    fn a_drumless_cut_is_another_recording() {
        let wanted = song("Get Lucky", "Daft Punk", 0);
        let found = vec![track("Get Lucky (Drumless Edition)", "Daft Punk", 369)];
        assert_eq!(picked(&wanted, found, Proof::Name), None);
    }

    #[test]
    fn artists_joined_into_one_name_still_lead() {
        let wanted = song(
            "Get Lucky (feat. Pharrell Williams and Nile Rodgers)",
            "Daft Punk, Pharrell Williams, & Nile Rodgers",
            370,
        );
        let found = vec![track("Get Lucky", "Daft Punk", 369)];
        assert!(picked(&wanted, found, Proof::Name).is_some());
        let duo = song("The Boxer", "Simon & Garfunkel", 308);
        let found = vec![track("The Boxer", "Simon & Garfunkel", 308)];
        assert!(picked(&duo, found, Proof::Name).is_some());
    }

    #[test]
    fn a_title_in_two_languages_names_the_song() {
        let wanted = song("Plastic Love", "Mariya Takeuchi", 294);
        let found = vec![track(
            "プラスティック・ラブ - Plastic Love",
            "Mariya Takeuchi",
            295,
        )];
        assert!(picked(&wanted, found, Proof::Name).is_some());
        let wanted = song(
            "プラスティック・ラブ - Plastic Love",
            "Mariya Takeuchi",
            295,
        );
        let found = vec![
            track(
                "プラスティック・ラブ (Live) - Plastic Love (Live)",
                "Mariya Takeuchi",
                295,
            ),
            track("Plastic Love", "Mariya Takeuchi", 294),
        ];
        assert_eq!(
            picked(&wanted, found, Proof::Name).as_deref(),
            Some("Plastic Love")
        );
    }

    #[test]
    fn the_query_drops_decoration() {
        let wanted = song("Song (feat. Someone) - Radio Edit", "Artist", 200);
        assert_eq!(query(&wanted), "Artist Song");
        assert_eq!(bare("(Interlude)"), "(Interlude)");
    }
}
