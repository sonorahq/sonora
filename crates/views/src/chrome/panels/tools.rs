//! What each panel item is and does. Every [`Item`] has one [`Tool`], so a new item is a new
//! implementation here and one line in [`tool`], and the bars, the customize page and the drag
//! that arranges them ask the tool rather than knowing the item.

use gpui::prelude::*;
use gpui::{AnyElement, App, Pixels, Window, svg};
use input::{
    OpenMiniPlayer, OpenSearch, ShowMembers, ToggleComments, ToggleFriends, ToggleFullscreen,
    ToggleLyrics, TogglePowerbar, ToggleQueue,
};
use music::Contributor;
use router::{Destination, LibraryTab, NavEntry, SettingsPage, navigate, open_settings};
use state::{AccountIcon, Item, SessionState, SideTab, Slot, Sonora};
use ui::ActiveTheme as _;

use crate::chrome::{SidebarRight, jam};
use crate::shared::marks::ProviderMark;
use crate::shared::nav::{any_stations, entry_offered};

/// How large a provider's logo draws on the account button, as a share of an icon. A logo fills
/// its whole box where an icon keeps a margin, so it takes less room than one.
const ACCOUNT_LOGO: f32 = 0.875;
/// How wide the profile picture on the account button is, as a share of an icon.
const ACCOUNT_PICTURE: f32 = 1.25;

/// How an item draws in a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    /// The button every slot draws its items as, in the slot's own variant.
    Button,
    /// A field showing the Fluent key `hint` until something is typed in it. The bar that holds
    /// it draws the working field and arranging draws it still, at the same size.
    Field { hint: &'static str },
}

/// One kind of item a bar can hold. A page item only names its page and the rest follows from
/// it, while an item that does something else says what a press does and when it is lit.
pub(crate) trait Tool {
    /// The Fluent key naming the item.
    fn label(&self) -> &'static str;

    /// The icon standing for the item.
    fn icon(&self) -> &'static str;

    /// What the item draws in place of its icon now, sized to stand among icons `side` wide, or
    /// `None` while it draws the icon.
    fn picture(&self, _side: Pixels, _cx: &App) -> Option<AnyElement> {
        None
    }

    /// The page the item opens, if it opens one.
    fn route(&self) -> Option<Destination> {
        None
    }

    /// Whether the item has anything to show now. One without it stays in its slot but draws
    /// nothing outside the customize page.
    fn present(&self, _window: &Window, _cx: &App) -> bool {
        true
    }

    /// Whether what the item opens is on show, or `None` for an item that opens nothing to
    /// light it by.
    fn on(&self, cx: &App) -> Option<bool> {
        let destination = self.route()?;
        Some(destination.same_section(&router::trail(cx).read(cx).current()))
    }

    /// Whether something waits for the listener behind the item, which a dot over its icon says.
    fn awaited(&self, _cx: &App) -> bool {
        false
    }

    /// Whether a lit item takes the selected look, rather than only full ink.
    fn selects(&self) -> bool {
        true
    }

    /// Whether a press does anything now.
    fn enabled(&self, _cx: &App) -> bool {
        true
    }

    /// Whether the item stays beside the leave button while the fullscreen player covers the
    /// bar's end slot. The right panel's tabs and the Sessions picker have places of their own
    /// there.
    fn follows_fullscreen(&self) -> bool {
        true
    }

    /// Whether the bars draw the working item through [`Tool::press`]. A separator is a rule,
    /// and an item with state of its own is drawn by its bar.
    fn pressable(&self) -> bool {
        true
    }

    /// How the item draws in `slot`. An item that looks other than the slot's own buttons there
    /// says so here, and the bars, their tiles and the drag that arranges them all follow it.
    fn look(&self, _slot: Slot) -> Look {
        Look::Button
    }

    /// What a press does. A page item opens its page.
    fn press(&self, _window: &mut Window, cx: &mut App) {
        if let Some(destination) = self.route() {
            navigate(destination, cx);
        }
    }
}

