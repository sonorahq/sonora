use super::*;

/// A system player that only notes what it was asked.
#[derive(Default)]
struct Paper(Mutex<Vec<String>>);

impl Paper {
    fn note(&self, line: impl Into<String>) {
        self.0.lock().unwrap().push(line.into());
    }

    fn read(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl SystemPlayer for Paper {
    fn ask(&self) {
        self.note("ask");
    }

    fn start(&self, song: SystemSong, at: f64) {
        let kind = if song.library { "library " } else { "" };
        self.note(format!(
            "start {kind}{} as {} at {at}",
            song.id, song.serial
        ));
    }

    fn line(&self, song: Option<SystemSong>) {
        self.note(song.map_or_else(
            || "line nothing".into(),
            |song| format!("line {} as {}", song.id, song.serial),
        ));
    }

    fn advance(&self) {
        self.note("advance");
    }

    fn play(&self) {
        self.note("play");
    }

    fn pause(&self) {
        self.note("pause");
    }

    fn seek(&self, at: f64) {
        self.note(format!("seek {at}"));
    }

    fn stop(&self) {
        self.note("stop");
    }

    fn output(&self, needed: AppleOutput) {
        self.note(format!("{needed:?}"));
    }
}

use SystemPlayerState::{Interrupted, Paused, Playing, Stopped};

const LENGTH: f64 = 200.;

struct Table {
    bridge: Arc<Bridge>,
    paper: Arc<Paper>,
    player: Remote,
    events: UnboundedReceiver<PlaybackEvent>,
}

impl Table {
    /// A player that was not asked for leave yet.
    fn unasked() -> Self {
        let paper = Arc::new(Paper::default());
        let bridge = Arc::new(Bridge::new());
        bridge.held().app = Some(paper.clone());
        let (sender, events) = unbounded_channel();
        // Without a token the page behind the player never opens.
        let player = bridge.player("", sender);
        Self {
            bridge,
            paper,
            player,
            events,
        }
    }

    fn new() -> Self {
        let table = Self::unasked();
        table.bridge.held().standing = Standing::Open;
        table
    }

    /// A player with song "1" sounding at `at`.
    fn sounding(at: f64) -> Self {
        let mut table = Self::new();
        table.load("1");
        assert!(table.said(1, Playing, at).is_none());
        table.paper.read();
        table.events();
        table
    }

    /// The same with song "2" in line.
    fn lined(at: f64) -> Self {
        let mut table = Self::sounding(at);
        table.player.preload(&song("2"), true).unwrap();
        assert_eq!(table.paper.read(), ["line 2 as 2"]);
        table.events();
        table
    }

    fn load(&self, id: &str) {
        self.player.load(&song(id), Duration::ZERO, false).unwrap();
    }

    fn said(&self, serial: u64, state: SystemPlayerState, at: f64) -> Option<Command> {
        self.bridge.said(SystemPlayerReport {
            serial: Some(serial),
            state,
            at,
            length: LENGTH,
        })
    }

    fn events(&mut self) -> Vec<PlaybackEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }

    fn on_page(&self) -> bool {
        self.bridge.held().on_page
    }
}

fn song(id: &str) -> TrackId {
    TrackId::from(id)
}

fn playing(id: &str, at: f64) -> PlaybackEvent {
    PlaybackEvent::Playing {
        id: Some(song(id)),
        at: seconds(at),
    }
}

#[tokio::test]
async fn a_song_waits_for_the_listeners_leave() {
    let mut table = Table::unasked();
    table.load("1");
    table.player.seek(Duration::from_secs(30));
    assert_eq!(table.paper.read(), ["ask"]);
    table.bridge.stands(SystemPlayerStanding::Open);
    assert_eq!(table.paper.read(), ["Sounding", "start 1 as 1 at 30"]);
    table.said(1, Playing, 30.5);
    assert_eq!(table.events().last(), Some(&playing("1", 30.5)));
}

#[tokio::test]
async fn a_song_that_only_waits_asks_for_nothing() {
    let table = Table::unasked();
    table
        .player
        .load_paused_at(&song("1"), Duration::from_secs(5))
        .unwrap();
    assert!(table.paper.read().is_empty());
    table.player.play();
    assert_eq!(table.paper.read(), ["ask"]);
}

#[tokio::test]
async fn without_leave_the_page_plays() {
    let table = Table::unasked();
    table.load("1");
    table.bridge.stands(SystemPlayerStanding::Closed);
    assert!(table.on_page());
    table.paper.read();
    table.load("2");
    assert!(table.on_page());
    assert!(table.paper.read().is_empty());
}

#[tokio::test]
async fn a_locked_phone_is_asked_another_time() {
    let table = Table::unasked();
    table.load("1");
    table.bridge.stands(SystemPlayerStanding::Later);
    assert!(table.on_page());
    table.paper.read();
    table.load("2");
    assert_eq!(table.paper.read(), ["ask"]);
    assert!(!table.on_page());
}

#[tokio::test]
async fn an_upload_is_named_as_one_of_the_library() {
    let table = Table::new();
    table.load("i.abc");
    assert_eq!(
        table.paper.read(),
        ["Sounding", "start library i.abc as 1 at 0"]
    );
}

#[tokio::test]
async fn one_song_that_fails_goes_to_the_page_alone() {
    let table = Table::new();
    table.load("1");
    table.bridge.failed(1, SystemPlayerTrouble::Song, "");
    assert!(table.on_page());
    table.load("2");
    assert!(!table.on_page());
}

#[tokio::test]
async fn songs_that_fail_in_a_row_leave_the_rest_to_the_page() {
    let table = Table::new();
    for serial in 1..=3 {
        table.load("1");
        table.bridge.failed(serial, SystemPlayerTrouble::Song, "");
    }
    assert_eq!(table.bridge.held().standing, Standing::Closed);
}

#[tokio::test]
async fn an_account_without_a_plan_leaves_everything_to_the_page() {
    let table = Table::new();
    table.load("1");
    table.bridge.failed(1, SystemPlayerTrouble::Account, "");
    assert!(table.on_page());
    assert_eq!(table.bridge.held().standing, Standing::Closed);
}

#[tokio::test]
async fn a_lost_network_is_the_queues_to_wait_out() {
    let mut table = Table::new();
    table.load("1");
    table.bridge.failed(1, SystemPlayerTrouble::Network, "");
    let event = PlaybackEvent::Unavailable {
        id: Some(song("1")),
        cause: Unplayable::TimedOut,
    };
    assert_eq!(table.events().last(), Some(&event));
    assert!(!table.on_page());
}

#[tokio::test]
async fn a_song_that_ends_joins_the_next_one() {
    let mut table = Table::lined(199.);
    assert!(table.said(2, Playing, 0.2).is_none());
    assert_eq!(
        table.events(),
        [PlaybackEvent::Ended {
            id: Some(song("1"))
        }]
    );
    table.said(2, Playing, 0.7);
    table.player.load(&song("2"), Duration::ZERO, true).unwrap();
    assert_eq!(table.events(), [playing("2", 0.7)]);
    assert!(table.paper.read().is_empty());
}

#[tokio::test]
async fn the_next_button_of_the_lock_screen_moves_the_queue() {
    let mut table = Table::lined(60.);
    assert!(matches!(table.said(2, Playing, 0.2), Some(Command::Next)));
    assert!(table.events().is_empty());
    table.load("2");
    assert_eq!(table.events(), [playing("2", 0.2)]);
    assert!(table.paper.read().is_empty());
}

#[tokio::test]
async fn a_queue_that_decides_otherwise_replaces_what_the_button_started() {
    let table = Table::lined(60.);
    table.said(2, Playing, 0.2);
    table.load("3");
    assert_eq!(table.paper.read(), ["Sounding", "start 3 as 3 at 0"]);
}

#[tokio::test(start_paused = true)]
async fn a_song_the_queue_never_asked_for_does_not_go_on() {
    let table = Table::lined(199.);
    table.said(2, Playing, 0.2);
    tokio::time::sleep(ANSWER * 2).await;
    assert_eq!(table.paper.read(), ["pause"]);
}

#[tokio::test]
async fn the_next_button_with_nothing_in_line_asks_the_queue() {
    let table = Table::sounding(60.);
    assert!(matches!(table.said(1, Paused, 0.), Some(Command::Next)));
}

#[tokio::test(start_paused = true)]
async fn a_button_the_queue_has_no_answer_to_lets_the_song_go_on() {
    let table = Table::sounding(60.);
    table.said(1, Paused, 0.);
    tokio::time::sleep(ANSWER * 2).await;
    assert_eq!(table.paper.read(), ["Sounding", "start 1 as 1 at 60"]);
}

#[tokio::test]
async fn the_previous_button_steps_back_early_in_a_song() {
    let table = Table::sounding(2.);
    assert!(matches!(
        table.said(1, Stopped, 0.),
        Some(Command::Previous)
    ));
    let table = Table::sounding(60.);
    assert!(matches!(table.said(1, Stopped, 0.), Some(Command::Pause)));
}

#[tokio::test]
async fn going_back_to_the_song_before_a_join_steps_the_queue_back() {
    let table = Table::lined(199.);
    table.said(2, Playing, 0.2);
    table.load("2");
    table.said(2, Playing, 1.);
    assert!(matches!(
        table.said(1, Playing, 0.),
        Some(Command::StepBack)
    ));
}

#[tokio::test]
async fn the_last_song_ends_whichever_way_the_player_rests() {
    let ended = [PlaybackEvent::Ended {
        id: Some(song("1")),
    }];
    for (state, at) in [(Paused, 0.), (Stopped, 0.), (Paused, LENGTH)] {
        let mut table = Table::sounding(199.);
        assert!(table.said(1, state, at).is_none());
        assert_eq!(table.events(), ended);
    }
}

#[tokio::test]
async fn an_empty_queue_near_the_end_is_an_end() {
    let mut table = Table::sounding(199.);
    let report = SystemPlayerReport {
        serial: None,
        state: Paused,
        at: 0.,
        length: 0.,
    };
    assert!(table.bridge.said(report).is_none());
    assert_eq!(
        table.events(),
        [PlaybackEvent::Ended {
            id: Some(song("1"))
        }]
    );
}

#[tokio::test]
async fn the_lock_screen_pauses_and_goes_on() {
    let mut table = Table::sounding(60.);
    assert!(matches!(table.said(1, Paused, 60.), Some(Command::Pause)));
    table.player.pause();
    assert!(table.said(1, Paused, 60.).is_none());
    assert!(matches!(table.said(1, Playing, 60.), Some(Command::Resume)));
    table.player.play();
    assert!(table.said(1, Playing, 60.5).is_none());
    assert_eq!(table.events(), [playing("1", 60.5)]);
}

#[tokio::test]
async fn a_long_pause_ended_on_the_lock_screen_loads_nothing_again() {
    let mut table = Table::sounding(60.);
    table.said(1, Paused, 60.);
    table.player.pause();
    table.said(1, Paused, 60.);
    table.said(1, Playing, 60.);
    table.paper.read();
    table
        .player
        .load(&song("1"), Duration::from_secs(60), false)
        .unwrap();
    assert!(table.paper.read().is_empty());
    assert_eq!(table.events(), [playing("1", 60.)]);
}

#[tokio::test]
async fn a_late_report_does_not_undo_a_pause() {
    let mut table = Table::sounding(60.);
    table.player.pause();
    assert!(table.said(1, Playing, 60.5).is_none());
    assert!(table.said(1, Paused, 60.6).is_none());
    assert_eq!(
        table.events(),
        [PlaybackEvent::Paused {
            id: Some(song("1")),
            at: seconds(60.6)
        }]
    );
}

#[tokio::test]
async fn an_interruption_waits_for_the_app_to_hear_of_it() {
    let table = Table::sounding(60.);
    assert!(table.said(1, Interrupted, 60.).is_none());
    let past = Instant::now().checked_sub(SETTLE * 2);
    table.bridge.held().now.as_mut().unwrap().broken = past;
    assert!(matches!(
        table.said(1, Interrupted, 60.),
        Some(Command::Pause)
    ));
}

#[tokio::test]
async fn a_seek_lands_before_places_count_again() {
    let mut table = Table::sounding(10.);
    table.player.seek(Duration::from_secs(100));
    assert_eq!(table.paper.read(), ["seek 100"]);
    table.said(1, Playing, 10.5);
    assert!(table.events().is_empty());
    // It names the new place before the song sounds from there.
    table.said(1, Playing, 100.);
    table.said(1, Playing, 100.);
    assert!(table.events().is_empty());
    table.said(1, Playing, 100.2);
    let at = seconds(100.2);
    let id = Some(song("1"));
    assert_eq!(
        table.events(),
        [
            PlaybackEvent::Seeked { id: id.clone(), at },
            PlaybackEvent::Position { id, at }
        ]
    );
}

#[tokio::test]
async fn a_short_seek_back_is_not_answered_by_the_place_it_left() {
    let mut table = Table::sounding(10.);
    table.player.seek(Duration::from_secs(9));
    table.said(1, Playing, 10.);
    table.said(1, Playing, 10.1);
    assert!(table.events().is_empty());
    table.said(1, Playing, 9.);
    table.said(1, Playing, 9.1);
    assert_eq!(
        table.events().first(),
        Some(&PlaybackEvent::Seeked {
            id: Some(song("1")),
            at: seconds(9.1)
        })
    );
}

#[tokio::test]
async fn a_skip_to_the_song_in_line_starts_no_new_queue() {
    let table = Table::lined(60.);
    table.load("2");
    assert_eq!(table.paper.read(), ["Sounding", "advance"]);
    // the old song still sounds for a moment
    assert!(table.said(1, Playing, 60.5).is_none());
    assert!(table.said(2, Playing, 0.1).is_none());
}

#[tokio::test]
async fn a_changed_queue_empties_the_line() {
    let table = Table::lined(60.);
    table.player.unline();
    table.player.unline();
    assert_eq!(table.paper.read(), ["line nothing"]);
}

#[tokio::test]
async fn a_song_taken_out_of_line_too_late_is_silenced() {
    let mut table = Table::lined(199.);
    table.player.unline();
    table.paper.read();
    assert!(table.said(2, Playing, 0.2).is_none());
    assert_eq!(table.paper.read(), ["pause"]);
    assert_eq!(
        table.events(),
        [PlaybackEvent::Ended {
            id: Some(song("1"))
        }]
    );
    assert!(table.said(2, Paused, 0.3).is_none());
    table.player.pause();
    assert_eq!(table.paper.read(), ["Paused"]);

    let table = Table::lined(60.);
    table.player.unline();
    table.paper.read();
    assert!(matches!(table.said(2, Playing, 0.2), Some(Command::Next)));
    assert_eq!(table.paper.read(), ["pause"]);
}

#[tokio::test(start_paused = true)]
async fn a_silent_start_goes_to_the_page() {
    let table = Table::new();
    table.load("1");
    tokio::time::sleep(PATIENCE * 2).await;
    assert!(table.on_page());
}

#[tokio::test]
async fn the_output_goes_back_when_the_queue_leaves() {
    let table = Table::sounding(60.);
    table.player.stop();
    assert_eq!(table.paper.read(), ["stop", "Released"]);
    table.player.stop();
    assert!(table.paper.read().is_empty());
}

#[tokio::test]
async fn a_replaced_player_reaches_nothing() {
    let table = Table::sounding(60.);
    let newer = table.bridge.player("", unbounded_channel().0);
    table.paper.read();
    table.player.pause();
    table.player.stop();
    assert!(table.paper.read().is_empty());
    drop(newer);
}
