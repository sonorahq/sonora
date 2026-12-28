//! Listening together, against a session server of the test's own.

use futures::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{WebSocketStream, accept_async};

use super::*;
use crate::player::listening::{Ask, News, owners};

/// The server's end of a session, with the player it talks to.
struct Shared {
    rig: Rig,
    socket: WebSocketStream<TcpStream>,
    /// What the player sent first.
    opening: Value,
}

fn now() -> u64 {
    rooms::link::now()
}

fn carried(id: &str, provider: &str) -> Value {
    let mut track = serde_json::to_value(song(id)).unwrap();
    track["provider"] = provider.into();
    track
}

fn state(id: &str, upcoming: &[&str], playing: bool, position: u64) -> Value {
    let upcoming: Vec<Value> = upcoming.iter().map(|id| carried(id, "one")).collect();
    json!({ "track": carried(id, "one"), "upcoming": upcoming, "playing": playing, "position": position, "at": now() })
}

impl Shared {
    /// Opens a session from `rig`, as its host or as somebody who joins it while `playing` is on.
    async fn open(mut rig: Rig, host: bool, needs: &[&str], playing: Option<Value>) -> Self {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let settings = &rig.deck.accounts.settings;
        settings.set_official_sessions(false);
        settings.set_session_server(format!("ws://{}", server.local_addr().unwrap()));
        rig.deck.accounts.show(Some("one".into()));
        rig.send(Command::Session(if host {
            Ask::Start
        } else {
            Ask::Join("123 456".into())
        }));
        let mut socket = accept_async(server.accept().await.unwrap().0)
            .await
            .unwrap();
        let Some(Ok(Message::Text(opening))) = socket.next().await else {
            panic!("nothing was asked")
        };
        let opening = serde_json::from_str(&opening).unwrap();
        let mut shared = Self {
            rig,
            socket,
            opening,
        };
        let member =
            |id: &str, host: bool| json!({ "id": id, "name": id, "host": host, "provider": "one" });
        shared
            .tell(json!({
                "type": "joined", "code": "123456", "provider": "one", "needs": needs, "you": "me",
                "members": [member("other", !host), member("me", host)], "state": playing, "now": now(),
            }))
            .await;
        shared.settle().await;
        shared
    }

    async fn tell(&mut self, reply: Value) {
        self.socket
            .send(Message::Text(reply.to_string().into()))
            .await
            .unwrap();
    }

    /// Somebody else in the session sets its state.
    async fn hear(&mut self, state: Value) {
        self.tell(json!({ "type": "state", "state": state, "by": "other", "seq": 1 }))
            .await;
        self.settle().await;
    }

    /// Lets both ends work until nothing is on its way any more, and answers what the player said
    /// of itself meanwhile. The server echoes that, as the real one does.
    async fn settle(&mut self) -> Vec<Value> {
        let mut said = Vec::new();
        loop {
            tokio::select! {
                command = self.rig.incoming.recv() => { self.rig.deck.take(command.unwrap()); }
                message = self.socket.next() => {
                    let Some(Ok(message)) = message else { return said };
                    let Message::Text(text) = message else { continue };
                    let request: Value = serde_json::from_str(&text).unwrap();
                    match request["type"].as_str().unwrap() {
                        "ping" => self.tell(json!({ "type": "pong", "t": request["t"], "now": now() })).await,
                        "state" => {
                            let mut state = request["state"].clone();
                            state["at"] = now().into();
                            self.tell(json!({ "type": "state", "state": state, "by": "me", "seq": request["seq"] })).await;
                            said.push(request["state"].clone());
                        }
                        _ => said.push(request),
                    }
                }
                () = tokio::time::sleep(Duration::from_millis(120)) => return said,
            }
        }
    }

    async fn does(&mut self, command: Command) -> Vec<Value> {
        self.rig.send(command);
        self.settle().await
    }

    fn session(&self) -> SharedSession {
        match self.rig.told.sessions.lock().unwrap().last() {
            Some(Together::Here { session }) => session.clone(),
            other => panic!("in no session: {other:?}"),
        }
    }

    fn notices(&self) -> Vec<SessionNotice> {
        std::mem::take(&mut *self.rig.told.session_notices.lock().unwrap())
    }
}

/// What a state says in short, as `a+b,c playing`.
fn short(state: &Value) -> String {
    let names: Vec<&str> = state["upcoming"]
        .as_array()
        .unwrap()
        .iter()
        .map(|track| track["name"].as_str().unwrap())
        .collect();
    let how = if state["playing"] == true {
        "playing"
    } else {
        "paused"
    };
    format!(
        "{}+{} {how}",
        state["track"]["name"].as_str().unwrap_or("-"),
        names.join(",")
    )
}

fn shorts(states: &[Value]) -> Vec<String> {
    states.iter().map(short).collect()
}