/// The tool of `item`.
pub(crate) fn tool(item: Item) -> &'static dyn Tool {
    match item {
        Item::Home => &Home,
        Item::Search => &Search,
        Item::Picks => &Picks,
        Item::Releases => &Releases,
        Item::History => &History,
        Item::Settings => &Settings,
        Item::Songs => &Library(LibraryTab::Songs),
        Item::Albums => &Library(LibraryTab::Albums),
        Item::Artists => &Library(LibraryTab::Artists),
        Item::Playlists => &Library(LibraryTab::Playlists),
        Item::Radio => &Radio,
        Item::Equalizer => &Equalizer,
        Item::Back => &Back,
        Item::Forward => &Forward,
        Item::Refresh => &Refresh,
        Item::Fullscreen => &Fullscreen,
        Item::MiniPlayer => &MiniPlayer,
        Item::Lyrics => &Side(SideTab::Lyrics),
        Item::Queue => &Side(SideTab::Queue),
        Item::Members => &Side(SideTab::Members),
        Item::Comments => &Side(SideTab::Comments),
        Item::Friends => &Side(SideTab::Friends),
        Item::Sessions => &Sessions,
        Item::QuickSearch => &QuickSearch,
        Item::Account => &Account,
        Item::Separator => &Separator,
    }
}

struct Home;

impl Tool for Home {
    fn label(&self) -> &'static str {
        NavEntry::Home.key()
    }

    fn icon(&self) -> &'static str {
        "icons/house.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Home)
    }
}

/// The search page, which opens with its field focused. In the middle of the title bar it is the
/// search field itself.
struct Search;

impl Tool for Search {
    fn label(&self) -> &'static str {
        NavEntry::Search.key()
    }

    fn icon(&self) -> &'static str {
        "icons/search.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Search)
    }

    fn press(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(Box::new(OpenSearch), cx);
    }

    fn look(&self, slot: Slot) -> Look {
        match slot {
            Slot::TitleCenter => Look::Field {
                hint: "search-placeholder",
            },
            _ => Look::Button,
        }
    }
}

/// The editors' picks, shown only with a provider whose editors keep such a page.
struct Picks;

impl Tool for Picks {
    fn label(&self) -> &'static str {
        NavEntry::New.key()
    }

    fn icon(&self) -> &'static str {
        "icons/sparkles.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Picks)
    }

    fn present(&self, _window: &Window, cx: &App) -> bool {
        entry_offered(NavEntry::New, cx)
    }
}

/// New releases, shown only with a provider that lists them.
struct Releases;

impl Tool for Releases {
    fn label(&self) -> &'static str {
        NavEntry::Releases.key()
    }

    fn icon(&self) -> &'static str {
        "icons/layout-grid.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Releases)
    }

    fn present(&self, _window: &Window, cx: &App) -> bool {
        entry_offered(NavEntry::Releases, cx)
    }
}

struct History;

impl Tool for History {
    fn label(&self) -> &'static str {
        NavEntry::History.key()
    }

    fn icon(&self) -> &'static str {
        "icons/rotate-ccw-clock.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::History)
    }
}

/// Settings, which opens on the page last visited rather than on the one it is lit by.
struct Settings;

impl Tool for Settings {
    fn label(&self) -> &'static str {
        NavEntry::Settings.key()
    }

    fn icon(&self) -> &'static str {
        "icons/settings.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Settings(SettingsPage::Providers))
    }

    fn press(&self, _window: &mut Window, cx: &mut App) {
        open_settings(cx);
    }
}

/// One tab of the library.
struct Library(LibraryTab);

impl Tool for Library {
    fn label(&self) -> &'static str {
        match self.0 {
            LibraryTab::Songs => NavEntry::Songs.key(),
            LibraryTab::LikedSongs => "library-liked-songs",
            LibraryTab::Albums => NavEntry::Albums.key(),
            LibraryTab::Artists => NavEntry::Artists.key(),
            LibraryTab::Playlists => NavEntry::Playlists.key(),
        }
    }

    fn icon(&self) -> &'static str {
        self.0.icon()
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Library(self.0))
    }
}

/// Radio, shown only once there is a station to play.
struct Radio;

impl Tool for Radio {
    fn label(&self) -> &'static str {
        NavEntry::Radio.key()
    }

    fn icon(&self) -> &'static str {
        "icons/radio.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Radio)
    }

    fn present(&self, _window: &Window, cx: &App) -> bool {
        any_stations(cx)
    }
}

struct Equalizer;

