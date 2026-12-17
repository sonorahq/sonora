//! What the title bar, the sidebar and the player bar hold, slot by slot.
//!
//! Each bar has one or more [`Slot`]s, and every slot holds an ordered list of [`Item`]s. An item
//! stands in at most one slot, except the separator, which can repeat. An item in no slot waits
//! on the customize page. [`Panels`] is the whole arrangement, which `settings.toml` keeps by id.

use std::collections::BTreeMap;

/// A place in a bar that holds items. The slots of one bar sit at fixed spots, so the title bar
/// keeps one run of items after the sidebar toggle, one in the center and one by the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    /// The title bar's run after the sidebar toggle.
    TitleStart,
    /// The title bar's centered run of items.
    TitleCenter,
    /// The title bar's run before the current page's controls.
    TitleEnd,
    /// The sidebar's rows above the library heading.
    Sidebar,
    /// The sidebar's rows under the library heading.
    Library,
    /// The player bar's buttons before the volume.
    Player,
}

/// How an item draws: its icon alone, or its icon with its name beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Variant {
    Compact,
    Full,
}

/// Something the listener can put in a slot, move between slots or take out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Home,
    Search,
    /// The page of what the provider's editors picked as new.
    Picks,
    Releases,
    History,
    Settings,
    Songs,
    Albums,
    Podcasts,
    Artists,
    Playlists,
    Radio,
    Equalizer,
    Back,
    Forward,
    Refresh,
    /// The button that opens the fullscreen player.
    Fullscreen,
    Lyrics,
    Queue,
    /// The right panel's list of who listens along in a Sonora Session.
    Members,
    /// The right panel's comments on the song playing.
    Comments,
    /// The right panel's chapters of the episode playing.
    Chapters,
    Sessions,
    /// The quick search over pages, songs and actions.
    QuickSearch,
    /// A thin rule between two items.
    Separator,
}

/// The whole arrangement: the items of every slot, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panels {
    slots: [Vec<Item>; Slot::ALL.len()],
}

/// The stored key listing the items of the default arrangement a stored layout has already been
/// offered, so one added to the default later is placed once on top of an older layout.
const OFFERED: &str = "offered";
/// The items the default arrangement gained after layouts began to be stored without
/// [`OFFERED`], which a layout lacking it has never been offered.
const LATER: [Item; 2] = [Item::Podcasts, Item::Chapters];

/// [`Panels`] as `settings.toml` keeps it: item ids by slot id.
pub(crate) type StoredPanels = BTreeMap<String, Vec<String>>;

impl Slot {
    pub const ALL: [Self; 6] = [
        Self::TitleStart,
        Self::TitleCenter,
        Self::TitleEnd,
        Self::Sidebar,
        Self::Library,
        Self::Player,
    ];

    /// The id the slot is stored under, which element ids reuse.
    pub fn id(self) -> &'static str {
        match self {
            Self::TitleStart => "title-start",
            Self::TitleCenter => "title-center",
            Self::TitleEnd => "title-end",
            Self::Sidebar => "sidebar",
            Self::Library => "library",
            Self::Player => "player",
        }
    }

    /// The Fluent key naming the slot for screen readers.
    pub fn key(self) -> &'static str {
        match self {
            Self::TitleStart => "panels-slot-title-start",
            Self::TitleCenter => "panels-slot-title-center",
            Self::TitleEnd => "panels-slot-title-end",
            Self::Sidebar => "panels-slot-sidebar",
            Self::Library => "panels-slot-library",
            Self::Player => "panels-slot-player",
        }
    }

    /// Whether the slot stacks its items in a column rather than a row.
    pub fn stacks(self) -> bool {
        matches!(self, Self::Sidebar | Self::Library)
    }

    /// How the slot draws its items when its bar has the room. The sidebar's rail draws its
    /// slots compact anyway.
    pub fn variant(self) -> Variant {
        match self.stacks() {
            true => Variant::Full,
            false => Variant::Compact,
        }
    }
}

impl Item {
    pub const ALL: [Self; 25] = [
        Self::Home,
        Self::Search,
        Self::Picks,
        Self::Releases,
        Self::History,
        Self::Settings,
        Self::Songs,
        Self::Albums,
        Self::Podcasts,
        Self::Artists,
        Self::Playlists,
        Self::Radio,
        Self::Equalizer,
        Self::Back,
        Self::Forward,
        Self::Refresh,
        Self::Fullscreen,
        Self::Lyrics,
        Self::Queue,
        Self::Members,
        Self::Comments,
        Self::Chapters,
        Self::Sessions,
        Self::QuickSearch,
        Self::Separator,
    ];

