//! A song's own page. It comes in parts, each asked for by itself, since a service answers for
//! some of them much sooner than for others: what the song is, who made it, what its uploader
//! wrote and how listeners took to it, who listens to it, what goes with it, how loud it is along
//! its length and what the listener has to do with it.

pub(crate) mod seen;
#[cfg(test)]
mod tests;
mod words;

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use archive::catalog::{SongHead, SongPeople as People};
use logic::ai::drop_marked;
use logic::description::{Pressed, pressable};
use logic::tally::Tally;
use logic::{credits, song, waveform};
use music::features::{
    AiMarks, CommentLikes, CommentWriting, Comments, Playcounts, Profiles, Radio, Reposts,
    TrackOpensDetails, Waveforms,
};
use music::{CoverSize, Features, TrackId};

use crate::comments::SongComments;
use crate::models::{Album, Track};
use crate::session::{Accounts, Signed};
use crate::{CoreError, Sonora};

/// How many songs the page offers to play after the open one.
const SIMILAR_LIMIT: usize = 15;

/// What the service of a song offers for it, so a page or a menu shows nothing it has no answer
/// for. Fans, likers, a description and counts have no entry here, since a service only tells
/// whether it has them by answering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct SongFeatures {
    /// Whether listeners leave comments on it, which `song_comments` reads.
    pub comments: bool,
    pub comment_likes: bool,
    /// Whether the listener can write comments and delete their own. Whoever uploaded the song may
    /// still have closed them, which `CommentSheet.closed` tells.
    pub comment_writing: bool,
    pub reposts: bool,
    /// Whether `song_waveform` may have an answer.
    pub waveform: bool,
    /// Whether `similar_songs` has an answer and the song starts a radio.
    pub similar: bool,
    /// Whether its songs carry a play count.
    pub plays: bool,
    /// Whether the title of a song in the player opens the song's page rather than its album's,
    /// since the songs of the service mostly stand on their own.
    pub title_opens_song: bool,
}

/// Somebody with an account at the service: a fan, a liker or the author of a comment.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct Person {
    /// Tells people apart. It may be empty where the service names somebody by name alone.
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    /// The profile that opens for them, on a service where accounts have a page.
    pub profile_id: Option<String>,
}

/// A day as far as the service knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SongDate {
    pub year: u32,
    pub month: Option<u8>,
    pub day: Option<u8>,
}

/// Where a song stands on its album.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongPlace {
    /// Every song of the album. One without a `track_number` goes by its place here.
    pub tracks: Vec<Track>,
    /// Where the open song is among them.
    pub at: u32,
    /// The songs around it, the ones from `shown_from` up to `shown_to`, which is not among them.
    /// The desktop lists those alone.
    pub shown_from: u32,
    pub shown_to: u32,
}

/// What a song is: the head of its page and the small print at the foot of it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongDetail {
    pub track: Track,
    /// The large cover of its album, or the song's own.
    pub cover: Option<String>,
    /// Nothing for a song that came out on none.
    pub album: Option<Album>,
    /// Nothing for a song that came out alone or whose album does not list it.
    pub place: Option<SongPlace>,
    pub released: Option<SongDate>,
    /// How often listeners played it.
    pub plays: Option<u64>,
    /// Its genres, moods and tags, each once.
    pub kinds: Vec<String>,
    /// The label of its album. Without one, `SongNotes.label` may name the song's own.
    pub label: Option<String>,
    /// Who its album is credited to, where that is somebody else than the song's artists.
    pub album_artist: Option<String>,
    /// Its tempo in beats a minute.
    pub tempo: Option<u32>,
    pub languages: Vec<String>,
    pub isrc: Option<String>,
    /// Who holds the recording, sign included.
    pub copyright: Option<String>,
}

/// Everyone who did the same on a song.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CreditGroup {
    /// What they did, such as "Composer, Lyricist".
    pub roles: String,
    pub people: Vec<CreditedPerson>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct CreditedPerson {
    pub name: String,
    /// The artist page that opens for them, where they have one.
    pub artist_id: Option<String>,
    pub cover: Option<String>,
}

