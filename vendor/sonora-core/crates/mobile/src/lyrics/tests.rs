use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;

use super::*;
use crate::network::Link;

/// Answers with the same sheet every time, or fails when it has none, and counts the questions.
struct Source {
    name: &'static str,
    sheet: Option<music::Lyrics>,
    after: Duration,
    asked: AtomicUsize,
}

#[async_trait]
impl LyricsProvider for Source {
    fn name(&self) -> &'static str {
        self.name
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        self.asked.fetch_add(1, Ordering::Relaxed);
        tokio::time::sleep(self.after).await;
        let lyrics = self
            .sheet
            .clone()
            .ok_or_else(|| anyhow::anyhow!("connection refused"))?;
        Ok(vec![LyricsHit {
            source: self.name,
            lyrics,
            title: query.title.clone(),
            artist: query.artist.clone(),
            duration: Some(query.duration),
            ..LyricsHit::default()
        }])
    }
}

fn source(name: &'static str, sheet: Option<music::Lyrics>, after: u64) -> Arc<Source> {
    Arc::new(Source {
        name,
        sheet,
        after: Duration::from_millis(after),
        asked: AtomicUsize::new(0),
    })
}

/// A sheet of twelve lines through three minutes, timed by the word or by the line.
fn timed(worded: bool) -> music::Lyrics {
    let line = |at: u64| {
        let word = |place: u64, text: &str| music::LyricsWord {
            start: Duration::from_secs(at * 14 + place),
            end: Duration::from_secs(at * 14 + place + 1),
            text: text.to_owned(),
        };
        music::LyricsLine {
            start: Duration::from_secs(at * 14),
            end: Some(Duration::from_secs(at * 14 + 10)),
            text: format!("line number{at}"),
            words: worded.then(|| vec![word(0, "line "), word(1, &format!("number{at}"))]),
            ..music::LyricsLine::default()
        }
    };
    music::Lyrics::Synced {
        lines: (0..12).map(line).collect(),
    }
}

fn query(id: &str) -> LyricsQuery {
    LyricsQuery {
        title: "Song".to_owned(),
        artist: "Singer".to_owned(),
        album: None,
        duration: Duration::from_secs(180),
        isrc: None,
        track: Some(TrackKey {
            provider: "youtube",
            kind: "youtube",
            id: id.to_owned(),
        }),
    }
}