    /// The id the item is stored under. A sidebar row shares its id with `router::NavEntry`, so
    /// the entries an older Sonora hid carry over.
    pub fn id(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Search => "search",
            Self::Picks => "new",
            Self::Releases => "releases",
            Self::History => "history",
            Self::Settings => "settings",
            Self::Songs => "songs",
            Self::Albums => "albums",
            Self::Podcasts => "podcasts",
            Self::Artists => "artists",
            Self::Playlists => "playlists",
            Self::Radio => "radio",
            Self::Equalizer => "equalizer",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Refresh => "refresh",
            Self::Fullscreen => "fullscreen",
            Self::Lyrics => "lyrics",
            Self::Queue => "queue",
            Self::Members => "members",
            Self::Comments => "comments",
            Self::Chapters => "chapters",
            Self::Sessions => "sessions",
            Self::QuickSearch => "quick-search",
            Self::Separator => "separator",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.id() == id)
    }

    /// Whether `slot` can hold the item. Refresh turns with the title bar's own state and the
    /// Sessions picker opens above the player bar, so each keeps to its bar, and the player bar's
    /// row of equal buttons has no room for a rule.
    pub fn fits(self, slot: Slot) -> bool {
        match self {
            Self::Refresh => matches!(slot, Slot::TitleStart | Slot::TitleCenter | Slot::TitleEnd),
            // The player bar keeps a fullscreen button of its own.
            Self::Fullscreen => slot != Slot::Player,
            Self::Sessions => slot == Slot::Player,
            Self::Separator => slot != Slot::Player,
            _ => true,
        }
    }

    /// Whether a slot can hold more than one of the item.
    pub fn repeats(self) -> bool {
        self == Self::Separator
    }
}

impl Default for Panels {
    fn default() -> Self {
        use Item::*;
        Self {
            slots: [
                vec![Back, Forward, Refresh],
                Vec::new(),
                Vec::new(),
                vec![Home, Search, History],
                vec![Songs, Albums, Podcasts, Artists, Playlists, Radio],
                vec![Sessions, Comments, Lyrics, Chapters, Queue],
            ],
        }
    }
}

impl Panels {
    /// The arrangement an older Sonora implies: the default slots without the sidebar rows the
    /// listener hid, with Settings when they added it, and without Sessions when they turned
    /// its button off.
    pub(crate) fn seeded(hidden: &[String], added: &[String], sessions: bool) -> Self {
        let mut panels = Self::default();
        for slot in [Slot::Sidebar, Slot::Library] {
            panels
                .slot_mut(slot)
                .retain(|item| !hidden.iter().any(|id| id == item.id()));
        }
        if added.iter().any(|id| id == Item::Settings.id()) {
            panels.show(Item::Settings);
        }
        if !sessions {
            panels.hide(Item::Sessions);
        }
        panels
    }

    /// Reads a stored arrangement leniently. An unknown id, an item in a slot that cannot hold it
    /// and a second copy of an item that cannot repeat are all dropped.
    pub(crate) fn read(stored: &StoredPanels) -> Self {
        let mut panels = Self {
            slots: Default::default(),
        };
        // an item the default arrangement holds that this layout has never been offered is
        // placed once, where the default puts it, and stays wherever the listener moves it then
        let offered = stored.get(OFFERED).cloned().unwrap_or_else(|| {
            Self::default()
                .placed()
                .filter(|item| !LATER.contains(item))
                .map(|item| item.id().to_owned())
                .collect()
        });
        for slot in Slot::ALL {
            let Some(ids) = stored.get(slot.id()) else {
                continue;
            };
            for item in ids.iter().filter_map(|id| Item::from_id(id)) {
                if item.fits(slot) && (item.repeats() || panels.find(item).is_none()) {
                    panels.slot_mut(slot).push(item);
                }
            }
        }
        let new: Vec<Item> = Self::default()
            .placed()
            .filter(|item| !offered.iter().any(|id| id == item.id()))
            .collect();
        for item in new {
            panels.offer(item);
        }
        panels
    }

    /// Places an item the layout has never held right after the item it follows in the default
    /// arrangement, or where it usually goes when the layout no longer holds that one.
    fn offer(&mut self, item: Item) {
        if self.find(item).is_some() {
            return;
        }
        let default = Self::default();
        let after = default.find(item).and_then(|(slot, index)| {
            let before = *default.slot(slot).get(index.checked_sub(1)?)?;
            let (held_slot, at) = self.find(before)?;
            (held_slot == slot).then_some((slot, at + 1))
        });
        match after {
            Some((slot, at)) => self.slot_mut(slot).insert(at, item),
            None => {
                self.show(item);
            }
        }
    }