/// The artist a song names first.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongArtist {
    pub id: Option<String>,
    pub name: String,
    pub cover: Option<String>,
    pub biography: Option<String>,
}

/// Who made a song.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct SongPeople {
    /// Each person once, by what they did. Empty where it would only repeat the song's one artist.
    pub credits: Vec<CreditGroup>,
    pub artist: Option<SongArtist>,
}

/// How listeners took to a song. A count the service does not keep is left out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct SongCounts {
    /// How many others liked it. The page adds one while the listener likes it, so the count
    /// follows the heart.
    pub likes: Option<u64>,
    /// How many others reposted it. The page adds one while the listener has.
    pub reposts: Option<u64>,
    /// How many comments it has, replies included.
    pub comments: Option<u64>,
    /// Whether whoever uploaded it turned its comments off.
    pub comments_closed: bool,
}

/// A stretch of a song's description. All of them joined are the whole text.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum DescriptionPart {
    Text {
        text: String,
    },
    Link {
        text: String,
        url: String,
    },
    /// A time the song can be played from.
    Moment {
        text: String,
        at_ms: u64,
    },
}

/// What the page of a song on its service tells beyond the song itself.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct SongNotes {
    pub counts: SongCounts,
    /// What its uploader wrote about it. Empty when they wrote nothing.
    pub description: Vec<DescriptionPart>,
    /// The label the song itself names, for one whose album has none.
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct SongFan {
    pub person: Person,
    pub plays: u64,
    /// Whether the service vouches that the account is who it says.
    pub verified: bool,
}

/// Who listens to a song.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct SongAudience {
    /// Who played it the most of all, the most first.
    pub top_fans: Vec<SongFan>,
    /// Who played it the most in its first `first_days` days out, the most first.
    pub first_fans: Vec<SongFan>,
    pub first_days: u32,
    /// The people the listener follows who liked it.
    pub likers: Vec<Person>,
}

/// What the listener has to do with a song.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct SongListening {
    /// How often they played it, as far as the history on this phone goes.
    pub plays: u32,
    /// When they played it last, in seconds since 1970.
    pub last_played: Option<i64>,
    /// When they liked it, where the service says. Nothing for a song they do not like.
    pub liked_at: Option<i64>,
}

/// A song's page as far as it is known already.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct KeptSong {
    pub track: Track,
    pub detail: Option<SongDetail>,
    pub people: Option<SongPeople>,
    pub notes: Option<SongNotes>,
    pub audience: Option<SongAudience>,
    pub similar: Option<Vec<Track>>,
}

/// Whether a service lists the song `id`, which it does for no file and no internet radio station.
fn listed(id: &str) -> bool {
    TrackId::from(id).provider().is_some()
}

pub(crate) fn features_of(signed: &Signed, id: &str) -> SongFeatures {
    if !listed(id) {
        return SongFeatures::default();
    }
    let has: &Features = &signed.features;
    let member = signed.account.authenticated;
    SongFeatures {
        comments: has.has::<dyn Comments>(),
        comment_likes: member && has.has::<dyn CommentLikes>(),
        comment_writing: member && has.has::<dyn CommentWriting>(),
        reposts: member && has.has::<dyn Reposts>(),
        waveform: has.has::<dyn Waveforms>(),
        similar: has.has::<dyn Radio>(),
        plays: has.has::<Playcounts>(),
        title_opens_song: has.has::<TrackOpensDetails>(),
    }
}

/// Whether the accounts of the service have a page.
pub(crate) fn opens_people(signed: &Signed) -> bool {
    signed.features.has::<dyn Profiles>()
}

pub(crate) fn person(who: &music::Contributor, opens: bool) -> Person {
    Person {
        id: who.id.clone(),
        name: who.name.clone(),
        avatar: who.avatar.clone(),
        profile_id: (opens && !who.id.is_empty()).then(|| who.id.clone()),
    }
}

