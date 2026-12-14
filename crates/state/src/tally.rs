use gpui::App;
use music::{Engagement, TrackId};

use crate::{Reposts, Sonora};

/// How listeners took to a song, with whether the listener had liked and reposted it when it
/// was counted, which the counts take in then. Whether they had reposted it is unknown until
/// every repost is read.
#[derive(Clone, Debug)]
pub struct Tally {
    pub(crate) engagement: Engagement,
    liked: bool,
    reposted: Option<bool>,
}

impl Tally {
    /// The provider's counts for `track`, taken against the listener's like and repost as they
    /// stand now.
    pub(crate) fn new(engagement: Engagement, track: &TrackId, cx: &App) -> Self {
        let sonora = Sonora::global(cx);
        let reposts = sonora.reposts.read(cx);
        Self {
            engagement,
            liked: sonora.library.read(cx).saved(track),
            reposted: reposts.loaded().then(|| reposts.reposted(track)),
        }
    }

    /// How many listeners liked `track`, the listener's own like taken in as it stands now.
    pub fn likes(&self, track: &TrackId, cx: &App) -> Option<u64> {
        let likes = self.engagement.likes?;
        let liking = Sonora::global(cx).library.read(cx).saved(track);
        Some(match (self.liked, liking) {
            (false, true) => likes + 1,
            (true, false) => likes.saturating_sub(1),
            _ => likes,
        })
    }

    /// How many listeners reposted `track`, the listener's own repost taken in as it stands now.
    pub fn reposts(&self, track: &TrackId, cx: &App) -> Option<u64> {
        let reposts = self.engagement.reposts?;
        let reposting = Sonora::global(cx).reposts.read(cx).reposted(track);
        // until every repost is read, the count stands as the provider gave it
        Some(match (self.reposted, reposting) {
            (Some(false), true) => reposts + 1,
            (Some(true), false) => reposts.saturating_sub(1),
            _ => reposts,
        })
    }

    /// How many comments the song has, replies included.
    pub fn comments(&self) -> Option<u64> {
        self.engagement.comments
    }

    /// Learns whether the listener had reposted `track`, for counts taken before every repost
    /// was read. True when it learned that now.
    pub(crate) fn learn_reposts(&mut self, track: &TrackId, reposts: &Reposts) -> bool {
        if self.reposted.is_some() || !reposts.loaded() {
            return false;
        }
        self.reposted = Some(reposts.reposted(track));
        true
    }
}