#[tokio::test]
async fn a_start_shares_what_plays_and_shows_its_code() {
    let mut rig = Rig::new();
    rig.album(&["a", "b", "c"], 0);
    let mut shared = Shared::open(rig, true, &[], None).await;
    assert_eq!(
        (
            shared.opening["type"].as_str(),
            shared.opening["name"].as_str()
        ),
        (Some("create"), Some("Ada"))
    );
    let session = shared.session();
    assert_eq!(
        (
            session.code.as_str(),
            session.hosting,
            session.members.len()
        ),
        ("123456", true, 2)
    );
    assert!(session.members[0].you, "the host comes first");
    // Nothing changes, so nothing more is said.
    assert_eq!(shared.settle().await, Vec::<Value>::new());
    let said = shared.does(Command::Pause).await;
    assert_eq!(shorts(&said), ["a+b,c paused"]);
}

#[tokio::test]
async fn a_member_plays_from_where_the_session_is() {
    let mut rig = Rig::new();
    rig.album(&["x1", "z"], 1);
    rig.calls();
    let mut shared =
        Shared::open(rig, false, &[], Some(state("a", &["b", "c"], true, 30_000))).await;
    assert_eq!(shared.opening["code"], "123456");
    assert_eq!(
        (shared.rig.current(), shared.rig.upcoming()),
        ("a".into(), "b c".into())
    );
    let loaded = shared.rig.calls();
    let at: u64 = loaded
        .rsplit_once("load a @")
        .expect(&loaded)
        .1
        .parse()
        .unwrap();
    assert!((30_000..31_000).contains(&at), "{loaded}");
    // What the session did to playback here does not go back to it.
    shared.rig.sounds();
    assert_eq!(shorts(&shared.settle().await), Vec::<String>::new());
}

#[tokio::test]
async fn a_pause_goes_both_ways_and_never_in_a_circle() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &["b"], true, 0))).await;
    shared.rig.sounds();
    shared.settle().await;
    shared.rig.calls();
    shared.hear(state("a", &["b"], false, 5_000)).await;
    assert_eq!(
        (shared.rig.deck.status, shared.rig.deck.now().as_secs()),
        (Status::Paused, 5)
    );
    assert_eq!(shared.rig.calls(), "pause, seek 5000");
    assert_eq!(shorts(&shared.settle().await), Vec::<String>::new());
    let said = shared.does(Command::Resume).await;
    assert_eq!(
        shorts(&said),
        ["a+b paused"],
        "it sounds for nobody while it loads"
    );
    shared.rig.sounds();
    assert_eq!(shorts(&shared.settle().await), ["a+b playing"]);
}

#[tokio::test]
async fn a_seek_of_the_listener_is_shared_and_one_of_the_session_is_not() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &[], true, 0))).await;
    shared.rig.sounds();
    shared.settle().await;
    let said = shared.does(Command::Seek(Duration::from_secs(60))).await;
    assert_eq!(said.len(), 1);
    assert!((60_000..60_500).contains(&said[0]["position"].as_u64().unwrap()));
    let id = shared.rig.deck.current_id();
    shared.rig.event(PlaybackEvent::Seeked {
        id,
        at: Duration::from_secs(60),
    });
    shared.settle().await;
    shared.rig.calls();
    shared.hear(state("a", &[], true, 90_000)).await;
    assert!(shared.rig.calls().starts_with("seek 90"));
    assert_eq!(shorts(&shared.settle().await), Vec::<String>::new());
}

#[tokio::test]
async fn a_song_the_listener_starts_plays_for_everyone() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &[], true, 0))).await;
    let play = Command::Play {
        slug: "one".into(),
        tracks: songs(&["d", "e"]),
        index: 0,
        origin: None,
    };
    assert_eq!(shorts(&shared.does(play).await), ["d+e paused"]);
    shared.rig.sounds();
    assert_eq!(shorts(&shared.settle().await), ["d+e playing"]);
}

#[tokio::test]
async fn a_call_stops_the_music_here_alone() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &["b"], true, 0))).await;
    shared.rig.sounds();
    shared.settle().await;
    assert_eq!(
        shorts(&shared.does(Command::Aside).await),
        Vec::<String>::new()
    );
    assert_eq!(shared.rig.deck.status, Status::Paused);
    // The others go on to another song, which does not start in the middle of the call.
    shared.hear(state("b", &["c"], true, 10_000)).await;
    assert_eq!(
        (shared.rig.deck.status, shared.rig.current()),
        (Status::Paused, "a".into())
    );
    let said = shared.does(Command::Resume).await;
    assert_eq!(
        (shorts(&said), shared.rig.current()),
        (Vec::new(), "b".into())
    );
    assert!(shared.rig.deck.wants_play);
}