    /// Every item the slots hold, once each.
    fn placed(&self) -> impl Iterator<Item = Item> + '_ {
        Slot::ALL
            .into_iter()
            .flat_map(|slot| self.slot(slot).iter().copied())
            .filter(|item| !item.repeats())
    }

    pub(crate) fn stored(&self) -> StoredPanels {
        let mut stored: StoredPanels = Slot::ALL
            .into_iter()
            .map(|slot| {
                let ids = self.slot(slot).iter().map(|item| item.id().to_owned());
                (slot.id().to_owned(), ids.collect())
            })
            .collect();
        let offered = Self::default()
            .placed()
            .map(|item| item.id().to_owned())
            .collect();
        stored.insert(OFFERED.to_owned(), offered);
        stored
    }

    pub fn slot(&self, slot: Slot) -> &[Item] {
        &self.slots[slot as usize]
    }

    fn slot_mut(&mut self, slot: Slot) -> &mut Vec<Item> {
        &mut self.slots[slot as usize]
    }

    /// The slot and place of an item that cannot repeat, `None` while it waits on the
    /// customize page.
    pub fn find(&self, item: Item) -> Option<(Slot, usize)> {
        Slot::ALL.into_iter().find_map(|slot| {
            let index = self.slot(slot).iter().position(|held| *held == item)?;
            Some((slot, index))
        })
    }

    pub fn holds(&self, item: Item) -> bool {
        self.find(item).is_some()
    }

    /// The items the customize page offers: every item in no slot, and the separator, which is
    /// always on offer.
    pub fn unplaced(&self) -> Vec<Item> {
        Item::ALL
            .into_iter()
            .filter(|item| item.repeats() || !self.holds(*item))
            .collect()
    }

    /// Puts `item` into `slot` before the item at `gap`, the slot's length being its end. `from`
    /// is where a dragged item came from, which it leaves. An item that cannot repeat leaves
    /// whichever slot held it. Answers whether anything changed.
    pub fn place(
        &mut self,
        item: Item,
        from: Option<(Slot, usize)>,
        slot: Slot,
        gap: usize,
    ) -> bool {
        if !item.fits(slot) {
            return false;
        }
        let mut gap = gap.min(self.slot(slot).len());
        let from = from
            .filter(|(slot, index)| self.slot(*slot).get(*index) == Some(&item))
            .or_else(|| (!item.repeats()).then(|| self.find(item)).flatten());
        if let Some((left, index)) = from {
            if left == slot && (gap == index || gap == index + 1) {
                return false;
            }
            self.slot_mut(left).remove(index);
            if left == slot && gap > index {
                gap -= 1;
            }
        }
        self.slot_mut(slot).insert(gap, item);
        true
    }

    /// Takes the item at `index` out of `slot`. Answers whether there was one.
    pub fn remove(&mut self, slot: Slot, index: usize) -> bool {
        if index >= self.slot(slot).len() {
            return false;
        }
        self.slot_mut(slot).remove(index);
        true
    }

    /// Puts an item that is in no slot back where it usually stands: its default slot, after the
    /// items that come before it there. Answers the slot, or `None` when it was placed already.
    pub fn show(&mut self, item: Item) -> Option<Slot> {
        if !item.repeats() && self.holds(item) {
            return None;
        }
        let slot = usual(item);
        let at = self.usual_place(item, slot);
        self.slot_mut(slot).insert(at, item);
        Some(slot)
    }

    /// Takes every copy of `item` out of the slots.
    pub fn hide(&mut self, item: Item) {
        for slot in Slot::ALL {
            self.slot_mut(slot).retain(|held| *held != item);
        }
    }

    /// Where `item` goes in `slot`: after the last of the items that come before it in the
    /// order the default arrangement and the customize page give them.
    fn usual_place(&self, item: Item, slot: Slot) -> usize {
        let rank = |item: Item| Item::ALL.iter().position(|known| *known == item);
        let Some(own) = rank(item) else {
            return self.slot(slot).len();
        };
        self.slot(slot)
            .iter()
            .rposition(|held| rank(*held).is_some_and(|known| known < own))
            .map_or(0, |index| index + 1)
    }
}

/// The slot an item goes back to when it is added without a drag: the one the default
/// arrangement gives it, the sidebar for the pages it leaves out and the title bar's end for the
/// controls.
fn usual(item: Item) -> Slot {
    match Panels::default().find(item) {
        Some((slot, _)) => slot,
        None => match item {
            Item::Picks | Item::Releases | Item::Settings | Item::Equalizer => Slot::Sidebar,
            Item::Members => Slot::Player,
            _ => Slot::TitleEnd,
        },
    }
}

#[cfg(test)]
mod offered_tests {
    use super::*;

    #[test]
    fn a_layout_stored_before_podcasts_gains_them_once() {
        let mut stored = StoredPanels::new();
        stored.insert(
            Slot::Library.id().to_owned(),
            ["songs", "albums", "artists", "new"]
                .map(str::to_owned)
                .to_vec(),
        );
        let panels = Panels::read(&stored);
        assert_eq!(
            panels.slot(Slot::Library),
            &[
                Item::Songs,
                Item::Albums,
                Item::Podcasts,
                Item::Artists,
                Item::Picks
            ]
        );
        assert!(panels.find(Item::Chapters).is_some());

        let mut hidden = panels;
        hidden.hide(Item::Podcasts);
        assert_eq!(Panels::read(&hidden.stored()).find(Item::Podcasts), None);
    }

    #[test]
    fn an_item_the_layout_already_holds_is_not_offered_again() {
        let mut stored = StoredPanels::new();
        stored.insert(
            Slot::Library.id().to_owned(),
            ["songs", "podcasts", "albums", "artists"]
                .map(str::to_owned)
                .to_vec(),
        );
        let panels = Panels::read(&stored);
        assert_eq!(
            panels.slot(Slot::Library),
            &[Item::Songs, Item::Podcasts, Item::Albums, Item::Artists]
        );
    }
}
