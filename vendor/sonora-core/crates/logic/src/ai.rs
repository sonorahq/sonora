//! Songs a streaming service marks as made by AI: which of the coming ones to ask it about, what it
//! answered and how a batch is sifted before it plays.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use music::features::AiMarks;
use music::{Track, TrackId};

/// How many of the songs coming up are checked at a time. The rest are checked as the queue
/// moves toward them, so a long playlist costs no more than the stretch about to play.
const LOOKAHEAD: usize = 100;
/// How long the service may take to say which songs are made by AI. A station waits for the
/// answer before it starts, so a stalled lookup gives up and the music plays unfiltered.
const ASK_TIMEOUT: Duration = Duration::from_secs(30);

/// A song asked about, with what the services judge it by beside its id. A copy restored
/// from an older saved queue may lack its date or its AI flag, so a fresh copy that has them is
/// asked about again.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Asked {
    /// The account the song belongs to, for an app whose queue holds songs of several.
    owner: String,
    id: TrackId,
    dated: bool,
    flagged: bool,
}

impl Asked {
    fn of(owner: &str, track: &Track, id: &TrackId) -> Self {
        Self {
            owner: owner.to_owned(),
            id: id.clone(),
            dated: track.release_date.is_some(),
            flagged: track.meta.ai,
        }
    }
}

/// The ids of those `tracks` that `marks` says are made by AI, failing when the service takes
/// longer than [`ASK_TIMEOUT`] to answer.
pub async fn ask(marks: &dyn AiMarks, tracks: &[Track]) -> anyhow::Result<Vec<TrackId>> {
    tokio::time::timeout(ASK_TIMEOUT, marks.made_by_ai(tracks))
        .await
        .map_err(|_| anyhow::anyhow!("the service took too long to mark songs made by ai"))?
}

/// Leaves out of `tracks` the ones `marks` says are made by AI, for a batch that may start playing
/// before the queue is looked at. Without marks it leaves them all, and so it does when the
/// service cannot answer, since a failed ask is no reason to stop the music.
pub async fn drop_marked(marks: Option<Arc<dyn AiMarks>>, tracks: &mut Vec<Track>) {
    let Some(marks) = marks else {
        return;
    };
    match ask(&*marks, tracks).await {
        Ok(made_by_ai) => {
            tracks.retain(|track| track.id.as_ref().is_none_or(|id| !made_by_ai.contains(id)))
        }
        Err(error) => log::warn!("ai filter: cannot read the service's marks: {error:#}"),
    }
}

/// What the services answered for each song asked about, true when it is made by AI.
#[derive(Default)]
pub struct Verdicts(HashMap<Asked, bool>);

/// A coming song: the account it belongs to, its place in the queue by identity and the track.
pub type Coming<'a> = (&'a str, &'a str, &'a Track);

/// The songs of one account nobody has answered for. [`Verdicts::settle`] takes it back with the
/// answer.
#[derive(Clone, Debug)]
pub struct Question {
    pub owner: String,
    pub tracks: Vec<Track>,
    asked: HashSet<Asked>,
}

/// The coming songs as [`Verdicts`] sorts them.
#[derive(Default)]
pub struct Sifted {
    /// The songs known to be made by AI, to take out of the queue with
    /// [`crate::queue::Order::leave_out`].
    pub known: Vec<String>,
    /// What to ask, a question for each account.
    pub unknown: Vec<Question>,
}

impl Verdicts {
    /// Sorts the first songs of `coming` by what the services said of them. A file or an
    /// internet radio station is no song of a provider's and is left out.
    pub fn sift<'a>(&self, coming: impl Iterator<Item = Coming<'a>>) -> Sifted {
        let mut sifted = Sifted::default();
        for (owner, uid, track) in coming.take(LOOKAHEAD) {
            let Some(id) = track.id.as_ref().filter(|id| id.provider().is_some()) else {
                continue;
            };
            let key = Asked::of(owner, track, id);
            match self.0.get(&key) {
                Some(true) => sifted.known.push(uid.to_owned()),
                Some(false) => {}
                None => sifted.ask(key, track),
            }
        }
        sifted
    }

    /// Takes in the answer to `question`, of which `made_by_ai` are the marked ones.
    pub fn settle(&mut self, question: Question, made_by_ai: &[TrackId]) {
        for key in question.asked {
            let marked = made_by_ai.contains(&key.id);
            self.0.insert(key, marked);
        }
    }

    /// Drops what is known about the songs of the account `owner`.
    pub fn forget(&mut self, owner: &str) {
        self.0.retain(|key, _| key.owner != owner);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Sifted {
    fn ask(&mut self, key: Asked, track: &Track) {
        let at = self
            .unknown
            .iter()
            .position(|question| question.owner == key.owner);
        let question = match at {
            Some(at) => &mut self.unknown[at],
            None => {
                self.unknown.push(Question {
                    owner: key.owner.clone(),
                    tracks: Vec::new(),
                    asked: HashSet::new(),
                });
                self.unknown.last_mut().expect("it was just pushed")
            }
        };
        if question.asked.insert(key) {
            question.tracks.push(track.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use music::{Track, TrackId};

    use super::Verdicts;

    #[test]
    fn an_answer_counts_only_for_the_account_that_gave_it() {
        let song = Track {
            id: Some(TrackId::from("1")),
            ..Default::default()
        };
        let coming = [
            ("one", "first", &song),
            ("two", "second", &song),
            ("one", "again", &song),
        ];
        let mut verdicts = Verdicts::default();
        let mut asked = verdicts.sift(coming.into_iter()).unknown;
        assert_eq!(asked.len(), 2);
        assert_eq!(asked[0].tracks.len(), 1);

        verdicts.settle(asked.remove(0), &[TrackId::from("1")]);
        let sifted = verdicts.sift(coming.into_iter());
        assert_eq!(sifted.known, ["first", "again"]);
        assert_eq!(sifted.unknown[0].owner, "two");

        verdicts.forget("one");
        assert!(verdicts.sift(coming.into_iter()).known.is_empty());
    }
}
