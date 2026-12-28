//! What the player keeps for the next launch: its settings and the queue as it stood.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use logic::queue::{Resume, Stub};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::Arc;

use crate::covers::Covers;
use crate::guard::attempt;
use crate::player::{Origin, Repeat};

/// Reads one field of a kept file. A value this version cannot read counts as missing, so it does
/// not take the rest of the file with it.
pub(crate) fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    from: D,
) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value)
        .inspect_err(|error| log::warn!("keeper: a part of a file is unreadable: {error}"))
        .unwrap_or_default())
}

/// The queue file's contents. Anything missing reads as it is on a first launch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Kept {
    pub shuffle: bool,
    #[serde(deserialize_with = "lenient")]
    pub repeat: Repeat,
    pub autoplay: bool,
    #[serde(deserialize_with = "lenient")]
    pub queue: Option<Left>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            shuffle: false,
            repeat: Repeat::Off,
            autoplay: true,
            queue: None,
        }
    }
}

/// The queue a launch left behind.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Left {
    pub resume: Resume<Origin>,
    /// The songs of another account than the queue's own, by their place in it from the first
    /// played to the last coming.
    pub guests: Vec<(usize, String)>,
}

impl Left {
    /// The queue without the songs of the account `slug`, or nothing when it is that account's own
    /// or stopped at one of its songs.
    pub fn without(self, slug: &str) -> Option<Self> {
        let Self { mut resume, guests } = self;
        let theirs = |place: usize| {
            guests
                .iter()
                .any(|(guest, owner)| *guest == place && owner == slug)
        };
        let playing = resume.past.len();
        if resume.provider == slug || resume.current.is_some() && theirs(playing) {
            return None;
        }
        let coming = playing + usize::from(resume.current.is_some());
        let stays = |from: usize| (from..).map(|place| !theirs(place));
        let kept = |stubs: Vec<Stub>, from: usize| {
            stubs
                .into_iter()
                .zip(stays(from))
                .filter(|(_, stays)| *stays)
                .map(|(stub, _)| stub)
                .collect()
        };
        resume.past = kept(resume.past, 0);
        resume.upcoming = kept(resume.upcoming, coming);
        let guests = guests
            .iter()
            .filter(|(_, owner)| owner != slug)
            .map(|(place, owner)| {
                (
                    stays(0).take(*place).filter(|stays| *stays).count(),
                    owner.clone(),
                )
            })
            .collect();
        Some(Self { resume, guests })
    }

    /// Runs every cover through `change`, along with the account it belongs to.
    fn covers(&mut self, change: impl Fn(&str, &str) -> Option<String>) {
        let Self { resume, guests } = self;
        let stubs = resume
            .past
            .iter_mut()
            .chain(&mut resume.current)
            .chain(&mut resume.upcoming);
        for (place, stub) in stubs.enumerate() {
            let owner = guests
                .iter()
                .find(|(guest, _)| *guest == place)
                .map_or(&resume.provider, |(_, slug)| slug);
            let Stub { cover, .. } = stub;
            *cover = cover
                .take()
                .and_then(|cover| change(owner, &cover))
                .map(Arc::from);
        }
    }
}

pub(crate) struct Keeper {
    writer: Writer,
    covers: Arc<Covers>,
}

impl Keeper {
    pub fn new(file: PathBuf, covers: Arc<Covers>) -> Self {
        Self {
            writer: Writer::new(file),
            covers,
        }
    }

    /// Reads what the last launch left. A missing or unreadable file reads as a first launch.
    pub fn read(&self) -> Kept {
        let Ok(bytes) = std::fs::read(&self.writer.file) else {
            return Kept::default();
        };
        let mut kept: Kept = serde_json::from_slice(&bytes)
            .inspect_err(|error| log::warn!("player: the kept queue is unreadable: {error}"))
            .unwrap_or_default();
        if let Some(left) = &mut kept.queue {
            left.covers(|slug, cover| self.covers.restored(slug, cover));
        }
        kept
    }

    pub fn write(&self, mut kept: Kept) {
        let covers = self.covers.clone();
        self.writer.write(move || {
            if let Some(left) = &mut kept.queue {
                left.covers(|slug, cover| Some(covers.bare(slug, cover)));
            }
            serde_json::to_vec(&kept)
        });
    }

    #[cfg(test)]
    pub fn settle(&self) {
        self.writer.settle();
    }
}

type Contents = Box<dyn FnOnce() -> serde_json::Result<Vec<u8>> + Send>;

enum Job {
    Write(Contents),
    /// Answers once everything before it is on the disk.
    #[cfg(test)]
    Settle(Sender<()>),
}

/// Writes one file on a thread of its own, so nobody waits for the disk. Contents that were
/// replaced before their turn are never written.
pub(crate) struct Writer {
    pub file: PathBuf,
    jobs: Sender<Job>,
}

