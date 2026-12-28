use std::path::PathBuf;

use super::*;

impl Reports {
    pub fn settle(&self) {
        self.backlog.settle();
    }

    pub fn waiting(&self, service: &str) -> usize {
        self.backlog.count(service)
    }

    /// Leaves a listen of a song called `title` for a service.
    pub fn leave(&self, service: &str, title: &str) {
        self.backlog.push(service, play(title));
    }
}

fn play(title: &str) -> Play {
    let track = Track {
        name: title.into(),
        artists: "Somebody".into(),
        ..Default::default()
    };
    listen(&track, SystemTime::now(), None).unwrap()
}

#[test]
fn overtaken_progress_is_dropped() {
    use Report::*;
    let mut batch = VecDeque::from([Playing, Progress, Progress, Paused, Playing, Progress]);
    drop_overtaken(&mut batch, |report| *report);
    assert_eq!(batch, [Playing, Paused, Playing, Progress]);
}

#[test]
fn a_song_without_an_artist_makes_no_listen() {
    let track = Track {
        name: "a".into(),
        ..Default::default()
    };
    assert!(listen(&track, SystemTime::now(), None).is_none());
}

#[test]
fn a_broken_backlog_starts_empty() {
    let file: PathBuf =
        std::env::temp_dir().join(format!("sonora-backlog-{:x}.json", fastrand::u64(..)));
    std::fs::write(&file, "[{").unwrap();
    let backlog = Backlog::open(file.clone());
    assert_eq!(backlog.count("fm"), 0);
    backlog.push("fm", play("a"));
    backlog.settle();
    assert_eq!(Backlog::open(file.clone()).count("fm"), 1);
    std::fs::remove_file(file).ok();
}

#[test]
fn the_listens_of_the_first_version_are_still_read_past_one_that_is_not() {
    let file: PathBuf =
        std::env::temp_dir().join(format!("sonora-backlog-{:x}.json", fastrand::u64(..)));
    let listen = r#"{"service":"fm","play":{"artist":"Ada","title":"A","album":null,
        "duration":{"secs":180,"nanos":0},"at":{"secs_since_epoch":1766000000,"nanos_since_epoch":0}}}"#;
    std::fs::write(
        &file,
        format!(r#"[{listen},{{"service":"fm","play":7}},{listen}]"#),
    )
    .unwrap();
    assert_eq!(Backlog::open(file.clone()).count("fm"), 2);
    std::fs::remove_file(file).ok();
}
