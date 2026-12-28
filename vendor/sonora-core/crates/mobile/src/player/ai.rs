//! Leaves songs made by AI out of the queue while the listener asks for that. The song that plays
//! stays, so one started on purpose plays to its end. The rules are `logic::ai`'s, and this file asks
//! the accounts.

use logic::ai::{Question, Verdicts, ask};
use music::features::AiMarks;

use super::*;
use crate::session::Signed;

/// What the services said about the songs of the queue.
#[derive(Default)]
pub(super) struct Sifter {
    verdicts: Verdicts,
    asking: bool,
    /// The queue as it was last looked through, so that only a change is looked at again.
    seen: Option<u64>,
}

/// The marks of a signed-in service, while songs made by AI are to be left out.
pub(crate) fn marks(accounts: &Accounts, signed: &Signed) -> Option<Arc<dyn AiMarks>> {
    accounts
        .settings
        .blocks_ai()
        .then(|| signed.features.get::<dyn AiMarks>())
        .flatten()
}

impl Deck {
    /// Takes the coming songs known to be made by AI out of the queue and asks about the ones
    /// nobody has answered for. One request is out at a time.
    pub(super) fn sift(&mut self) {
        if !self.accounts.settings.blocks_ai() {
            self.sifter.seen = None;
            return;
        }
        if self.sifter.seen == Some(self.order.revision()) {
            return;
        }
        let coming = self.order.upcoming_uids().zip(self.order.upcoming());
        let sifted = self
            .sifter
            .verdicts
            .sift(coming.map(|(uid, track)| (self.owner(uid), uid, track)));
        if !sifted.known.is_empty() {
            log::info!(
                "player: taking {} songs made by ai out of the queue",
                sifted.known.len()
            );
            self.order.leave_out(&sifted.known);
            self.check_line();
        }
        self.sifter.seen = Some(self.order.revision());
        if self.sifter.asking {
            return;
        }
        let service = sifted.unknown.into_iter().find_map(|question| {
            let signed = self.accounts.signed(&question.owner).ok()?;
            Some((question, marks(&self.accounts, &signed)?))
        });
        let Some((question, marks)) = service else {
            return;
        };
        self.sifter.asking = true;
        let commands = self.commands.clone();
        tokio::spawn(async move {
            let made = caught(ask(&*marks, &question.tracks)).await;
            let made = made
                .inspect_err(|error| log::warn!("player: no word on songs made by ai: {error:#}"))
                .ok();
            commands.send(Command::Sifted(question, made)).ok();
        });
    }

    /// Takes the answer to `question`. After one that failed the next change of the queue asks again.
    pub(super) fn sifted(&mut self, question: Question, made: Option<Vec<TrackId>>) {
        self.sifter.asking = false;
        let Some(made) = made else { return };
        self.sifter.verdicts.settle(question, &made);
        self.sifter.seen = None;
    }

    /// Drops the answers about the songs of an account that signed out.
    pub(super) fn unsift(&mut self, slug: &str) {
        self.sifter.verdicts.forget(slug);
    }

    /// Looks through the queue again, as an account that was away can answer now.
    pub(super) fn sift_again(&mut self) {
        self.sifter.seen = None;
    }
}