fn detail(accounts: &Accounts, slug: &str, signed: &Signed, head: &SongHead) -> SongDetail {
    let copier = accounts.copier(slug);
    let (track, album) = (&head.track, head.album.as_deref());
    let released = track.release_date_with(album.and_then(|album| album.album.release_date));
    let own_cover = || {
        let cover = track.cover.as_deref()?;
        let large = signed.api.cover_at(cover, CoverSize::Large);
        Some(large.unwrap_or_else(|| cover.to_owned()))
    };
    SongDetail {
        track: copier.track(track),
        cover: album
            .and_then(|album| album.album.cover_large.clone())
            .or_else(own_cover),
        album: album.map(|album| copier.album(&album.album)),
        place: album.and_then(|album| {
            let at = place(&album.tracks, track)?;
            let Range { start, end } = song::around(at, album.tracks.len());
            Some(SongPlace {
                tracks: copier.tracks(&album.tracks),
                at: at as u32,
                shown_from: start as u32,
                shown_to: end as u32,
            })
        }),
        released: released.map(|date| {
            let (year, month, day) = date.parts();
            SongDate { year, month, day }
        }),
        plays: head.playcount,
        kinds: song::kinds(track).into_iter().map(str::to_owned).collect(),
        label: album
            .and_then(|album| album.album.label_name())
            .map(str::to_owned),
        album_artist: song::album_artist(track).map(str::to_owned),
        tempo: track.meta.bpm.map(|tempo| tempo.round() as u32),
        languages: track
            .meta
            .languages
            .iter()
            .map(|code| words::language(code).to_owned())
            .collect(),
        isrc: track.meta.isrc.clone(),
        copyright: album
            .and_then(|album| album.album.copyright_lines().first().copied())
            .map(|line| match line.starts_with(['©', '℗']) {
                true => line.to_owned(),
                false => format!("© {line}"),
            }),
    }
}

/// Where `track` stands among the `songs` of its album, unless it came out alone.
fn place(songs: &[music::Track], track: &music::Track) -> Option<usize> {
    let id = track.id.as_ref().filter(|_| songs.len() > 1)?;
    songs.iter().position(|song| song.id.as_ref() == Some(id))
}

fn people(track: &music::Track, people: &People) -> SongPeople {
    let cover = |id: &music::ItemId| people.portraits.get(id.as_str()).cloned();
    let groups = credits::groups(&track.artist_refs, &people.credits);
    SongPeople {
        credits: groups
            .into_iter()
            .map(|group| CreditGroup {
                roles: words::roles(&group.roles),
                people: group
                    .people
                    .into_iter()
                    .map(|person| CreditedPerson {
                        cover: person.id.as_ref().and_then(cover),
                        artist_id: person.id.map(|id| id.as_str().to_owned()),
                        name: person.name,
                    })
                    .collect(),
            })
            .collect(),
        artist: people.artist.as_ref().map(|artist| SongArtist {
            id: track
                .artist_refs
                .first()
                .and_then(|artist| Some(artist.id.as_ref()?.as_str().to_owned())),
            name: artist.name.clone(),
            cover: artist.cover_large.clone(),
            biography: artist.biography.clone(),
        }),
    }
}

/// The stretches of `text`, with the web addresses and the times within `length` apart.
fn described(text: &str, length: Duration) -> Vec<DescriptionPart> {
    let text = text.trim();
    let plain = |stretch: Range<usize>| {
        (!stretch.is_empty()).then(|| DescriptionPart::Text {
            text: text[stretch].to_owned(),
        })
    };
    let mut parts = Vec::new();
    let mut read = 0;
    for (range, pressed) in pressable(text, Some(length)) {
        parts.extend(plain(read..range.start));
        read = range.end;
        let text = text[range].to_owned();
        parts.push(match pressed {
            Pressed::Link(url) => DescriptionPart::Link { text, url },
            Pressed::Moment(at) => DescriptionPart::Moment {
                text,
                at_ms: at.as_millis() as u64,
            },
        });
    }
    parts.extend(plain(read..text.len()));
    parts
}