impl Tool for Equalizer {
    fn label(&self) -> &'static str {
        "settings-equalizer"
    }

    fn icon(&self) -> &'static str {
        "icons/sliders-horizontal.svg"
    }

    fn route(&self) -> Option<Destination> {
        Some(Destination::Equalizer)
    }

    /// Lit on the equalizer alone, since it counts as part of Settings for every other item.
    fn on(&self, cx: &App) -> Option<bool> {
        Some(router::trail(cx).read(cx).current() == Destination::Equalizer)
    }
}

struct Back;

impl Tool for Back {
    fn label(&self) -> &'static str {
        "nav-back"
    }

    fn icon(&self) -> &'static str {
        "icons/chevron-left.svg"
    }

    fn enabled(&self, cx: &App) -> bool {
        router::trail(cx).read(cx).can_go_back()
    }

    fn press(&self, _window: &mut Window, cx: &mut App) {
        router::back(cx);
    }
}

struct Forward;

impl Tool for Forward {
    fn label(&self) -> &'static str {
        "nav-forward"
    }

    fn icon(&self) -> &'static str {
        "icons/chevron-right.svg"
    }

    fn enabled(&self, cx: &App) -> bool {
        router::trail(cx).read(cx).can_go_forward()
    }

    fn press(&self, _window: &mut Window, cx: &mut App) {
        router::forward(cx);
    }
}

/// Reloads the current page. The title bar draws it, since it turns while the page reloads.
struct Refresh;

impl Tool for Refresh {
    fn label(&self) -> &'static str {
        "app-refresh"
    }

    fn icon(&self) -> &'static str {
        "icons/refresh-cw.svg"
    }

    fn pressable(&self) -> bool {
        false
    }
}

struct Fullscreen;

impl Tool for Fullscreen {
    fn label(&self) -> &'static str {
        "player-fullscreen"
    }

    fn icon(&self) -> &'static str {
        "icons/maximize.svg"
    }

    fn press(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(Box::new(ToggleFullscreen), cx);
    }
}

/// Opens the always-on-top mini player window.
struct MiniPlayer;

impl Tool for MiniPlayer {
    fn label(&self) -> &'static str {
        "mini-player-new"
    }

    fn icon(&self) -> &'static str {
        "icons/picture-in-picture-2.svg"
    }

    fn press(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(Box::new(OpenMiniPlayer), cx);
    }
}

/// A tab of the right panel, shown only while the window has room for the panel.
struct Side(SideTab);

impl Tool for Side {
    fn label(&self) -> &'static str {
        match self.0 {
            SideTab::Lyrics => "lyrics-title",
            SideTab::Queue => "queue-title",
            SideTab::Members => "members-title",
            SideTab::Comments => "comments-title",
            SideTab::Friends => "friends-title",
        }
    }

    fn icon(&self) -> &'static str {
        match self.0 {
            SideTab::Lyrics => "icons/mic-vocal.svg",
            SideTab::Queue => "icons/list-music.svg",
            SideTab::Members => "icons/users-round-collaboration.svg",
            SideTab::Comments => "icons/message-circle.svg",
            SideTab::Friends => "icons/users-round.svg",
        }
    }

    /// Lyrics show while they are turned on, and comments only while the song playing can have
    /// any.
    fn present(&self, window: &Window, cx: &App) -> bool {
        let sonora = Sonora::global(cx);
        SidebarRight::available(window)
            && match self.0 {
                SideTab::Lyrics => sonora.settings.read(cx).lyrics_enabled(),
                SideTab::Comments => sonora.comments.read(cx).available(cx),
                SideTab::Queue | SideTab::Members | SideTab::Friends => true,
            }
    }

    fn on(&self, cx: &App) -> Option<bool> {
        let settings = Sonora::global(cx).settings.read(cx);
        Some(settings.sidebar_right_open() && settings.sidebar_right_tab() == self.0)
    }

    /// A friend's request or invitation waits while the panel that shows it is closed.
    fn awaited(&self, cx: &App) -> bool {
        self.0 == SideTab::Friends
            && self.on(cx) != Some(true)
            && Sonora::global(cx).friends.read(cx).awaited()
    }

    fn follows_fullscreen(&self) -> bool {
        false
    }

    fn press(&self, window: &mut Window, cx: &mut App) {
        match self.0 {
            SideTab::Lyrics => window.dispatch_action(Box::new(ToggleLyrics), cx),
            SideTab::Queue => window.dispatch_action(Box::new(ToggleQueue), cx),
            SideTab::Members => window.dispatch_action(Box::new(ShowMembers), cx),
            SideTab::Comments => window.dispatch_action(Box::new(ToggleComments), cx),
            SideTab::Friends => window.dispatch_action(Box::new(ToggleFriends), cx),
        }
    }
}

