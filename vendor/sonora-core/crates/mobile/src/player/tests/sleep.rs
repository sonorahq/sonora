//! The sleep timer and taking songs out of the queue for a while.

use super::*;

impl Rig {
    fn notices(&self) -> Vec<PlayerNotice> {
        std::mem::take(&mut *self.told.notices.lock().unwrap())
    }

    fn undo(&self) -> u64 {
        match self.told.notices.lock().unwrap().last() {
            Some(PlayerNotice::QueueRemoved { undo, .. } | PlayerNotice::QueueCleared { undo }) => {
                *undo
            }
            other => panic!("nothing to undo in {other:?}"),
        }
    }

    fn remove(&mut self, index: usize) -> &mut Self {
        let uid = self.uid(QueuePosition::Upcoming(index));
        self.send(Command::Remove(uid))
    }
}

#[tokio::test]
async fn a_timer_that_runs_out_pauses_and_says_so() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0)
        .send(Command::Sleep(Some(Sleep::After(Duration::from_millis(
            30,
        )))));
    assert!(matches!(
        rig.deck.shown.lock().unwrap().playback.sleep,
        Some(SleepTimer::At { .. })
    ));
    rig.until(|command| matches!(command, Command::Quiet)).await;
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
    assert_eq!(rig.notices(), [PlayerNotice::SleepEnded]);
    assert_eq!(rig.deck.shown.lock().unwrap().playback.sleep, None);
}

#[tokio::test]
async fn a_timer_that_ran_out_during_a_pause_does_not_stop_the_next_play() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0)
        .send(Command::Sleep(Some(Sleep::After(Duration::from_millis(
            10,
        )))))
        .send(Command::Pause);
    tokio::time::sleep(Duration::from_millis(20)).await;
    rig.send(Command::Resume).sounds();
    assert_eq!(
        (rig.deck.status, rig.notices()),
        (Status::Playing, Vec::new())
    );
}

#[tokio::test]
async fn a_timer_taken_back_stops_nothing() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0)
        .send(Command::Sleep(Some(Sleep::After(Duration::from_millis(
            10,
        )))))
        .send(Command::Sleep(None));
    rig.until(|command| matches!(command, Command::Quiet)).await;
    assert_eq!(
        (rig.deck.status, rig.notices()),
        (Status::Playing, Vec::new())
    );
}

#[tokio::test]
async fn the_end_of_the_track_stops_with_the_next_one_ready() {
    let mut rig = Rig::new();
    rig.album(&["a", "x", "b"], 0).reaches(175);
    rig.calls();
    rig.send(Command::Sleep(Some(Sleep::EndOfTrack)));
    assert_eq!(rig.calls(), "unline");
    rig.reaches(176);
    assert_eq!(rig.calls(), "");
    rig.ends();
    assert_eq!(
        (rig.current(), rig.deck.status, rig.calls()),
        ("b".into(), Status::Paused, "pause".into())
    );
    assert_eq!(
        (rig.notices(), rig.deck.sleep),
        (vec![PlayerNotice::SleepEnded], None)
    );
    rig.send(Command::Toggle);
    assert_eq!(rig.calls(), "load b");
}

#[tokio::test]
async fn the_end_of_the_last_track_ends_the_queue() {
    let mut rig = Rig::new();
    rig.album(&["a"], 0)
        .send(Command::Sleep(Some(Sleep::EndOfTrack)))
        .ends();
    assert_eq!(
        (rig.current(), rig.deck.status),
        ("a".into(), Status::Paused)
    );
}

#[tokio::test]
async fn songs_removed_in_a_row_come_back_together() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c", "d"], 0).remove(0).remove(1);
    assert_eq!(rig.upcoming(), "c");
    let undo = rig.undo();
    let last = rig.notices().pop();
    assert_eq!(
        last,
        Some(PlayerNotice::QueueRemoved {
            undo,
            count: 2,
            name: "d".into()
        })
    );
    rig.send(Command::PutBack(undo));
    assert_eq!(rig.upcoming(), "b c d");
    rig.send(Command::PutBack(undo));
    assert_eq!(rig.upcoming(), "b c d");
}

#[tokio::test]
async fn a_removal_after_its_notice_went_starts_a_new_one() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c"], 0).remove(0);
    let first = rig.undo();
    rig.send(Command::Settled(first)).remove(0);
    let second = rig.undo();
    assert_eq!(
        rig.notices().pop(),
        Some(PlayerNotice::QueueRemoved {
            undo: second,
            count: 1,
            name: "c".into()
        })
    );
    rig.send(Command::PutBack(first));
    assert_eq!(rig.upcoming(), "");
    rig.send(Command::PutBack(second));
    assert_eq!(rig.upcoming(), "c");
}

#[tokio::test]
async fn a_cleared_queue_comes_back_with_the_songs_of_other_accounts() {
    let mut rig = Rig::new();
    rig.sign_in("two", Features::default());
    rig.album(&["a", "b"], 0)
        .send(queued("two", &["g"], QueuePlacement::End));
    rig.send(Command::ClearUpcoming);
    assert_eq!(rig.upcoming(), "");
    let undo = rig.undo();
    rig.send(Command::PutBack(undo));
    assert_eq!(rig.upcoming(), "g b");
    let guest = rig.uid(QueuePosition::Upcoming(0));
    assert_eq!(rig.deck.owner(&guest), "two");
    // Nothing is taken from an empty queue, so nothing is said either.
    rig.send(Command::ClearUpcoming)
        .send(Command::ClearUpcoming);
    assert_eq!(rig.notices().len(), 2);
}
