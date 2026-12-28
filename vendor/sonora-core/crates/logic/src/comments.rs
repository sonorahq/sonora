//! The comments on one song as its listings bring them: replies go under the comment they answer,
//! the ones left at a moment of the song are kept in the song's order, and the listener's own
//! changes land where they belong.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use music::{Comment, Engagement};

/// How long a comment stays up once playback has passed it.
const LINGER: Duration = Duration::from_secs(5);
/// How long a comment that is up keeps its place before a later one may take it.
const HOLD: Duration = Duration::from_secs(2);

/// The comments on one song as far as they are read.
#[derive(Clone, Debug, Default)]
pub struct Discussion {
    /// The ones that answer none, in the order the provider ranks them.
    comments: Vec<Comment>,
    /// The replies by the comment they answer, oldest first.
    replies: HashMap<String, Vec<Comment>>,
    /// Those of `comments` left at a moment of the song, in the song's order.
    timed: Vec<Comment>,
    /// The ones the provider's own player pins along the song, where it lists them apart.
    pinned: Option<Vec<Comment>>,
    /// How many comments the song has in all, replies included, once its provider counted them.
    count: Option<u64>,
    /// Whether whoever uploaded the song turned its comments off.
    closed: bool,
}

/// While which stretch of the song a comment is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    /// The place of the comment in the list the turns were worked out from.
    pub comment: usize,
    pub from: Duration,
    pub until: Duration,
}

impl Discussion {
    /// Every comment read so far that answers none, in the order the provider ranks them.
    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    /// The replies to `comment` read so far, oldest first.
    pub fn replies(&self, comment: &str) -> &[Comment] {
        self.replies.get(comment).map_or(&[], Vec::as_slice)
    }

    /// How many replies `comment` has, as far as anyone can tell yet.
    pub fn reply_count(&self, comment: &Comment) -> usize {
        comment.reply_count.max(self.replies(&comment.id).len())
    }

    /// The comments left at a moment of the song, in the song's order: the ones the provider
    /// pins along the song where it lists them apart, else the timed ones read so far.
    pub fn timed(&self) -> &[Comment] {
        self.pinned.as_deref().unwrap_or(&self.timed)
    }

    pub fn count(&self) -> Option<u64> {
        self.count
    }

    /// Whether whoever uploaded the song turned its comments off, so nobody can leave one.
    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Takes in what the provider counted for the song.
    pub fn counted(&mut self, engagement: &Engagement) {
        self.count = engagement.comments;
        self.closed = engagement.closed;
    }

    /// Adds a page of the listing: a reply to its thread, any other comment to the list, and the
    /// timed ones among those to the song's order as well. A listing that grew while it was read
    /// repeats some of its comments on the next page, and those are left out.
    pub fn admit(&mut self, page: Vec<Comment>) {
        for comment in self.unknown(page) {
            match comment.parent.clone() {
                Some(parent) => self.replies.entry(parent).or_default().push(comment),
                None => {
                    if comment.at.is_some() {
                        self.timed.push(comment.clone());
                    }
                    self.comments.push(comment);
                }
            }
        }
        self.timed.sort_by_key(moment);
    }

    /// Adds a page of the replies to `comment` a provider reads apart.
    pub fn admit_replies(&mut self, comment: &str, page: Vec<Comment>) {
        let page = self.unknown(page);
        self.replies
            .entry(comment.to_owned())
            .or_default()
            .extend(page);
    }

    /// Takes in the comments the provider pins along the song.
    pub fn pin(&mut self, mut pinned: Vec<Comment>) {
        pinned.retain(|comment| comment.at.is_some());
        pinned.sort_by_key(moment);
        self.pinned = Some(pinned);
    }

    /// Drops what the listing brought, for one that is read from its start again. The counts and
    /// the pinned comments stay.
    pub fn restart(&mut self) {
        self.comments.clear();
        self.replies.clear();
        self.timed.clear();
    }

    /// Puts a comment the listener wrote where it belongs: a reply at the end of its thread, any
    /// other comment first.
    pub fn place(&mut self, comment: Comment) {
        self.count = self.count.map(|count| count + 1);
        if let Some(parent) = comment.parent.clone() {
            for parent in self.copies(&parent) {
                parent.reply_count += 1;
            }
            self.replies.entry(parent).or_default().push(comment);
            return;
        }
        if let Some(at) = comment.at {
            for timed in [Some(&mut self.timed), self.pinned.as_mut()]
                .into_iter()
                .flatten()
            {
                let spot = timed.partition_point(|held| moment(held) <= at);
                timed.insert(spot, comment.clone());
            }
        }
        self.comments.insert(0, comment);
    }

