use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Empty, Entity, Render, StyleRefinement, Window};

use crate::artwork::{Missing, artwork_departures, prefetch};
use crate::fed::Fed as _;

type Build = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// The rows near the view of a list, laid out without being drawn so their covers load before they
/// scroll in. It is a view of its own, so a cover that lands draws no row on screen again. The list
/// draws it in every frame that has rows near, since a cover refused for want of a load slot is
/// only asked for again there.
pub(crate) struct Unseen {
    reach: Reach,
    build: Build,
    /// The covers each row laid out so far still waits for.
    laid: HashMap<usize, Missing>,
    turn: usize,
    departures: u64,
}

/// The rows of a list that are drawn or close to it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Reach {
    pub(crate) near: Range<usize>,
    /// The near rows the list draws itself.
    pub(crate) drawn: Range<usize>,
    /// The near rows laid out in the same frame. The others take turns, one a frame, since a row
    /// of cards costs as much to build unseen as on screen.
    pub(crate) at_once: Range<usize>,
}

impl Unseen {
    pub(crate) fn new() -> Self {
        Self {
            reach: Reach::default(),
            build: Rc::new(|_, _, _| Empty.into_any_element()),
            laid: HashMap::new(),
            turn: 0,
            departures: 0,
        }
    }

    /// The view laying out the rows of `reach` that `build` makes, each once and after that only
    /// for the covers it misses. `changed` has every row laid out again, as covers leaving the
    /// cache do.
    pub(crate) fn element(
        this: &Entity<Self>,
        reach: Reach,
        changed: bool,
        build: Build,
        cx: &mut App,
    ) -> AnyElement {
        let waits = this.update(cx, |this, _| {
            let departures = artwork_departures();
            if changed || this.departures != departures {
                this.departures = departures;
                this.laid.clear();
            }
            this.laid.retain(|row, _| reach.near.contains(row));
            this.reach = reach;
            this.build = build;
            this.waiting().next().is_some()
        });
        this.clone()
            .compared(StyleRefinement::default().absolute().size_0(), waits)
            .movable()
            .into_any_element()
    }

    /// The rows not laid out yet or missing a cover.
    fn waiting(&self) -> impl Iterator<Item = usize> {
        let Reach { near, drawn, .. } = &self.reach;
        near.clone()
            .filter(|row| !drawn.contains(row))
            .filter(|row| self.laid.get(row).is_none_or(|missing| !missing.is_empty()))
    }

    fn lay(&mut self, row: usize, window: &mut Window, cx: &mut App) {
        match self.laid.entry(row) {
            Entry::Occupied(mut laid) => laid.get_mut().ask_again(window, cx),
            Entry::Vacant(laid) => {
                laid.insert(prefetch((self.build)(row, window, cx), window, cx));
            }
        }
    }
}

impl Render for Unseen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (at_once, in_turn): (Vec<usize>, Vec<usize>) = self
            .waiting()
            .partition(|row| self.reach.at_once.contains(row));
        for row in at_once {
            self.lay(row, window, cx);
        }
        if !in_turn.is_empty() {
            let row = in_turn[self.turn % in_turn.len()];
            self.turn = self.turn.wrapping_add(1);
            self.lay(row, window, cx);
        }
        Empty
    }
}
