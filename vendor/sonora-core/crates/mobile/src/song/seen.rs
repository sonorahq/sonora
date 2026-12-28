//! What the song pages opened last read beside the catalog, so one that is opened again has it
//! from its first frame.

use std::sync::Arc;

use logic::tally::Tally;
use music::{Engagement, TrackId};
use tokio::runtime::Handle;

use super::{SongAudience, SongNotes};
use crate::comments::SongComments;
use crate::opened::{Read, Recent};
use crate::pages::Pages;
use crate::reposts::Reposts;
use crate::session::{Accounts, Signed};

/// The parts of one page that are read so far.
#[derive(Clone, Default)]
pub(super) struct Parts {
    pub notes: Option<SongNotes>,
    pub audience: Option<SongAudience>,
    pub similar: Option<Arc<Vec<music::Track>>>,
    /// How loud the song is along its length, or nothing inside when its service drew no waveform.
    pub levels: Option<Option<Arc<Vec<f32>>>>,
}

#[derive(Default)]
pub(crate) struct Songs {
    parts: Recent<Read<Parts>>,
    comments: Recent<Read<Arc<SongComments>>>,
    pub(crate) reposts: Reposts,
}

impl Songs {
    pub fn forget(&self, slug: &str) {
        self.parts.forget(slug);
        self.comments.forget(slug);
        self.reposts.forget(slug);
    }

    /// What `signed` read of the page of the song `id`.
    pub(super) fn parts(&self, slug: &str, signed: &Arc<Signed>, id: &str) -> Parts {
        self.parts
            .look(slug, id, |read| {
                read.stands(signed).then(|| read.value.clone())
            })
            .flatten()
            .unwrap_or_default()
    }

    /// Keeps something more that `signed` read of the page of the song `id`.
    pub(super) fn learn(
        &self,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
        learn: impl FnOnce(&mut Parts),
    ) {
        self.parts.change(slug, id, |read| {
            let mut read = read
                .filter(|read| read.stands(signed))
                .unwrap_or_else(|| Read::new(signed, Parts::default()));
            learn(&mut read.value);
            read
        });
    }

    /// The comments on the song `id`, the same ones for as long as `signed` lasts.
    pub(super) fn discussed(
        &self,
        runtime: &Handle,
        accounts: &Arc<Accounts>,
        slug: &str,
        signed: &Arc<Signed>,
        id: &str,
    ) -> Arc<SongComments> {
        let counts = self.parts(slug, signed, id).notes.map(|notes| notes.counts);
        let mut shared = None;
        self.comments.change(slug, id, |read| {
            let read = read.filter(|read| read.stands(signed)).unwrap_or_else(|| {
                let made = SongComments::new(runtime, accounts, slug, signed, id);
                if let Some(counts) = counts {
                    made.counted(&Engagement {
                        comments: counts.comments,
                        closed: counts.comments_closed,
                        ..Engagement::default()
                    });
                }
                Read::new(signed, Arc::new(made))
            });
            shared = Some(read.value.clone());
            read
        });
        shared.expect("the change always hands one over")
    }

    /// Tells the comments on the song `id` what the service counted.
    pub(super) fn counted(&self, slug: &str, id: &str, engagement: &Engagement) {
        self.comments
            .look(slug, id, |read| read.value.counted(engagement));
    }
}

/// What a service counted for the song `id`, together with whether the listener likes and reposted
/// it now, which its counts take in.
pub(super) async fn tallied(
    pages: &Pages,
    slug: &str,
    signed: &Arc<Signed>,
    id: &str,
    engagement: Engagement,
) -> Tally {
    let liked = async {
        if engagement.likes.is_none() {
            return false;
        }
        let songs = pages.library.likes(slug, Some(signed), false).await;
        let own = TrackId::from(id);
        songs.is_ok_and(|songs| songs.iter().any(|song| song.id.as_ref() == Some(&own)))
    };
    let reposted = async {
        engagement.reposts?;
        let read = pages.songs.reposts.read(slug, signed, id).await;
        read.inspect_err(|error| log::warn!("song: cannot read the reposts: {error:#}"))
            .ok()
    };
    let (liked, reposted) = futures::join!(liked, reposted);
    Tally {
        engagement,
        liked,
        reposted,
    }
}