/// The Devices picker, which each bar draws itself since its menu has state. It shows once there
/// is something to connect to, and is lit while a session, a Jam or playback elsewhere is on.
struct Sessions;

impl Tool for Sessions {
    fn label(&self) -> &'static str {
        "player-devices"
    }

    fn icon(&self) -> &'static str {
        "icons/monitor-speaker.svg"
    }

    fn present(&self, _window: &Window, cx: &App) -> bool {
        let sonora = Sonora::global(cx);
        sonora.devices.read(cx).available() || sonora.listening.read(cx).available(cx)
    }

    fn follows_fullscreen(&self) -> bool {
        false
    }

    fn on(&self, cx: &App) -> Option<bool> {
        let sonora = Sonora::global(cx);
        let devices = sonora.devices.read(cx);
        let connect = devices.available();
        Some(
            sonora.listening.read(cx).room().is_some()
                || devices.plays_away()
                || (connect && devices.jam().is_some()),
        )
    }

    fn selects(&self) -> bool {
        false
    }

    fn pressable(&self) -> bool {
        false
    }
}

struct QuickSearch;

impl Tool for QuickSearch {
    fn label(&self) -> &'static str {
        "powerbar-title"
    }

    fn icon(&self) -> &'static str {
        "icons/rectangle-ellipsis.svg"
    }

    fn press(&self, window: &mut Window, cx: &mut App) {
        window.dispatch_action(Box::new(TogglePowerbar), cx);
    }
}

/// The account button, which the title bar draws itself since its menu has state. It stands for
/// the account in use, so it always takes full ink.
struct Account;

impl Tool for Account {
    fn label(&self) -> &'static str {
        "tool-account"
    }

    fn icon(&self) -> &'static str {
        "icons/circle-user-round.svg"
    }

    /// What the settings chose for the button. The icon shows instead when that has nothing to
    /// show: the logo while Offline is the source, and the picture for a guest or before the
    /// account is signed in. A Sonora account without a picture shows the face it gets everywhere.
    fn picture(&self, side: Pixels, cx: &App) -> Option<AnyElement> {
        let sonora = Sonora::global(cx);
        let session = sonora.session.read(cx);
        match sonora.settings.read(cx).account_icon() {
            AccountIcon::Person => None,
            AccountIcon::Sonora => sonora.account.read(cx).member().map(|member| {
                let who = Contributor {
                    id: member.page(),
                    name: member.name.clone(),
                    avatar: member.picture(),
                };
                jam::adder_face(&who, side * ACCOUNT_PICTURE)
            }),
            AccountIcon::Provider | AccountIcon::Profile if session.local_only() => None,
            AccountIcon::Provider => {
                let mark = ProviderMark::of(session.provider_slug()?);
                Some(
                    svg()
                        .path(icons::path(mark.logo()))
                        .size(side * ACCOUNT_LOGO * mark.evened())
                        .flex_none()
                        .text_color(cx.theme().foreground)
                        .into_any_element(),
                )
            }
            AccountIcon::Profile => match session.state() {
                SessionState::SignedIn(profile) if !session.guest() => {
                    let who = Contributor {
                        id: profile.page.clone().unwrap_or_else(|| profile.id.clone()),
                        name: profile.display_name.clone(),
                        avatar: profile.avatar.clone(),
                    };
                    Some(jam::adder_face(&who, side * ACCOUNT_PICTURE))
                }
                _ => None,
            },
        }
    }

    fn on(&self, _cx: &App) -> Option<bool> {
        Some(true)
    }

    fn selects(&self) -> bool {
        false
    }

    fn pressable(&self) -> bool {
        false
    }
}

/// A rule between two items, which a slot draws as a line rather than a button.
struct Separator;

impl Tool for Separator {
    fn label(&self) -> &'static str {
        "panels-separator"
    }

    fn icon(&self) -> &'static str {
        "icons/minus.svg"
    }

    fn pressable(&self) -> bool {
        false
    }
}
