use super::*;

/// What a playback says of the things a tap changes, without the clock.
fn seen(playback: &Playback) -> (String, Status, Option<Origin>, bool, bool, u64, u64) {
    let name = playback
        .track
        .as_ref()
        .map(|track| track.name.clone())
        .unwrap_or_default();
    (
        name,
        playback.status,
        playback.origin.clone(),
        playback.has_previous,
        playback.has_next,
        playback.duration_ms,
        playback.position_ms / 1000,
    )
}

impl Rig {
    /// Carries out every tap that waits.
    fn catch_up(&mut self) {
        while let Ok(command) = self.incoming.try_recv() {
            if matches!(command, Command::Tapped(..)) {
                self.deck.take(command);
            }
        }
    }

    /// Taps and checks that the answer is what the player comes to by itself.
    fn agrees(&mut self, handle: &Handle, command: Command) -> Playback {
        let said = handle.tap(command);
        self.catch_up();
        let told = handle.playback();
        assert_eq!(seen(&said), seen(&told));
        assert_eq!(
            (said.shuffle, said.repeat, said.autoplay),
            (told.shuffle, told.repeat, told.autoplay)
        );
        assert_eq!(said.tap, told.tap);
        said
    }
}

#[tokio::test]
async fn a_tap_is_answered_with_what_the_player_comes_to() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.album(&["a", "x1", "b", "c"], 0).reaches(1);
    rig.agrees(&handle, Command::Pause);
    rig.agrees(&handle, Command::Resume);
    rig.agrees(&handle, Command::Next);
    assert_eq!(
        rig.current(),
        "b",
        "a song that is not streamed is passed over"
    );
    rig.agrees(&handle, Command::Previous);
    assert_eq!(rig.current(), "a");
    rig.agrees(&handle, Command::Previous);
    rig.sounds();
    let last = rig.uid(QueuePosition::Upcoming(2));
    rig.agrees(&handle, Command::Jump(last));
    assert_eq!(rig.current(), "c");
    rig.agrees(&handle, Command::Next);
    assert_eq!(rig.current(), "c", "nothing follows");
    rig.agrees(&handle, Command::StepBack);
    rig.agrees(&handle, Command::Repeat(Repeat::All));
    rig.agrees(&handle, Command::Repeat(Repeat::Off));
    rig.agrees(&handle, Command::Autoplay(false));
    rig.agrees(&handle, Command::Shuffle(true));
}

#[tokio::test]
async fn previous_is_told_to_start_a_song_over_that_is_under_way() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.album(&["a", "b"], 1).reaches(40);
    let said = rig.agrees(&handle, Command::Previous);
    assert_eq!(
        (said.track.unwrap().name.as_str(), said.position_ms),
        ("b", 0)
    );
}

#[tokio::test]
async fn what_starts_is_told_with_its_song() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.send(Command::Autoplay(true));
    let play = |ids: &[&str], index| Command::Play {
        slug: "one".into(),
        tracks: songs(ids),
        index,
        origin: Some(album()),
    };
    let all = |shuffled| Command::PlayAny {
        slug: "one".into(),
        tracks: songs(&["x1", "b", "c", "d", "e", "f"]),
        origin: Some(album()),
        shuffled,
        opener: None,
    };
    rig.agrees(&handle, play(&["a", "b"], 1));
    let same = rig.agrees(&handle, play(&["x1", "b"], 0));
    assert_eq!(
        same.track.unwrap().name,
        "b",
        "a song that is not streamed leaves what plays alone"
    );
    rig.agrees(&handle, all(false));
    assert_eq!(rig.current(), "b");
    for _ in 0..8 {
        assert!(rig.agrees(&handle, all(true)).shuffle);
    }
    let radio = rig.agrees(&handle, tuned("seed"));
    assert_eq!(radio.origin.unwrap().kind, OriginKind::Radio);
}

