use gpui::prelude::*;
use gpui::{AnyElement, App, Context};
use i18n::t;
use state::{ConnectName, Sonora};
use ui::{Field, Form, MenuItem, Picker, Switch};

use super::Row;
use super::{Group, SettingsView, Slot};

const CONNECT_NAME: &str = "spotify-connect-name";

impl SettingsView {
    /// The device list group, left out while the signed-in provider has no device list: Spotify
    /// Connect, whose name rows only stand while Sonora lists itself, which it leaves to Soloist
    /// while that plays, Jellyfin's remote control, named by the sign-in, or YouTube's Cast devices,
    /// which never list Sonora at all.
    pub(super) fn connect_groups(&self, cx: &App) -> Vec<Group> {
        if !Sonora::global(cx).devices.read(cx).supported() {
            return Vec::new();
        }
        if jellyfin(cx) {
            return vec![Group::new("settings-group-jellyfin-remote").rows([Slot::SpotifyConnect])];
        }
        if youtube(cx) {
            return vec![Group::new("settings-group-youtube-cast").rows([Slot::SpotifyConnect])];
        }

        let settings = self.settings.read(cx);
        let mut slots = vec![Slot::SpotifyConnect];
        if settings.spotify_connect() && !self.soloist_plays(cx) {
            slots.push(Slot::SpotifyConnectName);
            if settings.spotify_connect_name() == ConnectName::Custom {
                slots.push(Slot::SpotifyConnectCustom);
            }
        }
        vec![Group::new("settings-group-spotify-connect").rows(slots)]
    }

    /// The switch of Sonora Remote, by which the devices of a Sonora account share one playback. It stands only while
    /// somebody is signed in to one.
    pub(super) fn sonora_remote_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).sonora_remote();
        Row::switch(
            t!("settings-sonora-remote"),
            Switch::new("sonora-remote", on).on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_sonora_remote(!on, cx));
            })),
        )
        .into_any_element()
    }

    /// The switch that lists this app on the account's devices. Soloist is always listed while it
    /// plays, so the switch is locked on then and an info mark says why.
    pub(super) fn spotify_connect_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let soloist = self.soloist_plays(cx);
        let on = self.settings.read(cx).spotify_connect();

        let label = match () {
            () if jellyfin(cx) => t!("settings-jellyfin-remote"),
            () if youtube(cx) => t!("settings-youtube-cast"),
            () => t!("settings-spotify-connect"),
        };
        Row::switch(
            label,
            Switch::new("spotify-connect", on || soloist)
                .disabled(soloist)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings
                        .update(cx, |settings, cx| settings.set_spotify_connect(!on, cx));
                })),
        )
        .disabled(soloist)
        .when(soloist, |row| {
            row.detail(t!("settings-spotify-connect-soloist"))
        })
        .into_any_element()
    }

    pub(super) fn spotify_connect_name_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.settings.read(cx).spotify_connect_name();

        let picker = Picker::new(
            CONNECT_NAME,
            &self.popovers,
            i18n::lookup(chosen.key(), None),
        )
        .width(Picker::NARROW)
        .items(ConnectName::ALL.map(|name| {
            MenuItem::new(name.id(), i18n::lookup(name.key(), None))
                .selected(name == chosen)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_spotify_connect_name(name, cx)
                    });
                    cx.notify();
                }))
        }));

        Row::picker(t!("settings-spotify-connect-name"), picker).into_any_element()
    }

    pub(super) fn spotify_connect_custom_row(&self, cx: &App) -> AnyElement {
        Row::new(
            t!("settings-spotify-connect-custom"),
            Form::new("settings-spotify-connect-form")
                .w(Picker::WIDE)
                .field(Field::new(&self.connect_name, cx)),
        )
        .into_any_element()
    }
}

/// Whether the signed-in provider is Jellyfin, whose device list is its remote control and
/// takes its device name from the sign-in.
pub(super) fn jellyfin(cx: &App) -> bool {
    Sonora::global(cx)
        .session
        .read(cx)
        .provider_slug()
        .is_some_and(|slug| music::credentials::kind(slug) == "jellyfin")
}

/// Whether the signed-in provider is YouTube, whose device list is the Cast devices on the
/// network that playback can be handed to.
pub(super) fn youtube(cx: &App) -> bool {
    Sonora::global(cx).session.read(cx).provider_slug() == Some("youtube")
}