impl Writer {
    pub fn new(file: PathBuf) -> Self {
        let (jobs, incoming) = channel();
        let target = file.clone();
        let started = std::thread::Builder::new()
            .name("sonora-writer".into())
            .spawn(move || work(&target, &incoming));
        if let Err(error) = started {
            log::error!("keeper: nothing will be kept: {error}");
        }
        Self { file, jobs }
    }

    /// Replaces the file with what `contents` makes, which runs on the writer's thread.
    pub fn write(&self, contents: impl FnOnce() -> serde_json::Result<Vec<u8>> + Send + 'static) {
        self.jobs.send(Job::Write(Box::new(contents))).ok();
    }

    #[cfg(test)]
    pub fn settle(&self) {
        let (done, wait) = channel();
        self.jobs.send(Job::Settle(done)).ok();
        wait.recv().ok();
    }
}

fn work(file: &Path, jobs: &Receiver<Job>) {
    while let Ok(first) = jobs.recv() {
        let mut latest = None;
        #[cfg(test)]
        let mut waiting = Vec::new();
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            match job {
                Job::Write(contents) => latest = Some(contents),
                #[cfg(test)]
                Job::Settle(done) => waiting.push(done),
            }
        }
        if let Some(contents) = latest
            && let Some(Err(error)) = attempt(|| {
                contents()
                    .map_err(std::io::Error::from)
                    .and_then(|bytes| replace(file, &bytes))
            })
        {
            log::warn!("keeper: {} is not written: {error}", file.display());
        }
        #[cfg(test)]
        for done in waiting {
            done.send(()).ok();
        }
    }
}

/// Puts `bytes` into `file` in one step, so an app that is stopped in the middle keeps the old one.
fn replace(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let fresh = file.with_extension("new");
    std::fs::write(&fresh, bytes)?;
    std::fs::rename(&fresh, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::OriginKind;

    /// What the first version of the app wrote, which every later one has to read.
    const FIRST: &str = r#"{"shuffle":true,"repeat":"One","autoplay":false,"queue":{
        "resume":{"provider":"tidal","position":65.5,
            "origins":[{"kind":"Playlist","id":"p","name":"Mine"}],
            "current":{"id":"b","name":"B","artists":"Ada","album":"Al","seconds":180.0,"explicit":false,"from":0},
            "past":[{"id":"a","name":"A","artists":"Ada","album":"Al","seconds":60.0,"explicit":true,"kind":"queued"}]},
        "guests":[[0,"deezer"]]}}"#;

    #[test]
    fn a_queue_of_the_first_version_is_still_read() {
        let kept: Kept = serde_json::from_str(FIRST).unwrap();
        assert_eq!(
            (kept.shuffle, kept.repeat, kept.autoplay),
            (true, Repeat::One, false)
        );
        let Left { resume, guests } = kept.queue.unwrap();
        assert_eq!((resume.provider.as_str(), resume.position), ("tidal", 65.5));
        assert_eq!(resume.origins[0].kind, OriginKind::Playlist);
        assert_eq!(
            (
                resume.current.unwrap().name.as_str(),
                resume.past[0].explicit
            ),
            ("B", true)
        );
        assert_eq!(guests, [(0, "deezer".to_owned())]);
    }

    #[test]
    fn a_kept_queue_loses_the_songs_of_an_account_that_left() {
        let stub = |name: &str| Stub {
            id: name.into(),
            name: name.into(),
            ..Stub::default()
        };
        let stubs = |names: &[&str]| names.iter().map(|name| stub(name)).collect::<Vec<_>>();
        let names = |stubs: &[Stub]| {
            stubs
                .iter()
                .map(|stub| stub.name.clone())
                .collect::<Vec<_>>()
        };
        let left = Left {
            resume: Resume {
                provider: "one".into(),
                past: stubs(&["a", "t"]),
                current: Some(stub("b")),
                upcoming: stubs(&["u", "c", "x"]),
                ..Resume::default()
            },
            guests: vec![(1, "two".into()), (3, "two".into()), (5, "three".into())],
        };
        assert_eq!(left.clone().without("four"), Some(left.clone()));
        assert_eq!(left.clone().without("one"), None);
        let kept = left.clone().without("two").unwrap();
        assert_eq!(
            (names(&kept.resume.past), names(&kept.resume.upcoming)),
            (vec!["a".into()], vec!["c".into(), "x".into()])
        );
        assert_eq!(kept.guests, [(3, "three".to_owned())]);
        let stopped = Left {
            guests: vec![(2, "two".into())],
            ..left
        };
        assert_eq!(
            stopped.without("two"),
            None,
            "it stopped at a song of theirs"
        );
    }

    #[test]
    fn a_queue_nobody_can_read_leaves_the_switches() {
        let kept: Kept = serde_json::from_str(&FIRST.replace("Playlist", "Hologram")).unwrap();
        assert_eq!(
            (kept.shuffle, kept.repeat, kept.autoplay, kept.queue),
            (true, Repeat::One, false, None)
        );
        let kept: Kept = serde_json::from_str(&FIRST.replace("One", "Twice")).unwrap();
        assert!(kept.repeat == Repeat::Off && kept.queue.is_some());
    }
}
