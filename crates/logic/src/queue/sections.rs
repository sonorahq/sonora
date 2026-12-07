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
    use super::*;

    #[test]
    fn hiding_songs_drops_their_empty_heading() {
        let sections = QueueSections::new(1, true, [QueueKind::Queued, QueueKind::Context])
            .without(|position| {
                matches!(
                    position,
                    QueuePosition::Past(0) | QueuePosition::Upcoming(0)
                )
            });
        let slots: Vec<_> = (0..sections.len())
            .filter_map(|at| sections.slot(at))
            .collect();
        assert_eq!(
            slots,
            [
                QueueSlot::Header("queue-now-playing"),
                QueueSlot::Track(QueuePosition::Current),
                QueueSlot::Header(QueueKind::Context.heading()),
                QueueSlot::Track(QueuePosition::Upcoming(1)),
            ]
        );
        assert_eq!(sections.current_index(), Some(1));
    }
}
