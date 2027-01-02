//! What the title bar, the sidebar and the player bar hold, slot by slot.
//!
//! Each bar has one or more [`Slot`]s, and every slot holds an ordered list of [`Item`]s. An item
//! stands in at most one slot, except the separator, which can repeat. An item in no slot waits
//! on the customize page. [`Panels`] is the whole arrangement, which `settings.toml` keeps by id.

use std::collections::BTreeMap;

/// A place in a bar that holds items. The slots of one bar sit at fixed spots, so the title bar
/// keeps one run of items after the sidebar toggle, one in the center and one at its end.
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
    /// The player bar's buttons after the volume, at its end, which draw in full ink.
    PlayerEnd,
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
    Artists,
    Playlists,
    Radio,
    Equalizer,
    Back,
    Forward,
    Refresh,
    /// The button that opens the fullscreen player.
    Fullscreen,
    /// The button that opens the always-on-top mini player.
    MiniPlayer,
    Lyrics,
    Queue,
    /// The right panel's list of who listens along in a Sonora Session.
    Members,
    /// The right panel's comments on the song playing.
    Comments,
    /// The right panel's friends of the listener's Sonora account.
    Friends,
    Sessions,
    /// The quick search over pages, songs and actions.
    QuickSearch,
    /// The account button, whose menu switches between the connected services.
    Account,
    /// A thin rule between two items.
    Separator,
}

/// The whole arrangement: the items of every slot, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panels {
    slots: [Vec<Item>; Slot::ALL.len()],
}

/// [`Panels`] as `settings.toml` keeps it: item ids by slot id.
pub(crate) type StoredPanels = BTreeMap<String, Vec<String>>;

/// The items the default arrangement gained after Sonora began to store arrangements. One stored before
/// an item existed gets it in its usual place once.
const LATER: [Item; 1] = [Item::Friends];
/// The key a stored arrangement lists the items of [`LATER`] under that it was made with, so one the
/// listener took out stays out.
const MET: &str = "met";

impl Slot {
    pub const ALL: [Self; 7] = [
        Self::TitleStart,
        Self::TitleCenter,
        Self::TitleEnd,
        Self::Sidebar,
        Self::Library,
        Self::Player,
        Self::PlayerEnd,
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
            Self::PlayerEnd => "player-end",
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
            Self::PlayerEnd => "panels-slot-player-end",
        }
    }

    /// Whether the slot is one of the player bar's.
    pub fn in_player_bar(self) -> bool {
        matches!(self, Self::Player | Self::PlayerEnd)
    }

    /// Whether the slot draws every item in full ink, as bright as the fullscreen button beside
    /// it, rather than muting what has nothing on show.
    pub fn bright(self) -> bool {
        self == Self::PlayerEnd
    }

    /// Whether the slot mutes every item that has nothing on show, those that open nothing to be
    /// on show included, so all its icons match until one is lit.
    pub fn muted(self) -> bool {
        matches!(self, Self::TitleEnd | Self::Player)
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
    pub const ALL: [Self; 26] = [
        Self::Home,
        Self::Search,
        Self::Picks,
        Self::Releases,
        Self::History,
        Self::Settings,
        Self::Songs,
        Self::Albums,
        Self::Artists,
        Self::Playlists,
        Self::Radio,
        Self::Equalizer,
        Self::Back,
        Self::Forward,
        Self::Refresh,
        Self::Fullscreen,
        Self::Sessions,
        Self::Comments,
        Self::Lyrics,
        Self::Queue,
        Self::Friends,
        Self::Members,
        Self::MiniPlayer,
        Self::Account,
        Self::QuickSearch,
        Self::Separator,
    ];

    /// The id the item is stored under. A sidebar row shares its id with `router::NavEntry`, so
    /// the entries an older Sonora hid carry over. Sonora 0.55 put the mini player button in
    /// every player bar, so its id changed to drop the old `mini-player` from every stored
    /// arrangement once and leave the button on the customize page.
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
            Self::Artists => "artists",
            Self::Playlists => "playlists",
            Self::Radio => "radio",
            Self::Equalizer => "equalizer",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Refresh => "refresh",
            Self::Fullscreen => "fullscreen",
            Self::MiniPlayer => "mini-player-button",
            Self::Lyrics => "lyrics",
            Self::Queue => "queue",
            Self::Members => "members",
            Self::Comments => "comments",
            Self::Friends => "friends",
            Self::Sessions => "sessions",
            Self::QuickSearch => "quick-search",
            Self::Account => "account",
            Self::Separator => "separator",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.id() == id)
    }

    /// Whether `slot` can hold the item. Refresh turns with the title bar's own state and the
    /// account menu opens from there, so both keep to that bar, and the player bar's rows of equal
    /// buttons have no room for a rule.
    pub fn fits(self, slot: Slot) -> bool {
        match self {
            Self::Refresh | Self::Account => {
                matches!(slot, Slot::TitleStart | Slot::TitleCenter | Slot::TitleEnd)
            }
            Self::Separator => !slot.in_player_bar(),
            _ => true,
        }
    }

    /// Whether a slot can hold more than one of the item.
    pub fn repeats(self) -> bool {
        self == Self::Separator
    }

    /// Whether the item can be taken out of the bars. The account button only moves between the
    /// slots it fits, since its menu is how a listener switches services.
    pub fn removable(self) -> bool {
        self != Self::Account
    }
}

