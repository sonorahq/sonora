//! How a play order is addressed and laid out for display.

use std::sync::Arc;

use super::QueueKind;

/// A song's position in play order, also used to address local queue actions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueuePosition {
    Past(usize),
    Current,
    Upcoming(usize),
}

impl QueuePosition {
    pub fn upcoming(self) -> Option<usize> {
        match self {
            Self::Upcoming(index) => Some(index),
            _ => None,
        }
    }
}

/// A section heading or song in the queue's display order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum QueueSlot {
    Header(&'static str),
    Track(QueuePosition),
}

/// The display rows, with a heading wherever upcoming provenance changes.
#[derive(Clone)]
pub struct QueueSections {
    pub past: usize,
    pub current: bool,
    pub upcoming: usize,
    slots: Arc<[QueueSlot]>,
    kinds: Arc<[QueueKind]>,
}

impl QueueSections {
    pub fn new(past: usize, current: bool, kinds: impl IntoIterator<Item = QueueKind>) -> Self {
        let kinds: Vec<_> = kinds.into_iter().collect();
        let mut slots = Vec::new();
        if past > 0 {
            slots.push(QueueSlot::Header("queue-history"));
            slots.extend((0..past).map(|at| QueueSlot::Track(QueuePosition::Past(at))));
        }
        if current {
            slots.push(QueueSlot::Header("queue-now-playing"));
            slots.push(QueueSlot::Track(QueuePosition::Current));
        }
        let mut previous = None;
        for (at, kind) in kinds.iter().enumerate() {
            if previous != Some(*kind) {
                slots.push(QueueSlot::Header(kind.heading()));
                previous = Some(*kind);
            }
            slots.push(QueueSlot::Track(QueuePosition::Upcoming(at)));
        }
        Self {
            past,
            current,
            upcoming: kinds.len(),
            slots: slots.into(),
            kinds: kinds.into(),
        }
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn current_index(&self) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| *slot == QueueSlot::Track(QueuePosition::Current))
    }

    /// These sections without the songs `hidden` picks out, and without any heading left over
    /// them with none. The counts still cover every song, so positions keep addressing the order.
    pub fn without(&self, hidden: impl Fn(QueuePosition) -> bool) -> Self {
        let mut slots = Vec::with_capacity(self.slots.len());
        let mut heading = None;
        for slot in self.slots.iter().copied() {
            match slot {
                QueueSlot::Header(_) => heading = Some(slot),
                QueueSlot::Track(position) if hidden(position) => {}
                QueueSlot::Track(_) => {
                    slots.extend(heading.take());
                    slots.push(slot);
                }
            }
        }
        Self {
            slots: slots.into(),
            ..self.clone()
        }
    }

    pub fn slot(&self, index: usize) -> Option<QueueSlot> {
        self.slots.get(index).copied()
    }

    pub fn kind(&self, position: QueuePosition) -> Option<QueueKind> {
        let QueuePosition::Upcoming(index) = position else {
            return None;
        };
        self.kinds.get(index).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::{QueueKind, QueuePosition, QueueSections as Sections, QueueSlot as Slot};

    fn slots(sections: Sections) -> Vec<Slot> {
        (0..sections.len())
            .filter_map(|i| sections.slot(i))
            .collect()
    }

    #[test]
    fn lays_out_every_section() {
        let sections = Sections::new(
            2,
            true,
            [
                QueueKind::Context,
                QueueKind::Queued,
                QueueKind::Context,
                QueueKind::Suggested,
            ],
        );

        assert_eq!(sections.current_index(), Some(4));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0)),
                Slot::Track(QueuePosition::Past(1)),
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
                Slot::Header("queue-next-in-queue"),
                Slot::Track(QueuePosition::Upcoming(1)),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(2)),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(3)),
            ]
        );
    }

    #[test]
    fn suggests_similar_tracks_without_anything_up_next() {
        let sections = Sections::new(0, true, [QueueKind::Suggested]);

        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-similar"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn drops_headers_for_empty_sections() {
        let sections = Sections::new(0, true, [QueueKind::Context]);

        assert_eq!(sections.current_index(), Some(1));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(0)),
            ]
        );
    }

    #[test]
    fn lays_out_history_without_a_current_track() {
        let sections = Sections::new(1, false, []);

        assert_eq!(sections.current_index(), None);
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-history"),
                Slot::Track(QueuePosition::Past(0))
            ]
        );
    }

    #[test]
    fn an_empty_queue_has_no_rows() {
        let sections = Sections::new(0, false, []);

        assert_eq!(sections.len(), 0);
        assert_eq!(sections.current_index(), None);
    }

    #[test]
    fn hiding_songs_drops_their_empty_heading() {
        let sections =
            Sections::new(1, true, [QueueKind::Queued, QueueKind::Context]).without(|position| {
                matches!(
                    position,
                    QueuePosition::Past(0) | QueuePosition::Upcoming(0)
                )
            });

        assert_eq!(sections.current_index(), Some(1));
        assert_eq!(
            slots(sections),
            [
                Slot::Header("queue-now-playing"),
                Slot::Track(QueuePosition::Current),
                Slot::Header("queue-up-next"),
                Slot::Track(QueuePosition::Upcoming(1)),
            ]
        );
    }
}
