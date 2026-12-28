//! Songs made by AI that leave the queue and sections of a song that are seeked over.

use music::SkipSegment;
use music::features::{AiMarks, SkipSegments};

use super::*;

/// Marks every song whose name starts with `ai`, or fails.
struct FakeMarks(bool, Calls);

#[async_trait]
impl AiMarks for FakeMarks {
    async fn made_by_ai(&self, tracks: &[music::Track]) -> Result<Vec<TrackId>> {
        self.1.lock().unwrap().push(
            tracks
                .iter()
                .map(|track| track.name.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        anyhow::ensure!(self.0, "no answer");
        Ok(tracks
            .iter()
            .filter(|track| track.name.starts_with("ai"))
            .filter_map(|track| track.id.clone())
            .collect())
    }
}

/// The same sections for every song, in seconds, marked on a recording of the last number.
struct FakeSections(Vec<(u64, u64, u64)>);

#[async_trait]
impl SkipSegments for FakeSections {
    async fn skip_segments(&self, _: &str) -> Result<Vec<SkipSegment>> {
        let seconds = Duration::from_secs;
        let section = |&(start, end, recording): &(u64, u64, u64)| SkipSegment {
            start: seconds(start),
            end: seconds(end),
            recording: seconds(recording),
        };
        Ok(self.0.iter().map(section).collect())
    }
}

/// Songs made by AI alone, then others.
struct MarkedRadio;

#[async_trait]
impl Radio for MarkedRadio {
    async fn track_radio(
        &self,
        _: &str,
        from: Option<&str>,
    ) -> Result<(Vec<music::Track>, Option<String>)> {
        Ok(match from {
            None => (songs(&["ai1", "ai2"]), Some("more".into())),
            Some(_) => (songs(&["r1", "ai3"]), None),
        })
    }
}

impl Rig {
    fn marked(answers: bool) -> (Self, Calls) {
        let (mut rig, asked) = (Self::new(), Calls::default());
        let marks = Arc::new(FakeMarks(answers, asked.clone()));
        rig.sign_in("one", Features::default().with::<dyn AiMarks>(marks));
        rig.deck.accounts.settings.set_blocks_ai(true);
        (rig, asked)
    }

    async fn sifted(&mut self) {
        self.until(|command| matches!(command, Command::Sifted(..)))
            .await;
    }

    /// Plays a song of three minutes with these sections.
    async fn sectioned(sections: &[(u64, u64, u64)]) -> Self {
        let mut rig = Self::new();
        rig.sign_in(
            "one",
            Features::default().with::<dyn SkipSegments>(Arc::new(FakeSections(sections.to_vec()))),
        );
        rig.deck.accounts.settings.set_skips_sections(true);
        rig.album(&["a", "b"], 0).sounds();
        rig.until(|command| matches!(command, Command::Sections(..)))
            .await;
        rig
    }

    fn seeks(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.starts_with("seek"))
            .cloned()
            .collect()
    }

    fn lands(&mut self, seconds: u64) -> &mut Self {
        let id = TrackId::from(self.current().as_str());
        self.event(PlaybackEvent::Playing {
            id: Some(id),
            at: Duration::from_secs(seconds),
        })
    }
}

#[tokio::test]
async fn songs_made_by_ai_leave_the_queue_but_not_the_player() {
    let (mut rig, asked) = Rig::marked(true);
    rig.album(&["ai0", "a", "ai1", "b"], 0).sounds();
    rig.sifted().await;
    assert_eq!(
        (rig.current(), rig.upcoming()),
        ("ai0".into(), "a b".into())
    );
    // A song that comes later is asked about on its own.
    rig.send(queued("one", &["ai4"], QueuePlacement::End));
    rig.sifted().await;
    assert_eq!(rig.upcoming(), "a b");
    assert_eq!(*asked.lock().unwrap(), ["a ai1 b", "ai4"]);
}

#[tokio::test]
async fn a_service_that_does_not_answer_is_asked_again_when_the_queue_changes() {
    let (mut rig, asked) = Rig::marked(false);
    rig.album(&["a", "ai1"], 0).sounds();
    rig.sifted().await;
    rig.reaches(1).reaches(2);
    assert_eq!(
        (rig.upcoming(), asked.lock().unwrap().len()),
        ("ai1".into(), 1)
    );
    rig.send(queued("one", &["b"], QueuePlacement::End));
    rig.sifted().await;
    assert_eq!(asked.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_radio_reads_on_past_songs_made_by_ai() {
    let (mut rig, asked) = Rig::marked(true);
    let features = Features::default()
        .with::<dyn AiMarks>(Arc::new(FakeMarks(true, asked)))
        .with::<dyn Radio>(Arc::new(MarkedRadio));
    rig.sign_in("one", features);
    rig.send(tuned("seed")).sounds();
    rig.stretched().await;
    assert_eq!(rig.upcoming(), "r1");
}

#[tokio::test]
async fn nobody_is_asked_while_the_switch_is_off() {
    let (mut rig, asked) = Rig::marked(true);
    rig.deck.accounts.settings.set_blocks_ai(false);
    rig.album(&["a", "ai1"], 0).sounds();
    tokio::task::yield_now().await;
    assert_eq!(
        (rig.upcoming(), asked.lock().unwrap().len()),
        ("ai1".into(), 0)
    );
}

#[tokio::test]
async fn sections_go_by_the_length_the_engine_measured() {
    let mut rig = Rig::sectioned(&[(20, 30, 240)]).await;
    rig.reaches(21);
    assert!(rig.seeks().is_empty());
    rig.event(PlaybackEvent::Length {
        id: Some("a".into()),
        duration: Duration::from_secs(240),
    })
    .reaches(21);
    assert_eq!(rig.seeks(), ["seek 30000"]);
}

#[tokio::test]
async fn sections_that_touch_are_passed_in_one_seek() {
    let mut rig = Rig::sectioned(&[(20, 30, 180), (30, 40, 181), (60, 70, 240)]).await;
    rig.reaches(10);
    assert!(rig.seeks().is_empty());
    rig.reaches(21);
    assert_eq!(rig.seeks(), ["seek 40000"]);
    // It landed a little short, which is no reason to seek again.
    rig.lands(39);
    // The last section belongs to a longer cut of the song.
    rig.reaches(61);
    assert_eq!(rig.seeks().len(), 1);
    // Going back into the section passes it again.
    rig.send(Command::Seek(Duration::from_secs(25))).lands(25);
    assert_eq!(rig.seeks().len(), 3);
    let parts = rig.deck.shown.lock().unwrap().playback.skipped.clone();
    assert_eq!(
        parts,
        [SkippedPart {
            start_ms: 20_000,
            end_ms: 40_000
        }]
    );
}

#[tokio::test]
async fn previous_goes_back_to_where_the_music_starts() {
    let mut rig = Rig::sectioned(&[(0, 12, 180)]).await;
    rig.lands(12).reaches(20);
    let before = rig.seeks().len();
    rig.send(Command::Previous);
    assert_eq!(rig.seeks()[before..], ["seek 12000"]);
}
