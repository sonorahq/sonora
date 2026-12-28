//! Seeks over the sections of a song that listeners marked as no music, such as a sponsor read in
//! a video, while the listener asks for that. The rules are the desktop app's
//! `logic::sections`.

use music::SkipSegment;
use music::features::SkipSegments;

use super::*;

/// How many songs keep their sections, and for how long.
const KEPT_SONGS: usize = 32;
const KEPT_FOR: Duration = Duration::from_secs(15 * 60);
/// A section that starts this close to zero still opens the song.
const OPENING: Duration = Duration::from_secs(1);

/// An account and the id of one of its songs.
pub(crate) type Song = (String, String);

/// The part of a song that is passed over.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct SkippedPart {
    pub start_ms: u64,
    pub end_ms: u64,
}

/// The sections of the song that plays.
#[derive(Default)]
pub(super) struct Sections {
    song: Option<Song>,
    marked: Vec<SkipSegment>,
    /// Where the part that was last seeked over starts and ends, until the song is somewhere else.
    skipped: Option<(Duration, Duration)>,
    kept: VecDeque<(Song, Vec<SkipSegment>, Instant)>,
}

impl Sections {
    /// The sections marked on a recording as long as the song. A section of another cut of it
    /// would take away music.
    fn fitting(&self, length: Duration) -> impl Iterator<Item = &SkipSegment> {
        self.marked
            .iter()
            .filter(move |section| section.matches_duration(length))
    }
}

impl Deck {
    /// Reads the sections of a song that just came up and seeks over the one it is in. Playback
    /// never waits for them.
    pub(super) fn pass_sections(&mut self) {
        let song = self.sectioned();
        if self.sections.song.as_ref() != song.as_ref().map(|(song, _)| song) {
            self.sections.song = song.as_ref().map(|(song, _)| song.clone());
            self.sections.marked.clear();
            self.sections.skipped = None;
            if let Some((song, source)) = song {
                self.sections
                    .kept
                    .retain(|(_, _, read)| read.elapsed() < KEPT_FOR);
                match self.sections.kept.iter().find(|(kept, ..)| *kept == song) {
                    Some((_, marked, _)) => self.sections.marked = marked.clone(),
                    None => {
                        let commands = self.commands.clone();
                        tokio::spawn(async move {
                            match source.skip_segments(&song.1).await {
                                Ok(marked) => drop(commands.send(Command::Sections(song, marked))),
                                Err(error) => log::warn!("player: no sections to skip: {error:#}"),
                            }
                        });
                    }
                }
            }
        }
        self.pass();
    }

    /// The song that plays, with the service that knows its sections.
    fn sectioned(&self) -> Option<(Song, Arc<dyn SkipSegments>)> {
        if !self.accounts.settings.skips_sections() {
            return None;
        }
        let (slug, id) = (self.playing_slug()?, self.current_id()?);
        let source = self
            .accounts
            .signed(&slug)
            .ok()?
            .features
            .get::<dyn SkipSegments>()?;
        Some(((slug, id.provider()?.to_owned()), source))
    }

    pub(super) fn take_sections(&mut self, song: Song, marked: Vec<SkipSegment>) {
        if self.sections.song.as_ref() == Some(&song) {
            self.sections.marked = marked.clone();
        }
        self.sections.kept.push_back((song, marked, Instant::now()));
        while self.sections.kept.len() > KEPT_SONGS {
            self.sections.kept.pop_front();
        }
    }

    /// Seeks to the end of the section the song is in, once until the seek has landed.
    fn pass(&mut self) {
        if self.status != Status::Playing || self.seeking.is_some() {
            return;
        }
        let (at, length) = (self.now(), self.duration);
        if self
            .sections
            .skipped
            .is_some_and(|(start, end)| at < start || at >= end)
        {
            self.sections.skipped = None;
        }
        let inside = |section: &SkipSegment| {
            section.matches_duration(length) && at >= section.start && at < section.end
        };
        let Some(index) = self.sections.marked.iter().position(inside) else {
            return;
        };
        // A seek that landed a little short of the end is not made again.
        if self.sections.skipped.is_some() {
            return;
        }
        let mut end = self.sections.marked[index].end;
        for next in &self.sections.marked[index + 1..] {
            if next.start > end {
                break;
            }
            if next.matches_duration(length) {
                end = end.max(next.end);
            }
        }
        let end = end.min(length);
        if end > at {
            self.sections.skipped = Some((self.sections.marked[index].start, end));
            self.seek(end);
        }
    }

    /// Where the music of the current song starts, past an opening that is skipped.
    pub(super) fn opening(&self) -> Duration {
        let length = self.duration;
        let mut end: Option<Duration> = None;
        for section in self.sections.fitting(length) {
            if section.start > end.unwrap_or(OPENING) {
                break;
            }
            end = Some(end.map_or(section.end, |end| end.max(section.end)));
        }
        end.map_or(Duration::ZERO, |end| end.min(length))
    }

    /// The parts of the current song that are passed over, for the bar that shows its progress.
    /// Sections that touch are one part.
    pub(super) fn skipped_parts(&self) -> Vec<SkippedPart> {
        let length = self.duration;
        let mut parts: Vec<SkippedPart> = Vec::new();
        for section in self.sections.fitting(length) {
            let (start_ms, end_ms) = (
                millis(section.start.min(length)),
                millis(section.end.min(length)),
            );
            match parts.last_mut() {
                _ if end_ms <= start_ms => {}
                Some(last) if start_ms <= last.end_ms => last.end_ms = last.end_ms.max(end_ms),
                _ => parts.push(SkippedPart { start_ms, end_ms }),
            }
        }
        parts
    }
}