#[tokio::test]
async fn a_song_that_fails_here_keeps_the_session_where_it_is() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &["b"], true, 0))).await;
    shared.rig.fails();
    assert_eq!(shorts(&shared.settle().await), Vec::<String>::new());
    assert_eq!(
        shared.notices(),
        [SessionNotice::SongFailed { song: "a".into() }]
    );
    assert_eq!(
        shared.session().wait,
        Some(SessionWait {
            song: "a".into(),
            looking: false
        })
    );
    assert!(!shared.rig.deck.wants_play);
    // Play does not get the listener away from the others.
    assert_eq!(
        shorts(&shared.does(Command::Resume).await),
        Vec::<String>::new()
    );
    assert!(!shared.rig.deck.wants_play);
    shared.hear(state("b", &[], true, 0)).await;
    assert_eq!(
        (shared.rig.current(), shared.session().wait),
        ("b".into(), None)
    );
    assert!(shared.rig.deck.wants_play);
}

#[tokio::test]
async fn only_the_host_says_that_a_song_is_over() {
    for host in [true, false] {
        let mut rig = Rig::new();
        rig.album(&["a", "b", "c"], 0);
        let playing = (!host).then(|| state("a", &["b", "c"], true, 170_000));
        let mut shared = Shared::open(rig, host, &[], playing).await;
        shared.rig.ends();
        let said = shared.settle().await;
        shared.rig.sounds();
        let later = shared.settle().await;
        assert_eq!(shared.rig.current(), "b");
        match host {
            true => assert_eq!(
                shorts(&said).last().map(String::as_str),
                Some("b+c playing")
            ),
            false => assert_eq!((said, later), (Vec::new(), Vec::new())),
        }
    }
}

#[tokio::test]
async fn an_emptied_queue_is_filled_by_the_session_again() {
    let playing = state("a", &["b"], true, 0);
    let mut shared = Shared::open(Rig::new(), false, &["cross-provider"], Some(playing)).await;
    // The pages go over to another account, which empties the queue.
    let said = shared.does(Command::Leave).await;
    assert_eq!(
        (shorts(&said), shared.rig.current()),
        (Vec::new(), "a".into())
    );
}

#[tokio::test]
async fn the_end_of_a_session_leaves_the_music_alone() {
    let mut shared = Shared::open(Rig::new(), false, &[], Some(state("a", &["b"], true, 0))).await;
    shared.rig.sounds();
    shared.tell(json!({ "type": "ended" })).await;
    shared.settle().await;
    assert_eq!(shared.notices(), [SessionNotice::Ended]);
    assert_eq!(
        shared.rig.told.sessions.lock().unwrap().last(),
        Some(&Together::Apart)
    );
    assert_eq!(
        (shared.rig.deck.status, shared.rig.upcoming()),
        (Status::Playing, "b".into())
    );
}

#[tokio::test]
async fn a_lost_connection_is_made_again_until_the_session_is_gone() {
    let mut shared = Shared::open(Rig::new(), false, &[], None).await;
    let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("ws://{}", server.local_addr().unwrap());
    shared
        .rig
        .deck
        .accounts
        .settings
        .set_session_server(address);
    shared.socket.close(None).await.unwrap();
    let mut rig = shared.rig;
    rig.until(|command| {
        matches!(
            command,
            Command::News(_, News::Heard(rooms::link::Heard::Lost))
        )
    })
    .await;
    assert!(
        matches!(rig.told.sessions.lock().unwrap().last(), Some(Together::Here { session }) if session.reconnecting)
    );
    rig.until(|command| matches!(command, Command::News(_, News::Retry)))
        .await;
    let mut socket = accept_async(server.accept().await.unwrap().0)
        .await
        .unwrap();
    let Some(Ok(Message::Text(again))) = socket.next().await else {
        panic!("nothing was asked")
    };
    let again: Value = serde_json::from_str(&again).unwrap();
    assert_eq!(
        (again["type"].as_str(), again["code"].as_str()),
        (Some("join"), Some("123456"))
    );
    let refusal = json!({ "type": "error", "reason": "not_found" });
    socket
        .send(Message::Text(refusal.to_string().into()))
        .await
        .unwrap();
    rig.until(|command| {
        matches!(
            command,
            Command::News(_, News::Heard(rooms::link::Heard::Reply(_)))
        )
    })
    .await;
    assert_eq!(
        *rig.told.session_notices.lock().unwrap(),
        [SessionNotice::Ended]
    );
}

/// A private cover carries the server's credentials, so a public song with the same id must not
/// let it out.
#[test]
fn a_cover_stays_private_when_another_service_uses_the_same_id() {
    let (shared, own) = (TrackId::from("42"), TrackId::from("7"));
    let songs = [(&shared, "subsonic"), (&own, "deezer"), (&shared, "deezer")];

    let owners = owners(songs.into_iter(), |slug| slug == "deezer");

    assert_eq!(owners[&shared], ("subsonic", false));
    assert_eq!(owners[&own], ("deezer", true));
}