impl Default for Panels {
    fn default() -> Self {
        use Item::*;
        Self {
            slots: [
                vec![Back, Forward, Refresh],
                Vec::new(),
                vec![Friends, MiniPlayer, Account],
                vec![Home, Search, History],
                vec![Songs, Albums, Artists, Playlists, Radio],
                vec![Sessions, Comments, Lyrics, Queue],
                vec![Fullscreen],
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
    /// and a second copy of an item that cannot repeat are all dropped. An arrangement stored
    /// before the player bar had an end slot kept a fullscreen button there that no slot named,
    /// so the button moves into that slot. One without the account button comes from before it was
    /// an item, when it stood after the title bar's last slot, so it goes to that slot's end.
    pub(crate) fn read(stored: &StoredPanels) -> Self {
        let mut panels = Self {
            slots: Default::default(),
        };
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
        if !stored.contains_key(Slot::PlayerEnd.id()) {
            panels.hide(Item::Fullscreen);
            panels.slot_mut(Slot::PlayerEnd).push(Item::Fullscreen);
        }
        let met = stored.get(MET).map(Vec::as_slice).unwrap_or_default();
        for item in LATER {
            if !met.iter().any(|id| id == item.id()) {
                panels.show(item);
            }
        }
        if !panels.holds(Item::Account) {
            panels.slot_mut(Slot::TitleEnd).push(Item::Account);
        }
        panels
    }

    pub(crate) fn stored(&self) -> StoredPanels {
        Slot::ALL
            .into_iter()
            .map(|slot| {
                let ids = self.slot(slot).iter().map(|item| item.id().to_owned());
                (slot.id().to_owned(), ids.collect())
            })
            .chain([(
                MET.to_owned(),
                LATER.iter().map(|item| item.id().to_owned()).collect(),
            )])
            .collect()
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

    /// Takes the item at `index` out of `slot`. Answers whether there was one that can leave.
    pub fn remove(&mut self, slot: Slot, index: usize) -> bool {
        if !self
            .slot(slot)
            .get(index)
            .is_some_and(|item| item.removable())
        {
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
mod tests {
    use super::*;

    fn stored(slots: &[(Slot, &[Item])]) -> StoredPanels {
        slots
            .iter()
            .map(|(slot, items)| {
                let ids = items.iter().map(|item| item.id().to_owned()).collect();
                (slot.id().to_owned(), ids)
            })
            .collect()
    }

    #[test]
    fn older_arrangement_keeps_the_bar_fullscreen_button() {
        let older = stored(&[
            (Slot::TitleEnd, &[Item::Fullscreen]),
            (Slot::Player, &[Item::Lyrics]),
        ]);
        let panels = Panels::read(&older);
        assert_eq!(panels.slot(Slot::PlayerEnd), [Item::Fullscreen]);
        assert!(!panels.slot(Slot::TitleEnd).contains(&Item::Fullscreen));
    }

    #[test]
    fn arrangement_without_the_account_button_keeps_it_last_in_the_title_bar() {
        let older = stored(&[
            (Slot::TitleEnd, &[Item::Sessions, Item::MiniPlayer]),
            (Slot::PlayerEnd, &[Item::Fullscreen]),
        ]);
        assert_eq!(
            Panels::read(&older).slot(Slot::TitleEnd),
            [
                Item::Sessions,
                Item::Friends,
                Item::MiniPlayer,
                Item::Account
            ]
        );
    }

    #[test]
    fn account_button_moves_only_within_the_title_bar() {
        let mut panels = Panels::default();
        assert!(!panels.place(Item::Account, None, Slot::Sidebar, 0));
        assert!(!panels.place(Item::Account, None, Slot::Player, 0));
        assert!(!panels.remove(Slot::TitleEnd, 2));
        assert!(panels.place(Item::Account, None, Slot::TitleStart, 0));
        assert_eq!(Panels::read(&panels.stored()), panels);
        assert_eq!(panels.find(Item::Account), Some((Slot::TitleStart, 0)));
    }

    #[test]
    fn mini_player_button_stored_by_0_55_is_dropped() {
        let released = BTreeMap::from([(
            Slot::PlayerEnd.id().to_owned(),
            vec!["mini-player".to_owned(), Item::Fullscreen.id().to_owned()],
        )]);
        let panels = Panels::read(&released);
        assert!(!panels.holds(Item::MiniPlayer));
        assert_eq!(panels.slot(Slot::PlayerEnd), [Item::Fullscreen]);
    }

    #[test]
    fn later_item_joins_an_older_arrangement_once() {
        let mut panels = Panels::read(&stored(&[(Slot::TitleEnd, &[Item::Home])]));
        assert_eq!(
            panels.slot(Slot::TitleEnd),
            [Item::Home, Item::Friends, Item::Account]
        );
        panels.hide(Item::Friends);
        assert!(!Panels::read(&panels.stored()).holds(Item::Friends));
    }

    #[test]
    fn emptied_end_slot_stays_empty() {
        let emptied = stored(&[(Slot::Player, &[Item::Lyrics]), (Slot::PlayerEnd, &[])]);
        let panels = Panels::read(&emptied);
        assert!(panels.slot(Slot::PlayerEnd).is_empty());
        assert!(!panels.holds(Item::Fullscreen));
    }
}