/// A folder that goes with the test.
struct Folder(std::path::PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("sonora-lyrics-{name}-{}", std::process::id()));
        std::fs::create_dir_all(path.join("kept")).unwrap();
        Self(path)
    }

    fn lyricist(&self, sources: &[&Arc<Source>]) -> (Arc<Lyricist>, Arc<Network>) {
        let network = Arc::new(Network::new());
        let sources = sources
            .iter()
            .map(|source| (*source).clone() as Arc<dyn LyricsProvider>)
            .collect();
        (
            Arc::new(Lyricist::new(
                sources,
                Arc::new(Settings::for_test()),
                &self.0,
                &self.0.join("kept"),
                network.clone(),
            )),
            network,
        )
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn best(answer: &LyricsAnswer) -> &str {
    match answer {
        LyricsAnswer::Found { lyrics, .. } => &lyrics.source,
        _ => "none",
    }
}

#[tokio::test]
async fn word_times_beat_a_source_ranked_higher() {
    let folder = Folder::new("worded");
    let (unison, youtube) = (
        source("Unison", Some(timed(false)), 0),
        source("YouTube Music", Some(timed(true)), 60),
    );
    let (lyricist, _) = folder.lyricist(&[&unison, &youtube]);
    let early = Mutex::new(Vec::new());
    let answer = lyricist
        .lookup(query("a"), |answer| {
            early.lock().unwrap().push(best(&answer).to_owned())
        })
        .await
        .unwrap();
    assert_eq!(best(&answer), "YouTube Music");
    let LyricsAnswer::Found { others, .. } = &answer else {
        panic!("nothing found")
    };
    assert_eq!(
        others
            .iter()
            .map(|sheet| &*sheet.source)
            .collect::<Vec<_>>(),
        ["Unison"]
    );
    assert_eq!(early.lock().unwrap()[0], "Unison");
}

#[tokio::test]
async fn a_source_that_is_off_is_not_asked() {
    let folder = Folder::new("off");
    let (genius, lrclib) = (
        source("Genius", Some(timed(true)), 0),
        source("LrcLib", Some(timed(false)), 0),
    );
    let (lyricist, _) = folder.lyricist(&[&genius, &lrclib]);
    assert_eq!(
        best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
        "LRCLIB"
    );
    assert_eq!(genius.asked.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn an_answer_outlives_the_launch_and_the_network() {
    let folder = Folder::new("disk");
    let unison = source("Unison", Some(timed(true)), 0);
    folder
        .lyricist(&[&unison])
        .0
        .lookup(query("a"), |_| {})
        .await
        .unwrap();

    let (lyricist, network) = folder.lyricist(&[&unison]);
    network.tell(Link {
        reachable: false,
        metered: false,
    });
    assert_eq!(
        best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
        "Unison"
    );
    let error = lyricist.lookup(query("b"), |_| {}).await.unwrap_err();
    assert!(music::trouble::offline(&format!("{error:#}")), "{error:#}");
    assert_eq!(unison.asked.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn only_a_source_that_failed_is_asked_again() {
    let folder = Folder::new("failed");
    let (unison, lrclib) = (
        source("Unison", Some(timed(true)), 0),
        source("LrcLib", None, 0),
    );
    let (lyricist, _) = folder.lyricist(&[&unison, &lrclib]);
    for _ in 0..2 {
        assert_eq!(
            best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
            "Unison"
        );
    }
    assert_eq!(
        (
            unison.asked.load(Ordering::Relaxed),
            lrclib.asked.load(Ordering::Relaxed)
        ),
        (1, 2)
    );

    let (lyricist, _) = folder.lyricist(&[&lrclib]);
    assert!(lyricist.lookup(query("b"), |_| {}).await.is_err());
}

#[tokio::test]
async fn two_that_ask_at_once_share_one_lookup() {
    let folder = Folder::new("shared");
    let unison = source("Unison", Some(timed(true)), 60);
    let (lyricist, _) = folder.lyricist(&[&unison]);
    let (ahead, answer) = tokio::join!(
        lyricist.ahead(query("a")),
        lyricist.lookup(query("a"), |_| {})
    );
    let () = ahead;
    assert_eq!(best(&answer.unwrap()), "Unison");
    assert_eq!(unison.asked.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_lookup_by_new_settings_does_not_follow_the_old_one() {
    let folder = Folder::new("choice");
    let (unison, youtube) = (
        source("Unison", Some(timed(false)), 40),
        source("YouTube Music", Some(timed(true)), 40),
    );
    let (lyricist, _) = folder.lyricist(&[&unison, &youtube]);
    let started = lyricist.clone();
    let before = tokio::spawn(async move { started.lookup(query("a"), |_| {}).await });
    while unison.asked.load(Ordering::Relaxed) == 0 {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    lyricist.settings.set_worded_lyrics_first(false);
    assert_eq!(
        best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
        "Unison"
    );
    assert_eq!(best(&before.await.unwrap().unwrap()), "YouTube Music");
    assert!(lyricist.held().asking.is_empty());
}

#[tokio::test]
async fn a_downloads_lyrics_last_until_it_is_removed() {
    let folder = Folder::new("kept");
    let unison = source("Unison", Some(timed(true)), 0);
    folder
        .lyricist(&[&unison])
        .0
        .keep(query("a"))
        .await
        .unwrap();
    let emptied = || {
        std::fs::read_dir(&folder.0)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().is_file())
    };
    for file in emptied() {
        std::fs::remove_file(file.path()).unwrap();
    }

    let (lyricist, _) = folder.lyricist(&[&unison]);
    assert_eq!(
        best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
        "Unison"
    );
    assert_eq!(unison.asked.load(Ordering::Relaxed), 1);
    lyricist.release("youtube", &["a".to_owned()]).await;
    let (lyricist, _) = folder.lyricist(&[&unison]);
    lyricist.lookup(query("a"), |_| {}).await.unwrap();
    assert_eq!(unison.asked.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn nothing_is_looked_up_while_lyrics_are_off() {
    let folder = Folder::new("none");
    let lrclib = source("LrcLib", Some(timed(false)), 0);
    let (lyricist, _) = folder.lyricist(&[&lrclib]);
    lyricist.settings.switch_lyrics(false);
    assert_eq!(
        lyricist
            .lookup(query("a"), |_| panic!("an answer"))
            .await
            .unwrap(),
        LyricsAnswer::Missing
    );
    lyricist.ahead(query("b")).await;
    lyricist.keep(query("c")).await.unwrap();
    assert_eq!(lrclib.asked.load(Ordering::Relaxed), 0);
    lyricist.settings.switch_lyrics(true);
    assert_eq!(
        best(&lyricist.lookup(query("a"), |_| {}).await.unwrap()),
        "LRCLIB"
    );
}

#[tokio::test]
async fn lines_light_up_whole_without_karaoke() {
    let folder = Folder::new("whole");
    let lrclib = source("LrcLib", Some(timed(true)), 0);
    let (lyricist, _) = folder.lyricist(&[&lrclib]);
    let first = |answer: LyricsAnswer| match answer {
        LyricsAnswer::Found { mut lyrics, .. } => lyrics.lines.remove(0),
        _ => panic!("nothing found"),
    };
    assert_eq!(
        first(lyricist.lookup(query("a"), |_| {}).await.unwrap())
            .words
            .len(),
        2
    );
    lyricist.settings.switch_karaoke(false);
    let line = first(lyricist.lookup(query("a"), |_| {}).await.unwrap());
    assert!(line.words.is_empty());
    assert_eq!(line.end_ms, Some(2000), "the end of its last word");
    assert_eq!(
        lrclib.asked.load(Ordering::Relaxed),
        1,
        "the sheet itself stays"
    );
}

#[tokio::test]
async fn only_the_chosen_writing_systems_are_read_out() {
    let folder = Folder::new("scripts");
    let words = "Καλημέρα κόσμε, τραγουδάμε μαζί\nΟ ήλιος λάμπει σήμερα";
    let lrclib = source(
        "LrcLib",
        Some(music::Lyrics::Plain {
            text: words.to_owned(),
            romanized: None,
        }),
        0,
    );
    let (lyricist, _) = folder.lyricist(&[&lrclib]);
    let reading = async || match lyricist.lookup(query("a"), |_| {}).await.unwrap() {
        LyricsAnswer::Found { lyrics, .. } => lyrics.lines[0].under.clone().map(|under| under.text),
        _ => panic!("nothing found"),
    };
    assert_eq!(reading().await, None);
    lyricist
        .settings
        .romanize(Some(crate::settings::WritingSystem::Greek));
    assert!(reading().await.is_some_and(|text| text.is_ascii()));
    lyricist.settings.lead_romanized(true);
    assert_eq!(
        reading().await.as_deref(),
        Some("Καλημέρα κόσμε, τραγουδάμε μαζί")
    );
    lyricist.settings.romanize(None);
    assert_eq!(reading().await, None);
}
