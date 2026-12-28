//! What keeps the queue going: radios, the provider's stations and the similar songs of autoplay.
//!
//! The rules are those of `logic::queue::Order`. This file carries its requests to the account they
//! are for and brings the answers back.

use logic::queue::{Fetched, Landing, Onward, Request, Want};
use logic::station::Station;

use super::*;

/// A radio about to play. `opener` starts at once and the rest follows.
pub(crate) struct Tuned {
    pub slug: String,
    pub origin: Origin,
    pub opener: Vec<music::Track>,
    /// What the queue goes on from, or nothing for a radio that ends with `opener`.
    pub station: Option<Station<Origin>>,
}

impl Deck {
    /// Replaces the queue with a radio. A song whose provider has no radio plays on its own.
    pub(super) fn tune_in(&mut self, tuned: Tuned) {
        let Tuned {
            slug,
            origin,
            opener,
            station,
        } = tuned;
        if !opener.first().is_some_and(|track| track.playable) {
            return self.listener.problem(Problem::Unavailable);
        }
        self.play(slug, opener, 0, Some(origin));
        if let Some(station) = station {
            self.order.follow(station);
        }
    }

    /// Asks for what the queue needs to go on. An account that is away is asked once it is back.
    pub(super) fn refill(&mut self) {
        while let Some(want) = self.order.wants() {
            let slug = match want {
                Want::Station(_) | Want::Recommendations(_) => self.slug.clone(),
                Want::Similar(_) => self.playing_slug(),
            };
            let Some(slug) = slug else { return };
            let Ok(signed) = self.accounts.signed(&slug) else {
                return;
            };
            let Some(request) = self.order.ask(&signed.features) else {
                continue;
            };
            let commands = self.commands.clone();
            let skip_ai = self.accounts.settings.blocks_ai();
            tokio::spawn(async move {
                let answer = caught(request.fetch(&*signed.api, &signed.features, skip_ai)).await;
                commands.send(Command::Refilled(slug, request, answer)).ok();
            });
        }
    }

    /// Takes the answer of the account `slug` to a request for more songs. What comes after its
    /// sign-out counts as none.
    pub(super) fn refilled(
        &mut self,
        slug: String,
        request: Request<Origin>,
        answer: anyhow::Result<Fetched>,
    ) {
        // The queue was dropped since, and an answer must not make this account its owner.
        if self.slug.is_none() {
            return;
        }
        let answer = match self.accounts.has(&slug) {
            true => answer,
            false => Err(anyhow::anyhow!("the account signed out")),
        };
        if let Landing::NoRadio(origin) = self.add(slug, |order| order.land(request, answer)) {
            self.listener
                .problem(Problem::NoRadio { name: origin.name });
        }
        self.check_line();
    }

    /// Goes on after the queue ran out, once it has something again or nothing more comes.
    pub(super) fn carry_on(&mut self) {
        match self.with_order(|order, reach| order.go_on(|uid, track| reach.plays(uid, track))) {
            Some(Onward::Play(track)) if self.wants_play => self.load(&track, Start::Segue),
            Some(Onward::Play(track)) => self.hold(&track),
            Some(Onward::End) => self.finish(),
            None => {}
        }
    }
}
