//! What the phone says about its connection.

use tokio::sync::watch;

/// The connection as the phone last described it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    /// Whether there is any way out. One that leads nowhere still counts.
    pub reachable: bool,
    /// Whether it is paid for by the byte, as mobile data and a hotspot are.
    pub metered: bool,
}

pub(crate) struct Network {
    link: watch::Sender<Link>,
}

impl Network {
    /// Assumes an unmetered connection until the phone says otherwise.
    pub fn new() -> Self {
        Self {
            link: watch::Sender::new(Link {
                reachable: true,
                metered: false,
            }),
        }
    }

    pub fn reachable(&self) -> bool {
        self.link.borrow().reachable
    }

    pub fn link(&self) -> Link {
        *self.link.borrow()
    }

    pub fn watch(&self) -> watch::Receiver<Link> {
        self.link.subscribe()
    }

    /// Says whether a way out is there again after there was none.
    pub fn tell(&self, link: Link) -> bool {
        let mut back = false;
        self.link.send_if_modified(|held| {
            let changed = *held != link;
            back = link.reachable && !held.reachable;
            *held = link;
            changed
        });
        back
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_way_out_after_none_counts_as_back() {
        let network = Network::new();
        let link = |reachable, metered| Link { reachable, metered };
        assert!(!network.tell(link(true, true)));
        assert!(!network.tell(link(false, false)));
        assert!(!network.tell(link(false, true)));
        assert!(network.tell(link(true, false)));
        assert!(!network.tell(link(true, true)));
    }
}
