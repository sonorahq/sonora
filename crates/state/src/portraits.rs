use std::collections::HashMap;

use gpui::{Context, Entity, Task};

use music::ItemId;

use crate::{Io, Session, SessionEvent, Shelf, join};

/// How many artists' pictures are remembered, misses included. Past this an artist that comes
/// round again is only asked for again.
const KEPT_PORTRAITS: usize = 128;

/// Artist pictures by artist id, asked of the provider once and shared by whoever draws them.
/// It notifies when an answer arrives and forgets everything on sign-out.
pub struct Portraits {
    session: Entity<Session>,
    io: Io,
    /// The picture of each artist asked about, `None` for one the provider has none for.
    known: HashMap<ItemId, Option<String>>,
    /// The lookups still running, by artist id.
    asked: HashMap<ItemId, Task<()>>,
}

impl Portraits {
    pub fn new(session: Entity<Session>, io: Io, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| {
            if let SessionEvent::SignedOut = event {
                this.known.clear();
                this.asked.clear();
                cx.notify();
            }
        })
        .detach();

        Self {
            session,
            io,
            known: HashMap::new(),
            asked: HashMap::new(),
        }
    }

    /// What is known of artist `id`'s picture: `None` before it has been asked for or while the
    /// question runs, `Some(None)` when the artist has none.
    pub fn get(&self, id: &ItemId) -> Option<Option<&str>> {
        self.known.get(id).map(Option::as_deref)
    }

    /// Asks the provider for artist `id`'s picture unless it is known or already asked for, and
    /// notifies once the answer is in.
    pub fn want(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if self.known.contains_key(id) || self.asked.contains_key(id) {
            return;
        }
        let Some(client) = self.session.read(cx).client_of(Shelf::of(id)) else {
            return;
        };

        let io = self.io.clone();
        let wanted = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let asked = vec![wanted.to_string()];
            let found = join(io.spawn(async move { client.artist_images(asked).await })).await;

            this.update(cx, |this, cx| {
                this.asked.remove(&wanted);
                let picture = match found {
                    Ok(mut found) => found.remove(wanted.as_str()).filter(|url| !url.is_empty()),
                    Err(error) => {
                        log::warn!("portraits: cannot load {wanted}: {error:#}");
                        None
                    }
                };
                if this.known.len() >= KEPT_PORTRAITS {
                    let evicted = this.known.keys().next().cloned();
                    if let Some(evicted) = evicted {
                        this.known.remove(&evicted);
                    }
                }
                this.known.insert(wanted, picture);
                cx.notify();
            })
            .ok();
        });
        self.asked.insert(id.clone(), task);
    }
}
