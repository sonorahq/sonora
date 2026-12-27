//! How the arrow keys walk the results: up and down through the rows of a list and from one part
//! of the page to the next, left and right along a shelf or from one column of a list to another.

use state::Kind;

use crate::shared::picks::ROWS;

/// A part of the results page, in the order they stand under one another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Part {
    Best,
    Songs,
    /// The listener's radio stations and the ones of the provider.
    Stations,
    Artists,
    Albums,
    Playlists,
}

impl Part {
    pub(super) const ALL: [Self; 6] = [
        Self::Best,
        Self::Songs,
        Self::Stations,
        Self::Artists,
        Self::Albums,
        Self::Playlists,
    ];

    pub(super) fn of(kind: Kind) -> Self {
        match kind {
            Kind::Song => Self::Songs,
            Kind::Radio | Kind::Station => Self::Stations,
            Kind::Artist | Kind::Account => Self::Artists,
            Kind::Album => Self::Albums,
            Kind::Playlist => Self::Playlists,
        }
    }

    /// How many of its hits stand under one another before the next column begins.
    pub(super) fn deep(self) -> usize {
        match self {
            Self::Songs | Self::Stations => ROWS,
            Self::Best | Self::Artists | Self::Albums | Self::Playlists => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// Where the keyboard stands in the results. Each part remembers the hit it was left on, so going
/// back to a shelf lands where it was scrolled to.
#[derive(Default)]
pub(super) struct Walk {
    at: Option<(Part, usize)>,
    left: [usize; Part::ALL.len()],
}

impl Walk {
    /// The part and the hit in it the keyboard stands on.
    pub(super) fn at(&self) -> Option<(Part, usize)> {
        self.at
    }

    /// The hit of `part` the keyboard stands on.
    pub(super) fn within(&self, part: Part) -> Option<usize> {
        self.at.filter(|(at, _)| *at == part).map(|(_, hit)| hit)
    }

    /// Takes the keyboard off the results and forgets where each part was left. Answers whether
    /// it stood on any.
    pub(super) fn leave(&mut self) -> bool {
        std::mem::take(self).at.is_some()
    }

    /// Stands on `hit` of `part`.
    pub(super) fn stand(&mut self, part: Part, hit: usize) {
        self.left[part as usize] = hit;
        self.at = Some((part, hit));
    }

    /// Goes one step `way` through `parts`, the parts on the page from the top with how many hits
    /// each holds, none of them empty. Up from the first part leaves the results, and a step with
    /// nowhere to go stays. Answers whether anything changed.
    pub(super) fn step(&mut self, way: Way, parts: &[(Part, usize)]) -> bool {
        let Some((part, hit)) = self.at else {
            return match (way, parts.first()) {
                (Way::Down, Some((first, count))) => {
                    self.enter(*first, *count, false);
                    true
                }
                _ => false,
            };
        };
        let Some(place) = parts.iter().position(|(on, _)| *on == part) else {
            return self.leave();
        };
        let (count, deep) = (parts[place].1, part.deep());
        let next = match way {
            Way::Down if (hit + 1) % deep != 0 && hit + 1 < count => hit + 1,
            Way::Up if hit % deep != 0 => hit - 1,
            Way::Left if hit >= deep => hit - deep,
            Way::Right if (hit / deep + 1) * deep < count => (hit + deep).min(count - 1),
            Way::Left | Way::Right => return false,
            Way::Down => {
                let Some((next, count)) = parts.get(place + 1) else {
                    return false;
                };
                self.enter(*next, *count, false);
                return true;
            }
            Way::Up => {
                match place.checked_sub(1).map(|above| parts[above]) {
                    Some((above, count)) => self.enter(above, count, true),
                    None => self.at = None,
                }
                return true;
            }
        };
        self.stand(part, next);
        true
    }

    /// Goes into `part` in the column it was left on, at its foot when coming from below.
    fn enter(&mut self, part: Part, count: usize, below: bool) {
        let deep = part.deep();
        let column = self.left[part as usize].min(count - 1) / deep * deep;
        let hit = match below {
            true => (column + deep).min(count) - 1,
            false => column,
        };
        self.stand(part, hit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: [(Part, usize); 4] = [
        (Part::Best, 1),
        (Part::Songs, 12),
        (Part::Artists, 3),
        (Part::Albums, 8),
    ];

    /// Where the keyboard stands after `ways`, starting in the field.
    fn walked(ways: &[Way]) -> Option<(Part, usize)> {
        let mut walk = Walk::default();
        for way in ways {
            walk.step(*way, &PAGE);
        }
        walk.at()
    }

    #[test]
    fn down_goes_through_a_column_and_on_to_the_next_part() {
        use Way::Down;
        assert_eq!(walked(&[Down]), Some((Part::Best, 0)));
        assert_eq!(walked(&[Down; 6]), Some((Part::Songs, 4)));
        assert_eq!(walked(&[Down; 7]), Some((Part::Artists, 0)));
        assert_eq!(walked(&[Down; 20]), Some((Part::Albums, 0)));
    }

    #[test]
    fn right_goes_a_column_on_and_stops_at_the_last_hit() {
        use Way::{Down, Left, Right};
        assert_eq!(walked(&[Down, Down, Right]), Some((Part::Songs, 5)));
        // the third column holds two songs
        let deep = [Down, Down, Down, Down, Down, Right, Right];
        assert_eq!(walked(&deep), Some((Part::Songs, 11)));
        assert_eq!(walked(&[Down, Down, Left]), Some((Part::Songs, 0)));
    }

    #[test]
    fn up_enters_a_list_at_the_foot_of_the_column_it_was_left_on() {
        use Way::{Down, Right, Up};
        let mut walk = Walk::default();
        for way in [Down, Down, Right, Right, Down, Down] {
            walk.step(way, &PAGE);
        }
        assert_eq!(walk.at(), Some((Part::Artists, 0)));
        walk.step(Up, &PAGE);
        assert_eq!(walk.at(), Some((Part::Songs, 11)));
    }

    #[test]
    fn up_from_the_first_part_leaves_the_results() {
        assert_eq!(walked(&[Way::Down, Way::Up]), None);
        assert_eq!(walked(&[Way::Up]), None);
    }
}