#[tokio::test]
async fn quick_taps_build_on_each_other_and_end_where_the_player_does() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.album(&["a", "b", "c", "d", "e", "f", "g"], 0);
    let names: Vec<_> = (0..5)
        .map(|_| handle.tap(Command::Next).track.unwrap().name)
        .collect();
    assert_eq!(
        names,
        ["b", "c", "d", "e", "f"],
        "the player has taken none of them in yet"
    );
    assert_eq!(handle.tap(Command::StepBack).track.unwrap().name, "e");
    let last = [Command::Toggle, Command::Toggle, Command::Toggle].map(|tap| handle.tap(tap));
    assert_eq!(
        last.each_ref().map(|said| said.status),
        [Status::Paused, Status::Loading, Status::Paused]
    );
    rig.catch_up();
    let told = handle.playback();
    assert_eq!(
        (rig.current(), seen(&told), told.tap),
        ("e".into(), seen(&last[2]), 9)
    );
}

#[tokio::test]
async fn a_report_names_the_last_tap_it_takes_in() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.album(&["a", "b", "c"], 0);
    let first = handle.tap(Command::Next);
    let second = handle.tap(Command::Next);
    rig.told.playbacks.lock().unwrap().clear();
    // Something that was on its way before the taps.
    rig.send(Command::Autoplay(false));
    assert!(
        rig.told
            .playbacks
            .lock()
            .unwrap()
            .iter()
            .all(|told| told.tap < first.tap)
    );
    rig.catch_up();
    assert_eq!(
        rig.told.playbacks.lock().unwrap().last().unwrap().tap,
        second.tap
    );
    // A tap that changes nothing is answered as well.
    rig.send(Command::Pause)
        .told
        .playbacks
        .lock()
        .unwrap()
        .clear();
    let idle = handle.tap(Command::Pause);
    rig.catch_up();
    assert_eq!(
        rig.told.playbacks.lock().unwrap().last().unwrap().tap,
        idle.tap
    );
}

#[tokio::test]
async fn a_button_does_what_it_showed_when_the_song_stopped_meanwhile() {
    let mut rig = Rig::new();
    let handle = rig.handle();
    rig.album(&["a", "b"], 0);
    let said = handle.tap(Command::Toggle);
    // The song stops by itself before the tap arrives.
    rig.send(Command::Pause);
    rig.catch_up();
    assert_eq!(
        (said.status, handle.playback().status),
        (Status::Paused, Status::Paused)
    );
}

#[tokio::test]
async fn a_song_is_told_before_the_engine_gets_it() {
    let mut rig = Rig::new();
    let (told, calls) = (rig.told.clone(), rig.calls.clone());
    /// Notes in the engine's own list when the player says something.
    struct Order(Arc<Told>, Calls);
    impl Listener for Order {
        fn playback(&self, playback: Playback) {
            self.1
                .lock()
                .unwrap()
                .push(format!("told {:?}", playback.status));
            self.0.playback(playback);
        }
        fn progress(&self, _: u64, _: u64) {}
        fn queue(&self, _: Queue) {}
        fn problem(&self, _: Problem) {}
        fn notice(&self, _: PlayerNotice) {}
        fn session(&self, _: Together) {}
        fn session_notice(&self, _: SessionNotice) {}
        fn session_follows(&self, _: String) {}
    }
    rig.deck.listener = Arc::new(Order(told, calls));
    rig.album(&["a", "b"], 0);
    assert_eq!(rig.calls(), "told Loading, start, load a, told Playing");
    rig.send(Command::Pause);
    assert_eq!(rig.calls(), "told Paused, pause");
    rig.send(Command::Resume);
    assert_eq!(rig.calls(), "told Loading, play");
}

#[tokio::test]
async fn a_step_between_similar_songs_stays_in_their_radio() {
    let mut rig = Rig::with_radio(Some(vec!["s1", "s2"]));
    let handle = rig.handle();
    rig.album(&["a"], 0).similar().await;
    let radio = Origin {
        kind: OriginKind::Radio,
        id: "a".into(),
        name: "a".into(),
    };
    rig.send(Command::Next).sounds();
    assert_eq!(handle.playback().origin, Some(radio.clone()));
    rig.agrees(&handle, Command::Next);
    rig.sounds();
    assert_eq!(rig.agrees(&handle, Command::StepBack).origin, Some(radio));
    rig.sounds();
    assert_eq!(rig.agrees(&handle, Command::StepBack).origin, Some(album()));
}
