//! What the title bar, the sidebar and the player bar hold, slot by slot.
//!
//! Each bar has one or more [`Slot`]s, and every slot holds an ordered list of [`Item`]s. An item
//! stands in at most one slot, except the separator, which can repeat. An item in no slot waits
//! on the customize page. [`Panels`] is the whole arrangement, which `settings.toml` keeps by id.

use std::collections::BTreeMap;

/// The stored list of late items the listener took out, kept beside the slots so an
/// arrangement saved before such an item existed still gets it.
const ABSENT: &str = "absent";
/// The stored id of the sidebar's former second slot, whose rows are read into the sidebar.
const FORMER_LIBRARY: &str = "library";
/// The stored id of the player bar's former slot after the volume, whose buttons are read into
/// the player bar after its volume.
const FORMER_PLAYER_END: &str = "player-end";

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
    /// The sidebar's rows.
    Sidebar,
    /// The player bar's buttons and volume at its end.
    Player,
    /// The title bar's place for the left sidebar's button, at its start.
    LeftToggle,
    /// The title bar's place for the right sidebar's button, at its end.
    RightToggle,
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
    /// The sidebar's section of pinned entries, which stands where it is placed among the rows.
    Pinned,
    Equalizer,
    Back,
    Forward,
    Refresh,
    /// The button that opens the fullscreen player.
    Fullscreen,
    /// The button that opens the always-on-top mini player.
    MiniPlayer,
    /// The player bar's volume: the mute button with its slider.
    Volume,
    Lyrics,
    Queue,
    /// The right panel's list of who listens along in a Sonora Session.
    Members,
    /// The right panel's comments on the song playing.
    Comments,
    Sessions,
    /// The quick search over pages, songs and actions.
    QuickSearch,
    /// A thin rule between two items.
    Separator,
    /// The picker of the device Sonora plays through.
    Outputs,
    /// The button that shows or hides the left sidebar.
    LeftToggle,
    /// The button that shows or hides the right sidebar.
    RightToggle,
}

/// The whole arrangement: the items of every slot, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panels {
    slots: [Vec<Item>; Slot::ALL.len()],
}

/// [`Panels`] as `settings.toml` keeps it: item ids by slot id.
pub(crate) type StoredPanels = BTreeMap<String, Vec<String>>;

impl Slot {
    pub const ALL: [Self; 7] = [
        Self::TitleStart,
        Self::TitleCenter,
        Self::TitleEnd,
        Self::Sidebar,
        Self::Player,
        Self::LeftToggle,
        Self::RightToggle,
    ];