pub(crate) fn counts(tally: &Tally) -> SongCounts {
    SongCounts {
        likes: tally.likes(false),
        reposts: tally.reposts(false),
        comments: tally.engagement.comments,
        comments_closed: tally.engagement.closed,
    }
}

fn audience(
    fans: Option<music::Fans>,
    likers: Vec<music::Contributor>,
    opens: bool,
) -> SongAudience {
    let fans = fans.unwrap_or_default();
    let ranked = |fans: &[music::Fan]| {
        fans.iter()
            .map(|fan| SongFan {
                person: person(&fan.who, opens),
                plays: fan.plays,
                verified: fan.verified,
            })
            .collect()
    };
    SongAudience {
        top_fans: ranked(&fans.top),
        first_fans: ranked(&fans.first),
        first_days: fans.first_days,
        likers: likers.iter().map(|liker| person(liker, opens)).collect(),
    }
}

/// The start of the radio of the song `id` without the song itself, and without what the service
/// marks as made by AI where `skip_ai` asks for that.
async fn similar(signed: &Signed, id: &str, skip_ai: bool) -> Result<Vec<music::Track>> {
    let Some(radio) = signed.features.get::<dyn Radio>() else {
        return Ok(Vec::new());
    };
    let marks = skip_ai
        .then(|| signed.features.get::<dyn AiMarks>())
        .flatten();
    let (mut tracks, _) = radio.track_radio(id, None).await?;
    tracks.retain(|track| track.playable && track.id.as_ref().is_some_and(|own| *own != *id));
    drop_marked(marks, &mut tracks).await;
    tracks.truncate(SIMILAR_LIMIT);
    Ok(tracks)
}

#[uniffi::export]
impl Sonora {
    /// What the service of a song offers for it. Nothing while its account is not there.
    pub fn song_features(&self, provider: String, track_id: String) -> SongFeatures {
        self.accounts
            .signed(&provider)
            .map(|signed| features_of(&signed, &track_id))
            .unwrap_or_default()
    }

    /// What is known of a song's page without asking anybody, so a page can call it before it
    /// draws. A song that stood in any list has at least its `track`.
    pub fn kept_song(&self, provider: String, track_id: String) -> Option<KeptSong> {
        let accounts = &self.accounts;
        let known = accounts
            .pooled(&provider, std::slice::from_ref(&track_id))
            .pop();
        let copied = |track: &music::Track| accounts.copier(&provider).track(track);
        let Ok(signed) = accounts.signed(&provider) else {
            return Some(KeptSong {
                track: copied(&known?),
                detail: None,
                people: None,
                notes: None,
                audience: None,
                similar: None,
            });
        };
        let catalog = self.pages.opened.catalog(&provider, &signed);
        let head = catalog.pages.peek_song_head(&track_id);
        let made = catalog.pages.peek_song_people(&track_id);
        let detail = head
            .as_ref()
            .map(|head| detail(accounts, &provider, &signed, head));
        let parts = self.pages.songs.parts(&provider, &signed, &track_id);
        Some(KeptSong {
            track: match &detail {
                Some(detail) => detail.track.clone(),
                None => copied(&known?),
            },
            people: head
                .zip(made)
                .map(|(head, made)| people(&head.track, &made)),
            detail,
            notes: parts.notes,
            audience: parts.audience,
            similar: parts
                .similar
                .map(|songs| accounts.copier(&provider).tracks(&songs)),
        })
    }

