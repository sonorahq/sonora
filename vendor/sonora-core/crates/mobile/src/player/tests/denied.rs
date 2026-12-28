//! An account that its service denies every song.

use super::*;

/// A deck whose Spotify account was just denied the first of three songs.
fn denied() -> Rig {
    let mut rig = Rig::new();
    rig.sign_in("spotify", Features::default());
    rig.send(Command::Play {
        slug: "spotify".into(),
        tracks: songs(&["a", "b", "c"]),
        index: 0,
        origin: None,
    });
    rig.event(PlaybackEvent::Refused);
    rig
}

fn told(rig: &Rig) -> Vec<Problem> {
    rig.told.problems.lock().unwrap().clone()
}

#[tokio::test]
async fn a_denied_account_stops_at_its_song_and_is_told_once() {
    let rig = denied();
    assert_eq!(told(&rig), [Problem::Denied]);
    assert_eq!(
        (rig.current().as_str(), rig.deck.status),
        ("a", Status::Paused)
    );
}

#[tokio::test]
async fn skips_through_a_denied_queue_load_nothing_and_say_nothing() {
    let mut rig = denied();
    rig.calls();
    rig.send(Command::Next)
        .send(Command::Next)
        .send(Command::StepBack);
    assert_eq!(
        (rig.current().as_str(), rig.deck.status),
        ("b", Status::Paused)
    );
    assert_eq!(told(&rig).len(), 1);
    assert!(!rig.calls().contains("load"));
}

#[tokio::test]
async fn play_asks_a_denied_account_again() {
    let mut rig = denied();
    rig.calls();
    rig.send(Command::Toggle);
    assert_eq!(rig.calls(), "load a");
    rig.sounds();
    assert_eq!(rig.deck.status, Status::Playing);
    rig.send(Command::Next);
    assert_eq!(rig.calls(), "load b");
}

#[tokio::test]
async fn a_skip_into_a_denied_account_silences_the_other_one() {
    let mut rig = denied();
    rig.album(&["d"], 0);
    rig.send(queued("spotify", &["e"], QueuePlacement::Next));
    rig.calls();
    rig.send(Command::Next);
    assert_eq!(rig.calls(), "stop");
    assert_eq!(
        (rig.current().as_str(), rig.deck.status),
        ("e", Status::Paused)
    );
}

#[tokio::test]
async fn a_refusal_of_another_service_is_about_the_song() {
    let mut rig = Rig::new();
    rig.album(&["a", "b"], 0);
    rig.event(PlaybackEvent::Refused);
    assert_eq!(told(&rig), [Problem::Refused]);
}