    /// The id the slot is stored under, which element ids reuse.
    pub fn id(self) -> &'static str {
        match self {
            Self::TitleStart => "title-start",
            Self::TitleCenter => "title-center",
            Self::TitleEnd => "title-end",
            Self::Sidebar => "sidebar",
            Self::Player => "player",
            Self::LeftToggle => "left-toggle",
            Self::RightToggle => "right-toggle",
        }
    }

    /// The Fluent key naming the slot for screen readers.
    pub fn key(self) -> &'static str {
        match self {
            Self::TitleStart => "panels-slot-title-start",
            Self::TitleCenter => "panels-slot-title-center",
            Self::TitleEnd => "panels-slot-title-end",
            Self::Sidebar => "panels-slot-sidebar",
            Self::Player => "panels-slot-player",
            Self::LeftToggle => "panels-slot-left-toggle",
            Self::RightToggle => "panels-slot-right-toggle",
        }
    }

    /// The one item a slot with a fixed place holds, so that item can be taken out and put back
    /// but never moved anywhere else, and nothing else goes there.
    pub fn only(self) -> Option<Item> {
        match self {
            Self::LeftToggle => Some(Item::LeftToggle),
            Self::RightToggle => Some(Item::RightToggle),
            _ => None,
        }
    }

    /// Whether the slot stands in the title bar.
    pub fn in_title_bar(self) -> bool {
        matches!(
            self,
            Self::TitleStart
                | Self::TitleCenter
                | Self::TitleEnd
                | Self::LeftToggle
                | Self::RightToggle
        )
    }

    /// Whether the slot stacks its items in a column rather than a row.
    pub fn stacks(self) -> bool {
        self == Self::Sidebar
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
    pub const ALL: [Self; 29] = [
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
        Self::Pinned,
        Self::Equalizer,
        Self::Back,
        Self::Forward,
        Self::Refresh,
        Self::Fullscreen,
        Self::MiniPlayer,
        Self::Volume,
        Self::Lyrics,
        Self::Queue,
        Self::Members,
        Self::Comments,
        Self::Sessions,
        Self::QuickSearch,
        Self::Outputs,
        Self::Separator,
        Self::LeftToggle,
        Self::RightToggle,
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
            Self::Pinned => "sidebar-pins",
            Self::Equalizer => "equalizer",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::Refresh => "refresh",
            Self::Fullscreen => "fullscreen",
            Self::MiniPlayer => "mini-player-button",
            Self::Volume => "volume",
            Self::Lyrics => "lyrics",
            Self::Queue => "queue",
            Self::Members => "members",
            Self::Comments => "comments",
            Self::Sessions => "sessions",
            Self::QuickSearch => "quick-search",
            Self::Separator => "separator",
            Self::Outputs => "outputs",
            Self::LeftToggle => "sidebar-toggle",
            Self::RightToggle => "sidebar-right-toggle",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.id() == id)
    }

    /// Whether `slot` can hold the item. Refresh turns with the title bar's own state and the
    /// Sessions picker opens above the player bar, so each keeps to its bar, and the player bar's
    /// row of equal buttons has no room for a rule. A slot with a fixed place holds only its own
    /// item.
    pub fn fits(self, slot: Slot) -> bool {
        if let Some(only) = slot.only() {
            return self == only;
        }
        match self {
            Self::Refresh => slot.in_title_bar(),
            // The slider needs the player bar's room and its playback.
            Self::Volume => slot == Slot::Player,
            Self::Sessions => slot == Slot::Player,
            Self::Separator => slot != Slot::Player,
            // A picker opens its list beside a bar's button, not from a sidebar row.
            Self::Outputs => !slot.stacks(),
            // The pinned section is a list of its own, so it only stands down the sidebar.
            Self::Pinned => slot.stacks(),
            Self::LeftToggle | Self::RightToggle => false,
            _ => true,
        }
    }

    /// Whether a slot can hold more than one of the item.
    pub fn repeats(self) -> bool {
        self == Self::Separator
    }

    /// Whether the item came after arrangements were first saved, so one that does not name it
    /// gets it in its usual place unless it lists the item as taken out.
    fn late(self) -> bool {
        matches!(
            self,
            Self::Pinned | Self::LeftToggle | Self::RightToggle | Self::Volume | Self::Fullscreen
        )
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
                vec![
                    Home, Search, History, Songs, Albums, Artists, Playlists, Radio, Pinned,
                ],
                vec![Sessions, Comments, Lyrics, Queue, Volume, Fullscreen],
                vec![LeftToggle],
                vec![RightToggle],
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
        panels
            .slot_mut(Slot::Sidebar)
            .retain(|item| !hidden.iter().any(|id| id == item.id()));
        if added.iter().any(|id| id == Item::Settings.id()) {
            panels.show(Item::Settings);
        }
        if !sessions {
            panels.hide(Item::Sessions);
        }
        panels
    }

    /// Reads a stored arrangement leniently. An unknown id, an item in a slot that cannot hold it
    /// and a second copy of an item that cannot repeat are all dropped. The player bar once kept
    /// its buttons after the volume in a slot of their own, whose buttons now follow the volume,
    /// and an arrangement with that slot already knew the fullscreen button, so one it left out
    /// stays out.
    pub(crate) fn read(stored: &StoredPanels) -> Self {
        let mut panels = Self {
            slots: Default::default(),
        };
        let player_end = stored.get(FORMER_PLAYER_END);
        for slot in Slot::ALL {
            let ids = stored.get(slot.id()).map(Vec::as_slice).unwrap_or_default();
            // The sidebar once had a second slot under it, whose rows now follow its own, and
            // the player bar a slot after its volume, whose buttons now follow the volume.
            let (between, former) = match slot {
                Slot::Sidebar => (None, stored.get(FORMER_LIBRARY)),
                Slot::Player => (player_end.map(|_| Item::Volume.id().to_owned()), player_end),
                _ => (None, None),
            };
            let ids = ids
                .iter()
                .chain(&between)
                .chain(former.map(Vec::as_slice).unwrap_or_default());
            for item in ids.filter_map(|id| Item::from_id(id)) {
                if item.fits(slot) && (item.repeats() || panels.find(item).is_none()) {
                    panels.slot_mut(slot).push(item);
                }
            }
        }
        let absent = stored.get(ABSENT).map(Vec::as_slice).unwrap_or_default();
        for item in Item::ALL.into_iter().filter(|item| item.late()) {
            let known = item == Item::Fullscreen && player_end.is_some();
            if !known && !absent.iter().any(|id| id == item.id()) {
                panels.show(item);
            }
        }
        panels
    }

    pub(crate) fn stored(&self) -> StoredPanels {
        let absent = Item::ALL
            .into_iter()
            .filter(|item| item.late() && !self.holds(*item))
            .map(|item| item.id().to_owned());
        Slot::ALL
            .into_iter()
            .map(|slot| {
                let ids = self.slot(slot).iter().map(|item| item.id().to_owned());
                (slot.id().to_owned(), ids.collect())
            })
            .chain(std::iter::once((ABSENT.to_owned(), absent.collect())))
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
    /// default arrangement of the slot when that holds it, or else in the order the customize
    /// page gives them.
    fn usual_place(&self, item: Item, slot: Slot) -> usize {
        let default = Self::default();
        let order = match default.slot(slot).contains(&item) {
            true => default.slot(slot),
            false => &Item::ALL[..],
        };
        let rank = |item: Item| order.iter().position(|known| *known == item);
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
            Item::Members | Item::Outputs | Item::MiniPlayer => Slot::Player,
            _ => Slot::TitleEnd,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An arrangement saved before the late items existed: the defaults without them.
    fn saved_before_late_items() -> StoredPanels {
        let mut panels = Panels::default();
        for item in Item::ALL.into_iter().filter(|item| item.late()) {
            panels.hide(item);
        }
        let mut stored = panels.stored();
        stored.remove(ABSENT);
        stored
    }

    #[test]
    fn an_older_arrangement_gets_the_late_items_in_their_usual_places() {
        let panels = Panels::read(&saved_before_late_items());
        assert_eq!(panels, Panels::default());
    }

    #[test]
    fn now_playing_placed_in_the_title_bar_is_not_added_to_the_player_bar_again() {
        let mut stored = saved_before_late_items();
        stored.insert(
            Slot::TitleEnd.id().to_owned(),
            vec!["fullscreen".to_owned()],
        );
        let panels = Panels::read(&stored);
        assert_eq!(panels.find(Item::Fullscreen), Some((Slot::TitleEnd, 0)));
        assert_eq!(
            panels.slot(Slot::Player),
            [
                Item::Sessions,
                Item::Comments,
                Item::Lyrics,
                Item::Queue,
                Item::Volume
            ]
        );
    }

    #[test]
    fn the_former_library_slot_follows_the_sidebar() {
        let mut stored = Panels::default().stored();
        stored.insert(Slot::Sidebar.id().to_owned(), vec!["home".to_owned()]);
        stored.insert(
            FORMER_LIBRARY.to_owned(),
            vec!["songs".to_owned(), "sidebar-pins".to_owned()],
        );
        let panels = Panels::read(&stored);
        assert_eq!(
            panels.slot(Slot::Sidebar),
            [Item::Home, Item::Songs, Item::Pinned]
        );
        assert!(!panels.stored().contains_key(FORMER_LIBRARY));
    }

    #[test]
    fn a_late_item_taken_out_stays_out() {
        let mut panels = Panels::default();
        panels.hide(Item::Pinned);
        panels.hide(Item::LeftToggle);
        let read = Panels::read(&panels.stored());
        assert!(!read.holds(Item::Pinned));
        assert!(!read.holds(Item::LeftToggle));
        assert!(read.holds(Item::RightToggle));
    }

    #[test]
    fn a_sidebar_button_keeps_to_its_own_place() {
        let mut panels = Panels::default();
        assert!(!panels.place(Item::LeftToggle, None, Slot::TitleStart, 0));
        assert!(!panels.place(Item::LeftToggle, None, Slot::RightToggle, 0));
        assert!(!panels.place(Item::Home, None, Slot::LeftToggle, 0));

        panels.hide(Item::LeftToggle);
        assert!(panels.place(Item::LeftToggle, None, Slot::LeftToggle, 0));
        assert_eq!(panels.slot(Slot::LeftToggle), [Item::LeftToggle]);
    }

    /// An arrangement saved by Sonora 0.55, whose player bar kept a slot after the volume.
    fn saved_with_player_end(player: &[&str], end: &[&str]) -> StoredPanels {
        let mut stored = saved_before_late_items();
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        stored.insert(Slot::Player.id().to_owned(), ids(player));
        stored.insert(FORMER_PLAYER_END.to_owned(), ids(end));
        stored
    }

    #[test]
    fn the_former_player_end_slot_follows_the_volume() {
        let stored = saved_with_player_end(&["lyrics"], &["mini-player-button", "fullscreen"]);
        let panels = Panels::read(&stored);
        assert_eq!(
            panels.slot(Slot::Player),
            [
                Item::Lyrics,
                Item::Volume,
                Item::MiniPlayer,
                Item::Fullscreen
            ]
        );
        assert!(!panels.stored().contains_key(FORMER_PLAYER_END));
    }

    #[test]
    fn a_fullscreen_button_taken_out_of_the_former_player_end_stays_out() {
        let panels = Panels::read(&saved_with_player_end(&["lyrics"], &[]));
        assert_eq!(panels.slot(Slot::Player), [Item::Lyrics, Item::Volume]);
        assert!(!panels.holds(Item::Fullscreen));
    }

    #[test]
    fn mini_player_button_stored_by_0_55_is_dropped() {
        let panels = Panels::read(&saved_with_player_end(&[], &["mini-player", "fullscreen"]));
        assert!(!panels.holds(Item::MiniPlayer));
        assert_eq!(panels.slot(Slot::Player), [Item::Volume, Item::Fullscreen]);
    }
}
