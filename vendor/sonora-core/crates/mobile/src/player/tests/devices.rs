//! A denied account that plays on another device.

use music::connect::{Command as Order, Connect};

use super::*;
use crate::connect::{PlaybackDevice, rehearsal};

/// A deck whose Spotify account was denied the first of `ids` and then moved to a speaker.
async fn moved(ids: &[&str]) -> Rig {
    let mut rig = Rig::new();
    rig.deck.accounts.connect(
        "spotify",
        Arc::new(rehearsal::world(vec![rehearsal::speaker()])),
    );
    rig.sign_in("spotify", Features::default());
    rig.send(Command::Play {
        slug: "spotify".into(),
        tracks: songs(ids),
        index: 0,
        origin: None,
    });
    rig.event(PlaybackEvent::Refused);
    let speaker = PlaybackDevice::from(&rehearsal::speaker());
    rig.deck
        .accounts
        .network("spotify")
        .unwrap()
        .choose(speaker);
    rig.calls();
    rig.send(Command::Moved("spotify".into()));
    rig
}

fn playing(command: &Command) -> bool {
    matches!(command, Command::Engine(_, PlaybackEvent::Playing { .. }))
}

#[tokio::test(start_paused = true)]
async fn a_queue_plays_through_on_the_device() {
    let mut rig = moved(&["a", "b", "c"]).await;
    rig.until(playing).await;
    assert_eq!(
        (rig.current().as_str(), rig.deck.status),
        ("a", Status::Playing)
    );
    let shown = rig
        .told
        .playbacks
        .lock()
        .unwrap()
        .last()
        .unwrap()
        .device
        .clone();
    assert_eq!(shown.unwrap().name, "Kitchen");
    for next in ["b", "c"] {
        rig.until_within(200, playing).await;
        assert_eq!(
            (rig.current().as_str(), rig.deck.status),
            (next, Status::Playing)
        );
    }
    // The app that plays counts the songs itself.
    assert_eq!(rig.plays.lock().unwrap().len(), 0);
    assert_eq!(
        rig.told.problems.lock().unwrap().as_slice(),
        [Problem::Denied]
    );
    assert_eq!(rig.calls(), "stop");
}

#[tokio::test(start_paused = true)]
async fn a_device_that_is_several_songs_on_takes_the_queue_along() {
    let mut rig = moved(&["a", "b", "c", "d"]).await;
    rig.until(playing).await;
    let uid = rig.deck.order.upcoming_uids().nth(1).unwrap().to_owned();
    rig.event(PlaybackEvent::Commanded(Order::SelectQueue(uid)));
    assert_eq!(
        (rig.past(), rig.current(), rig.upcoming()),
        ("a b".into(), "c".into(), "d".into())
    );
}

#[tokio::test(start_paused = true)]
async fn a_lost_device_leaves_the_song_and_is_named() {
    let mut rig = Rig::new();
    let (link, _requests, _events) = Connect::new("sonora".into());
    rig.deck.accounts.connect("spotify", Arc::new(link));
    rig.sign_in("spotify", Features::default());
    rig.deck
        .accounts
        .network("spotify")
        .unwrap()
        .choose((&rehearsal::speaker()).into());
    rig.send(Command::Play {
        slug: "spotify".into(),
        tracks: songs(&["a", "b"]),
        index: 0,
        origin: None,
    });
    rig.until_within(20, |command| {
        matches!(command, Command::Engine(_, PlaybackEvent::Commanded(_)))
    })
    .await;
    assert_eq!(
        (rig.current().as_str(), rig.deck.status),
        ("a", Status::Paused)
    );
    let told = rig.told.problems.lock().unwrap().clone();
    assert_eq!(
        told,
        [Problem::DeviceLost {
            device: "Kitchen".into()
        }]
    );
}

#[tokio::test(start_paused = true)]
async fn the_list_ends_before_a_song_of_another_account() {
    let mut rig = moved(&["a", "b", "x1", "c"]).await;
    let names = |rig: &Rig| {
        let lineup = rig.deck.lineup();
        let names: Vec<_> = lineup.songs.iter().map(|song| song.id.clone()).collect();
        (names.join(" "), lineup.whole)
    };
    assert_eq!(names(&rig), ("a b c".into(), true));
    rig.send(queued("one", &["o"], QueuePlacement::Next));
    assert_eq!(names(&rig), ("a".into(), false));
    rig.send(Command::Next)
        .send(Command::Next)
        .send(Command::Repeat(Repeat::All));
    assert_eq!(names(&rig), ("b c a".into(), false));
    rig.send(Command::Sleep(Some(Sleep::EndOfTrack)));
    assert_eq!(names(&rig), ("b".into(), true));
}

#[tokio::test]
async fn an_account_that_plays_by_itself_keeps_its_engine() {
    let mut rig = Rig::new();
    rig.sign_in("spotify", Features::default());
    rig.send(Command::Play {
        slug: "spotify".into(),
        tracks: songs(&["a", "b"]),
        index: 0,
        origin: None,
    })
    .sounds();
    assert_eq!(rig.calls(), "start, load a");
    assert_eq!(
        rig.told.playbacks.lock().unwrap().last().unwrap().device,
        None
    );
    rig.ends().sounds();
    tokio::task::yield_now().await;
    assert_eq!(rig.plays.lock().unwrap().len(), 1);
}