    /// What a song is, which its page shows first.
    pub async fn song(&self, provider: String, track_id: String) -> Result<SongDetail, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let catalog = opened.catalog(&provider, &signed);
            let head = catalog.pages.song_head(&track_id).await?;
            Ok(detail(&accounts, &provider, &signed, &head))
        })
        .await
    }

    /// Who made a song. It can take seconds, and may be asked for together with `song`.
    pub async fn song_people(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<SongPeople, CoreError> {
        let (accounts, opened) = (self.accounts.clone(), self.pages.opened.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let catalog = opened.catalog(&provider, &signed);
            let made = catalog.pages.song_people(&track_id).await?;
            let head = catalog.pages.song_head(&track_id).await?;
            Ok(people(&head.track, &made))
        })
        .await
    }

    /// The counts, the description and the label of a song, read anew.
    pub async fn song_notes(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<SongNotes, CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            if !listed(&track_id) {
                return Ok(SongNotes::default());
            }
            let length = async {
                let known = accounts.pooled(&provider, std::slice::from_ref(&track_id));
                match known.first() {
                    Some(track) => track.duration,
                    None => {
                        let catalog = pages.opened.catalog(&provider, &signed);
                        let head = catalog.pages.song_head(&track_id).await;
                        head.map(|head| head.track.duration).unwrap_or_default()
                    }
                }
            };
            let notes = async {
                let notes = signed.api.track_notes(&track_id).await?;
                let tally =
                    seen::tallied(&pages, &provider, &signed, &track_id, notes.engagement).await;
                anyhow::Ok((notes, tally))
            };
            let (length, notes) = futures::join!(length, notes);
            let (notes, tally) = notes?;
            let shown = SongNotes {
                counts: counts(&tally),
                description: described(notes.description.as_deref().unwrap_or_default(), length),
                label: notes.label,
            };
            let songs = &pages.songs;
            songs.learn(&provider, &signed, &track_id, |parts| {
                parts.notes = Some(shown.clone());
            });
            songs.counted(&provider, &track_id, &notes.engagement);
            Ok(shown)
        })
        .await
    }

    /// Who plays a song the most and who of the people the listener follows liked it, read anew.
    /// Empty on a service that tells neither.
    pub async fn song_audience(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<SongAudience, CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            if !listed(&track_id) {
                return Ok(SongAudience::default());
            }
            let (fans, likers) = futures::join!(
                signed.api.fans(&track_id),
                signed.api.followed_likers(&track_id)
            );
            // One without the other is still worth showing.
            let (fans, likers) = match (fans, likers) {
                (Err(error), Err(_)) => return Err(error),
                (fans, likers) => (
                    fans.inspect_err(|error| log::warn!("song: no fans: {error:#}"))
                        .unwrap_or_default(),
                    likers
                        .inspect_err(|error| log::warn!("song: nobody who liked it: {error:#}"))
                        .unwrap_or_default(),
                ),
            };
            let shown = audience(fans, likers, opens_people(&signed));
            pages.songs.learn(&provider, &signed, &track_id, |parts| {
                parts.audience = Some(shown.clone());
            });
            Ok(shown)
        })
        .await
    }

    /// The first songs of a song's radio, which its page offers to play after it. A radio differs
    /// from one asking to the next, so a page opened again gets the same songs for a while.
    /// Played as they are listed, their origin is the radio of the song.
    pub async fn similar_songs(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<Vec<Track>, CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let songs = match pages.songs.parts(&provider, &signed, &track_id).similar {
                Some(songs) => songs,
                None => {
                    let skip_ai = accounts.settings.blocks_ai();
                    let songs = Arc::new(similar(&signed, &track_id, skip_ai).await?);
                    pages.songs.learn(&provider, &signed, &track_id, |parts| {
                        parts.similar = Some(songs.clone());
                    });
                    songs
                }
            };
            Ok(accounts.copier(&provider).tracks(&songs))
        })
        .await
    }

    /// How often the listener played a song and since when they like it. It asks no service for the
    /// plays, only the history on this phone.
    pub async fn song_listening(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<SongListening, CoreError> {
        let scope = self
            .accounts
            .scope(&provider)
            .ok_or(CoreError::NotSignedIn)?;
        let (accounts, history) = (self.accounts.clone(), self.history.clone());
        let library = self.pages.library.clone();
        self.run(async move {
            let liked = async {
                accounts.opened(&provider).await;
                let signed = accounts.signed(&provider).ok();
                let songs = library
                    .likes(&provider, signed.as_ref(), false)
                    .await
                    .ok()?;
                let liked = songs
                    .iter()
                    .find(|song| song.id.as_ref().is_some_and(|id| *id == *track_id));
                liked?.added_at
            };
            let (played, liked_at) = futures::join!(history.plays_of(&scope, &track_id), liked);
            let (plays, last_played) = played?;
            Ok(SongListening {
                plays,
                last_played,
                liked_at,
            })
        })
        .await
    }

    /// How tall each of `bars` bars of a song's waveform stands, from 0 to 1. They are spread over
    /// the song's own range, so a loud song is no slab, and a bar at 0 still wants a sliver of
    /// height. Nothing for a song without a waveform.
    pub async fn song_waveform(
        &self,
        provider: String,
        track_id: String,
        bars: u32,
    ) -> Result<Option<Vec<f32>>, CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let known = pages.songs.parts(&provider, &signed, &track_id).levels;
            let levels = match (known, signed.features.get::<dyn Waveforms>()) {
                (Some(levels), _) => levels,
                (None, Some(waveforms)) if listed(&track_id) => {
                    let levels = waveforms.waveform(&track_id).await?.map(Arc::new);
                    pages.songs.learn(&provider, &signed, &track_id, |parts| {
                        parts.levels = Some(levels.clone());
                    });
                    levels
                }
                (None, _) => None,
            };
            Ok(levels.map(|levels| waveform::bars(&levels, bars as usize)))
        })
        .await
    }

    /// `song_waveform` for a song whose waveform was read a short while ago, or nothing. It asks
    /// nobody, so a view can call it whenever its width changes.
    pub fn kept_waveform(&self, provider: String, track_id: String, bars: u32) -> Option<Vec<f32>> {
        let signed = self.accounts.signed(&provider).ok()?;
        let parts = self.pages.songs.parts(&provider, &signed, &track_id);
        Some(waveform::bars(&parts.levels??, bars as usize))
    }

    /// Whether the listener reposted a song, or nothing until `read_reposted` was answered.
    pub fn is_reposted(&self, provider: String, track_id: String) -> Option<bool> {
        let signed = self.accounts.signed(&provider).ok()?;
        self.pages
            .songs
            .reposts
            .known(&provider, &signed, &track_id)
    }

    /// Whether the listener reposted a song. The first call reads every repost of the account,
    /// and `is_reposted` knows any song from then on.
    pub async fn read_reposted(
        &self,
        provider: String,
        track_id: String,
    ) -> Result<bool, CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            pages
                .songs
                .reposts
                .read(&provider, &signed, &track_id)
                .await
        })
        .await
    }

    /// Reposts a song to the listener's followers, or takes the repost back.
    pub async fn set_reposted(
        &self,
        provider: String,
        track_id: String,
        reposted: bool,
    ) -> Result<(), CoreError> {
        let (accounts, pages) = (self.accounts.clone(), self.pages.clone());
        self.run(async move {
            let signed = accounts.arrived(&provider).await?;
            let service = signed
                .features
                .get::<dyn Reposts>()
                .context("the service has no reposts")?;
            pages
                .songs
                .reposts
                .set(&provider, &signed, &*service, &track_id, reposted)
                .await
        })
        .await
    }

    /// The comments on a song, or nothing where its service keeps none. It asks nobody yet. The same
    /// song gets the same comments for a while, so a page and a sheet share what is read.
    pub fn song_comments(&self, provider: String, track_id: String) -> Option<Arc<SongComments>> {
        let signed = self.accounts.signed(&provider).ok()?;
        if !features_of(&signed, &track_id).comments {
            return None;
        }
        Some(self.pages.songs.discussed(
            self.runtime.handle(),
            &self.accounts,
            &provider,
            &signed,
            &track_id,
        ))
    }
}
