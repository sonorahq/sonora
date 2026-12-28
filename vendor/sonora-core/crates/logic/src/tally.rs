//! How listeners took to a song, with the listener's own like and repost taken in as they change.

use music::Engagement;

/// The provider's counts for a song, with whether the listener had liked and reposted it when it
/// was counted, which the counts take in then. Whether they had reposted it is unknown until
/// every repost is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub engagement: Engagement,
    pub liked: bool,
    pub reposted: Option<bool>,
}

impl Tally {
    /// How many listeners like the song while the listener does or does not, as `liking` says.
    pub fn likes(&self, liking: bool) -> Option<u64> {
        self.engagement
            .likes
            .map(|likes| moved(likes, self.liked, liking))
    }

    /// How many listeners reposted the song while the listener has or has not, as `reposting`
    /// says. Until every repost is read the count stands as the provider gave it.
    pub fn reposts(&self, reposting: bool) -> Option<u64> {
        let reposted = self.reposted.unwrap_or(reposting);
        self.engagement
            .reposts
            .map(|reposts| moved(reposts, reposted, reposting))
    }
}

/// `count`, which was taken while the listener's own vote was `then`, as it is with `now`.
fn moved(count: u64, then: bool, now: bool) -> u64 {
    match (then, now) {
        (false, true) => count + 1,
        (true, false) => count.saturating_sub(1),
        _ => count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listeners_own_vote_moves_the_count_it_was_taken_with() {
        let tally = Tally {
            engagement: Engagement {
                likes: Some(10),
                reposts: Some(4),
                ..Engagement::default()
            },
            liked: true,
            reposted: None,
        };
        assert_eq!((tally.likes(true), tally.likes(false)), (Some(10), Some(9)));
        // nobody knows yet whether the four include the listener's own
        assert_eq!(
            (tally.reposts(true), tally.reposts(false)),
            (Some(4), Some(4))
        );
        let read = Tally {
            reposted: Some(false),
            ..tally
        };
        assert_eq!(read.reposts(true), Some(5));
    }
}