    /// Takes the comment `id` off the song: off the list with its thread or out of the thread it
    /// is in, and off the moment it was left at. One the song does not hold leaves it as it is.
    pub fn remove(&mut self, id: &str) {
        let Some(parent) = self.find(id).map(|found| found.parent.clone()) else {
            return;
        };
        self.comments.retain(|comment| comment.id != id);
        self.replies.remove(id);
        self.timed.retain(|comment| comment.id != id);
        if let Some(pinned) = self.pinned.as_mut() {
            pinned.retain(|comment| comment.id != id);
        }
        for replies in self.replies.values_mut() {
            replies.retain(|comment| comment.id != id);
        }
        // the thread it answered counts one reply fewer
        if let Some(parent) = parent {
            for parent in self.copies(&parent) {
                parent.reply_count = parent.reply_count.saturating_sub(1);
            }
        }
        self.count = self.count.map(|count| count.saturating_sub(1));
    }

    /// Likes the comment `id` or takes the like back, with its count, and answers whether that
    /// changed anything. The opposite call undoes it where the provider refuses.
    pub fn like(&mut self, id: &str, liked: bool) -> bool {
        let mut changed = false;
        for comment in self.copies(id).filter(|comment| comment.liked != liked) {
            comment.liked = liked;
            comment.likes = Some(match liked {
                true => comment.likes.unwrap_or(0) + 1,
                false => comment.likes.unwrap_or(1).saturating_sub(1),
            });
            changed = true;
        }
        changed
    }

    /// The comment `id`, among the comments, the replies or the ones pinned along the song.
    pub fn find(&self, id: &str) -> Option<&Comment> {
        self.comments
            .iter()
            .chain(self.replies.values().flatten())
            .chain(self.pinned.iter().flatten())
            .find(|comment| comment.id == id)
    }

    /// Every copy held of the comment `id`, which may stand in the list and along the song.
    fn copies(&mut self, id: &str) -> impl Iterator<Item = &mut Comment> {
        self.comments
            .iter_mut()
            .chain(self.replies.values_mut().flatten())
            .chain(&mut self.timed)
            .chain(self.pinned.iter_mut().flatten())
            .filter(move |comment| comment.id == id)
    }

    /// Those of `page` the list and the threads do not hold yet.
    fn unknown(&self, mut page: Vec<Comment>) -> Vec<Comment> {
        let mut held: HashSet<String> = self
            .comments
            .iter()
            .chain(self.replies.values().flatten())
            .map(|comment| comment.id.clone())
            .collect();
        page.retain(|comment| held.insert(comment.id.clone()));
        page
    }
}

/// What `comment` says, without the mention at its start that only names whoever wrote
/// `answered`, the comment it stands under.
pub fn said<'a>(comment: &'a Comment, answered: Option<&Comment>) -> &'a str {
    let body = comment.body.as_str();
    answered
        .and_then(|answered| answered.mention.as_deref())
        .and_then(|mention| body.strip_prefix(mention))
        .filter(|rest| rest.is_empty() || rest.starts_with([':', ' ', ',']))
        .map(|rest| rest.trim_start_matches([':', ',']).trim_start())
        .filter(|rest| !rest.is_empty())
        .unwrap_or(body)
}

/// When each of `pinned`, in the order of their moments, comes up as a song `length` long plays.
/// One comes up as playback reaches it and stays for `LINGER`. Where comments crowd, one keeps
/// its place for `HOLD` before the latest of those that came meanwhile takes it, so they can be
/// read rather than flicker by, and the others never come up.
pub fn turns(pinned: &[Comment], length: Duration) -> Vec<Turn> {
    let mut up: Vec<(usize, Duration)> = Vec::new();
    let mut waiting: Option<usize> = None;
    for (index, comment) in pinned.iter().enumerate() {
        let Some(at) = comment.at.filter(|at| *at <= length) else {
            continue;
        };
        // the one that waited took its turn before this moment came
        if let Some((_, since)) = up.last().copied()
            && since + HOLD < at
            && let Some(next) = waiting.take()
        {
            up.push((next, since + HOLD));
        }
        match up.last() {
            Some((_, since)) if at < *since + HOLD => waiting = Some(index),
            _ => {
                up.push((index, at));
                waiting = None;
            }
        }
    }
    if let (Some(next), Some((_, since))) = (waiting, up.last().copied()) {
        up.push((next, since + HOLD));
    }
    up.iter()
        .enumerate()
        .map(|(turn, (comment, from))| {
            let gone = moment(&pinned[*comment]) + LINGER;
            Turn {
                comment: *comment,
                from: *from,
                until: up.get(turn + 1).map_or(gone, |(_, next)| gone.min(*next)),
            }
        })
        .collect()
}

