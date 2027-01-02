use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Context, Entity, SharedString, Window, div};
use i18n::t;
use input::ShowMembers;
use music::connect::DeviceKind;
use state::{
    Account, DeviceNote, DevicePlace, DeviceRow, Devices, Item, Listening, Slot, Sonora, Variant,
};
use ui::{ActiveTheme as _, Menu, MenuItem, Picker, Popovers, Spin, Spinner, SubmenuState};

use crate::chrome::jam;
use crate::chrome::members::gathered;
use crate::chrome::panels;

/// The key of the button's popover among the popovers it belongs to.
const KEY: &str = "sessions";
/// How many faces the Members item shows, and how much of a small control each one fills.
const MEMBER_FACES: usize = 3;
const MEMBER_FACE: f32 = 0.7;

/// The Devices button a bar draws, for listening elsewhere and together: the listener's other devices,
/// the Jam when the provider has them, and Sonora Sessions on every streaming provider. It draws nothing
/// while there is neither another device nor a streaming provider.
pub(crate) struct SessionsButton {
    account: Entity<Account>,
    devices: Entity<Devices>,
    listening: Entity<Listening>,
    popovers: Popovers,
    /// The slot the button stands in and how it draws there.
    place: (Slot, Variant),
    /// The Spotify Jams submenu, kept between frames so it stays open under the pointer.
    jams: SubmenuState,
    /// Turns the button's icon while playback is being handed to another device.
    spin: Spin,
}

impl SessionsButton {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let account = Sonora::global(cx).account.clone();
        let devices = Sonora::global(cx).devices.clone();
        let listening = Sonora::global(cx).listening.clone();
        cx.observe(&account, |_, _, cx| cx.notify()).detach();
        cx.observe(&devices, |_, _, cx| cx.notify()).detach();
        cx.observe(&listening, |_, _, cx| cx.notify()).detach();

        Self {
            account,
            devices,
            listening,
            popovers: Popovers::default(),
            place: (Slot::Player, Variant::Compact),
            jams: SubmenuState::default(),
            spin: Spin::default(),
        }
    }

    /// The button drawn like the others `slot` holds, or `None` while there is nothing to
    /// connect to.
    pub fn in_slot(
        this: &Entity<Self>,
        slot: Slot,
        variant: Variant,
        window: &Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        if !panels::present(Item::Sessions, window, cx) {
            return None;
        }
        this.update(cx, |this, cx| {
            if this.place != (slot, variant) {
                this.place = (slot, variant);
                cx.notify();
            }
        });
        Some(this.clone().into_any_element())
    }

    /// Whether the button's menu is open.
    pub fn open(&self) -> bool {
        self.popovers.shows(KEY)
    }

    /// This computer, the devices of the provider and the listener's other Sonora apps, with the one that has
    /// playback marked. Choosing another one moves the music there.
    fn device_items(&self, cx: &App) -> Vec<MenuItem> {
        let rows = self.devices.read(cx).rows(cx);
        let item = |row: DeviceRow| {
            let key = match &row.place {
                DevicePlace::Here => SharedString::from("device-here"),
                DevicePlace::Device(id) => SharedString::from(format!("device-{id}")),
            };
            let name = row.name.unwrap_or_else(|| t!("devices-this-computer"));
            let item = MenuItem::new(key.clone(), name)
                .icon(icon(row.kind))
                .selected(row.current && !row.pending);
            let item = match row.pending {
                true => item.detail(t!("devices-connecting")).trailing(Spinner::new(
                    SharedString::from(format!("{key}-connecting")),
                )),
                false => item.when_some(row.note.map(told), MenuItem::detail),
            };
            match (row.reachable, row.current) {
                (true, _) => {
                    let devices = self.devices.clone();
                    let place = row.place;
                    item.on_click(move |_, _, cx| {
                        devices.update(cx, |devices, cx| devices.move_to(&place, cx));
                    })
                }
                (false, true) => item.on_click(closes),
                (false, false) => item.disabled(),
            }
        };
        rows.into_iter().map(item).collect()
    }

    /// The Spotify Jam's items, folded into one submenu so they do not crowd the session's.
    fn jam_item(&self, cx: &App) -> MenuItem {
        let state = self.devices.read(cx);
        let devices = self.devices.clone();
        let mut entries = Vec::new();
        match state.jam() {
            Some(jam) => {
                if let Some(link) = jam.link.clone() {
                    entries.push(
                        MenuItem::new("jam-code", t!("devices-jam-code-menu"))
                            .icon("icons/qr-code.svg")
                            .on_click({
                                let devices = devices.clone();
                                move |_, _, cx| {
                                    devices.update(cx, |devices, cx| devices.show_code(true, cx))
                                }
                            }),
                    );
                    entries.push(
                        MenuItem::new("jam-copy", t!("devices-jam-copy"))
                            .icon("icons/copy.svg")
                            .on_click(move |_, _, cx| jam::copy_link(&link, cx)),
                    );
                }
                entries.push(
                    MenuItem::new(
                        "jam-leave",
                        match jam.owner {
                            true => t!("devices-jam-end"),
                            false => t!("devices-jam-leave"),
                        },
                    )
                    .icon("icons/log-out.svg")
                    .on_click(move |_, _, cx| devices.update(cx, |devices, cx| devices.leave(cx))),
                );
            }
            None => {
                entries.push(
                    MenuItem::new("jam-start", t!("devices-jam-start"))
                        .icon("icons/users-round-collaboration.svg")
                        .on_click({
                            let devices = devices.clone();
                            move |_, _, cx| devices.update(cx, |devices, _| devices.start_jam())
                        }),
                );
                entries.push(
                    MenuItem::new("jam-join", t!("devices-jam-join"))
                        .icon("icons/link.svg")
                        .on_click(move |_, _, cx| {
                            devices.update(cx, |devices, cx| devices.show_join(true, cx))
                        }),
                );
            }
        }
        MenuItem::new("spotify-jams", t!("devices-spotify-jams"))
            .icon("icons/spotify.svg")
            .submenu(
                Menu::new("spotify-jams-menu")
                    .w(Picker::WIDE)
                    .items(entries),
                self.jams.clone(),
            )
    }

    /// Opens the Members panel, with the first faces of the people in the session or Jam at the
    /// end of the row. `None` while the listener is in neither.
    fn members_item(&self, window: &Window, cx: &App) -> Option<MenuItem> {
        let people = gathered(cx);
        if people.is_empty() {
            return None;
        }
        let theme = *cx.theme();
        let faces = jam::faces(
            &people,
            MEMBER_FACES,
            theme.metrics.control_small * MEMBER_FACE,
            0.,
            window,
            &theme,
        );
        Some(
            MenuItem::new("members", t!("members-title"))
                .icon("icons/user.svg")
                .trailing(faces)
                .on_click(|_, window, cx| window.dispatch_action(Box::new(ShowMembers), cx)),
        )
    }

    /// Starting or joining a Sonora Session, or what to do with the one the listener is in.
    fn session_items(&self, cx: &App) -> Vec<MenuItem> {
        let listening = self.listening.clone();
        let state = listening.read(cx);
        let Some(room) = state.room() else {
            return vec![
                MenuItem::new("session-start", t!("devices-session-start"))
                    .icon("icons/users-round-collaboration.svg")
                    .when(state.asking(), MenuItem::disabled)
                    .on_click({
                        let listening = listening.clone();
                        move |_, _, cx| listening.update(cx, |listening, cx| listening.start(cx))
                    }),
                MenuItem::new("session-join", t!("devices-session-join"))
                    .icon("icons/rectangle-ellipsis.svg")
                    .when(state.asking(), MenuItem::disabled)
                    .on_click(move |_, _, cx| {
                        listening.update(cx, |listening, cx| listening.show_join(true, cx))
                    }),
            ];
        };
        let friends = self.account.read(cx).member().map(|_| {
            MenuItem::new("session-friends", t!("friends-invite-menu"))
                .icon("icons/users-round.svg")
                .on_click(|_, _, cx| {
                    let friends = Sonora::global(cx).friends.clone();
                    friends.update(cx, |friends, cx| friends.show_invite(true, cx));
                })
        });
        let items = [
            MenuItem::new("session-code", t!("devices-session-code-menu"))
                .icon("icons/rectangle-ellipsis.svg")
                .on_click({
                    let listening = listening.clone();
                    move |_, _, cx| {
                        listening.update(cx, |listening, cx| listening.show_code(true, cx))
                    }
                }),
            MenuItem::new(
                "session-leave",
                match room.hosting() {
                    true => t!("devices-session-end"),
                    false => t!("devices-session-leave"),
                },
            )
            .icon("icons/log-out.svg")
            .on_click(move |_, _, cx| listening.update(cx, |listening, cx| listening.leave(cx))),
        ];
        friends.into_iter().chain(items).collect()
    }
}