fn moment(comment: &Comment) -> Duration {
    comment.at.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, at: Option<u64>) -> Comment {
        Comment {
            id: id.into(),
            at: at.map(Duration::from_secs),
            ..Comment::default()
        }
    }

    fn reply(id: &str, parent: &str) -> Comment {
        Comment {
            parent: Some(parent.into()),
            ..comment(id, Some(1))
        }
    }

    fn ids(comments: &[Comment]) -> Vec<&str> {
        comments.iter().map(|comment| comment.id.as_str()).collect()
    }

    #[test]
    fn pages_thread_replies_and_keep_the_songs_order() {
        let mut held = Discussion::default();
        held.admit(vec![
            comment("late", Some(90)),
            reply("answer", "late"),
            comment("untimed", None),
        ]);
        // the listing grew by one meanwhile, so its next page starts with a comment read already
        held.admit(vec![
            comment("untimed", None),
            reply("second answer", "late"),
            comment("early", Some(3)),
        ]);
        assert_eq!(ids(held.comments()), ["late", "untimed", "early"]);
        assert_eq!(ids(held.replies("late")), ["answer", "second answer"]);
        assert_eq!(held.reply_count(&held.comments()[0]), 2);
        assert_eq!(ids(held.timed()), ["early", "late"]);

        held.pin(vec![comment("pinned", Some(8)), comment("first", Some(2))]);
        assert_eq!(ids(held.timed()), ["first", "pinned"]);
    }

    #[test]
    fn what_the_listener_writes_and_deletes_lands_where_it_belongs() {
        let mut held = Discussion::default();
        held.counted(&Engagement {
            comments: Some(2),
            ..Engagement::default()
        });
        held.admit(vec![comment("a", Some(10)), comment("b", Some(5))]);
        held.pin(vec![comment("a", Some(10)), comment("b", Some(5))]);

        held.place(comment("mine", Some(7)));
        held.place(reply("answer", "a"));
        assert_eq!(ids(held.comments()), ["mine", "a", "b"]);
        assert_eq!(ids(held.timed()), ["b", "mine", "a"]);
        assert_eq!(ids(held.replies("a")), ["answer"]);
        assert_eq!(held.count(), Some(4));

        held.remove("answer");
        held.remove("mine");
        held.remove("of another song");
        assert!(held.replies("a").is_empty());
        assert_eq!(ids(held.timed()), ["b", "a"]);
        assert_eq!(held.count(), Some(2));
    }

    #[test]
    fn a_like_reaches_every_copy_and_is_undone_whole() {
        let mut held = Discussion::default();
        held.admit(vec![comment("a", Some(1))]);
        held.pin(vec![comment("a", Some(1))]);
        assert!(held.like("a", true));
        assert!(!held.like("a", true));
        assert_eq!(held.comments()[0].likes, Some(1));
        assert!(held.timed()[0].liked);
        assert!(held.like("a", false));
        assert_eq!(held.comments()[0].likes, Some(0));
    }

    #[test]
    fn a_reply_leaves_out_whom_it_answers() {
        let answered = Comment {
            mention: Some("@ada".into()),
            ..Comment::default()
        };
        let says = |body: &str| {
            let comment = Comment {
                body: body.into(),
                ..Comment::default()
            };
            said(&comment, Some(&answered)).to_owned()
        };
        assert_eq!(says("@ada: so true"), "so true");
        assert_eq!(says("@adam so true"), "@adam so true");
        assert_eq!(says("@ada"), "@ada");
    }

    #[test]
    fn comments_that_crowd_take_turns() {
        let pinned = [
            comment("a", Some(10)),
            comment("b", Some(11)),
            comment("c", Some(13)),
            comment("past the end", Some(90)),
        ];
        let seconds: Vec<_> = turns(&pinned, Duration::from_secs(60))
            .iter()
            .map(|turn| (turn.comment, turn.from.as_secs(), turn.until.as_secs()))
            .collect();
        assert_eq!(seconds, [(0, 10, 12), (1, 12, 14), (2, 14, 18)]);
    }

    #[test]
    fn a_comment_passed_over_while_others_wait_never_comes_up() {
        let pinned = [
            comment("a", Some(10)),
            comment("b", Some(10)),
            comment("c", Some(11)),
            comment("alone", Some(30)),
        ];
        let up: Vec<_> = turns(&pinned, Duration::from_secs(60))
            .iter()
            .map(|turn| turn.comment)
            .collect();
        assert_eq!(up, [0, 2, 3]);
    }
}