impl Render for SessionsButton {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.devices.read(cx);
        let connect = state.available();
        let listening = self.listening.read(cx);
        if !connect && !listening.available(cx) {
            return div().into_any_element();
        }

        // An item of the submenu closes the whole menu with the pointer still over it, which
        // the submenu never hears of, so it would come back open the next time.
        if !self.popovers.shows(KEY) {
            self.jams.reset();
        }

        let theme = *cx.theme();
        let away = state.away_kind();
        let together = listening.room().is_some();
        let mut items = self.device_items(cx);
        if !items.is_empty() {
            items.push(MenuItem::separator("session-separator"));
        }
        if connect && state.jams() {
            items.push(self.jam_item(cx));
        }
        items.extend(self.members_item(window, cx));
        items.extend(self.session_items(cx));
        // an accent dot over the icon says a session or a Jam is under way, or that playback is on
        // another device
        let busy = together || state.jam().is_some_and(|_| connect) || away.is_some();
        let (slot, variant) = self.place;

        // while playback is handed to another device the button turns a loader, and otherwise
        // wears the icon of the device that plays
        let connecting = state.connecting().is_some();
        match connecting {
            true => self.spin.start(),
            false => self.spin.stop(),
        }
        let turn = self.spin.turn(window, cx);
        // the loader stays until it has sprung back to rest, so no device icon turns
        let glyph = match connecting || turn != 0. {
            true => "icons/loader-circle.svg",
            false => away.map_or("icons/monitor-speaker.svg", icon),
        };
        let id = SharedString::from(format!("{}-{KEY}", slot.id()));
        let face = panels::face(Item::Sessions, slot, variant, id, cx).icon(glyph);
        let button = panels::lit(Item::Sessions, slot, face, cx);
        Picker::button(KEY, &self.popovers, button)
            // the rail centres its icons, and the menu lines up with the side the slot is on
            .when(slot.stacks() && variant == Variant::Compact, |picker| {
                picker.self_center()
            })
            .when(
                slot.stacks() || matches!(slot, Slot::TitleStart | Slot::TitleCenter),
                Picker::left,
            )
            .when(busy, |picker| picker.status(theme.primary))
            .turned(turn)
            .width(Picker::WIDE)
            .items(items)
            .into_any_element()
    }
}

/// Picking the device that has the music already only closes the menu.
fn closes(_: &ClickEvent, _: &mut Window, _: &mut App) {}

fn told(note: DeviceNote) -> SharedString {
    match note {
        DeviceNote::Playing => t!("devices-playing"),
        DeviceNote::Sonora => t!("devices-sonora"),
        DeviceNote::SignedOut(provider) => t!("devices-signed-out", provider = provider),
        DeviceNote::OtherAccount(provider) => t!("devices-other-account", provider = provider),
        DeviceNote::Fixed => t!("devices-fixed"),
    }
}

fn icon(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Computer => "icons/monitor.svg",
        DeviceKind::Phone => "icons/smartphone.svg",
        DeviceKind::Tablet => "icons/tablet.svg",
        DeviceKind::Tv => "icons/tv.svg",
        DeviceKind::Speaker | DeviceKind::Console | DeviceKind::Car | DeviceKind::Other => {
            "icons/speaker.svg"
        }
    }
}
