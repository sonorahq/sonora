use gpui::div;
use gpui::prelude::*;
use gpui::{AnyElement, App, Context, Window};
use i18n::t;
use state::{Outcome, Sonora, Toasts};
use ui::{ActiveTheme as _, Button, Field, Form, Picker, Switch};

use super::Row;
use super::{Group, SettingsView, Slot};
use crate::shared::row_button::RowButton as _;

impl SettingsView {
    /// The Discord page: the status drawn as Discord shows it, changed by clicking its parts,
    /// then the choices the card cannot show as chips under it, and while covers are uploaded,
    /// which cover server takes them. The switch that turns the status on stands at the page's
    /// title. While the status is off the card stays, dimmed, and the rest leaves, since it
    /// shapes a status nobody sees. The address row stands only while the official server is off.
    pub(super) fn discord_groups(&self, cx: &App) -> Vec<Group> {
        let settings = self.settings.read(cx);
        let on = settings.discord_presence();
        let upload = on && settings.discord_upload_covers();
        let own = upload && !settings.discord_cover_official();
        vec![
            Group::untitled()
                .rows([Slot::Discord])
                .rows(on.then_some(Slot::DiscordOptions))
                .rows(upload.then_some(Slot::DiscordCoverOfficial))
                .rows(own.then_some(Slot::DiscordCoverServer)),
        ]
    }

    pub(super) fn discord_cover_official_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).discord_cover_official();
        Row::switch(
            t!("settings-discord-cover-official"),
            Switch::new("discord-cover-official", on).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_discord_cover_official(!on, cx)
                    });
                    // turning the official server off is asking for an address, so the field
                    // that takes it gets the keys
                    if on {
                        this.cover_server
                            .update(cx, |input, cx| input.focus(window, cx));
                    }
                },
            )),
        )
        .into_any_element()
    }

    /// The address of the listener's own cover server and the button that saves it. The field
    /// is compact and the button small, so the two stand the same height. On a narrow page the
    /// field narrows and the label stays whole.
    pub(super) fn discord_cover_server_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let save = Button::new("discord-cover-server-save")
            .flex_none()
            .secondary()
            .small()
            .label(t!("common-save"))
            .on_click(cx.listener(|this, _, _, cx| this.save_cover_server(cx)));

        Row::new(
            t!("common-server-address"),
            div().flex_1().min_w_0().flex().justify_end().child(
                Form::new("settings-discord-cover-server-form")
                    .flex_1()
                    .min_w_0()
                    .max_w(Picker::WIDE)
                    .field(Field::new(&self.cover_server, cx).end(save))
                    .on_submit(cx.listener(|this, _, _, cx| this.save_cover_server(cx))),
            ),
        )
        .yielding()
        .into_any_element()
    }

    /// Keeps the address typed in the field as the listener's own cover server.
    fn save_cover_server(&mut self, cx: &mut Context<Self>) {
        let typed = self.cover_server.read(cx).text().trim().to_owned();
        if typed.is_empty() {
            return Toasts::show(Outcome::Info, "toast-cover-server-empty", cx);
        }
        self.settings.update(cx, |settings, cx| {
            settings.set_discord_cover_server(typed, cx)
        });
        Toasts::show(Outcome::Done, "toast-cover-server-saved", cx);
    }

    /// The switch at the Discord page's title that puts the playing track on the profile.
    pub(super) fn discord_switch(&self, cx: &mut Context<Self>) -> AnyElement {
        let on = self.settings.read(cx).discord_presence();

        Switch::new("discord", on)
            .name(t!("settings-discord"))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings
                    .update(cx, |settings, cx| settings.set_discord_presence(!on, cx));
            }))
            .into_any_element()
    }

    /// The status card, whose name, badge and buttons change where they stand.
    pub(super) fn discord_card(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        super::preview::discord::preview(&self.previews.discord, self, window, cx)
    }

    /// The choices about the status that the card cannot show, one chip each: whether it stays
    /// while paused, whether it hides the track, whether it names the album, where its art comes
    /// from, and whether it steps aside for Spotify's own while Sonora plays as a Spotify device.
    pub(super) fn discord_options(&self, cx: &mut Context<Self>) -> AnyElement {
        let settings = self.settings.read(cx);
        let paused = settings.discord_show_paused();
        let hidden = settings.discord_without_details();
        let album = settings.discord_show_album();
        let upload = settings.discord_upload_covers();
        let local = settings.artwork_for_local_files();
        let quiet = settings.discord_hide_on_connect();
        let hide_spotify = settings.discord_hide_on_spotify();
        let spotify = Sonora::global(cx).session.read(cx).provider_slug() == Some("spotify");
        // the Connect choice only means something while Spotify is signed in and listed as a device
        let connect = !hide_spotify
            && settings.spotify_connect()
            && Sonora::global(cx).devices.read(cx).supported()
            && !super::connect::jellyfin(cx)
            && !super::connect::youtube(cx);

        let option =
            |id: &'static str, icon: &'static str, key: &'static str, on: bool, cx: &App| {
                Button::new(id)
                    .icon(icon)
                    .chip(i18n::lookup(key, None), None, on, cx)
                    .tooltip(format!("{key}-detail"))
            };
        let shown = [
            option(
                "discord-show-paused",
                "icons/pause.svg",
                "settings-discord-show-paused",
                paused,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_show_paused(!paused, cx)
                });
            })),
            option(
                "discord-anonymous",
                "icons/lock.svg",
                "settings-discord-anonymous",
                hidden,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_without_details(!hidden, cx)
                });
            })),
            option(
                "discord-show-album",
                "icons/disc-3.svg",
                "settings-discord-show-album",
                album,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_show_album(!album, cx)
                });
            })),
            option(
                "discord-upload-covers",
                "icons/image.svg",
                "settings-discord-upload-covers",
                upload,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_upload_covers(!upload, cx)
                });
            })),
            option(
                "artwork-for-local-files",
                "icons/file-music.svg",
                "settings-artwork-for-local-files",
                local,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_artwork_for_local_files(!local, cx)
                });
            })),
        ];
        let hide_spotify_chip = spotify.then(|| {
            option(
                "discord-hide-on-spotify",
                "icons/spotify.svg",
                "settings-discord-hide-on-spotify",
                hide_spotify,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_hide_on_spotify(!hide_spotify, cx)
                });
            }))
        });
        let quiet = connect.then(|| {
            option(
                "discord-hide-on-connect",
                "icons/speaker.svg",
                "settings-discord-hide-on-connect",
                quiet,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.set_discord_hide_on_connect(!quiet, cx)
                });
            }))
        });

        div()
            .flex()
            .items_center()
            .gap_2()
            .children(shown.into_iter().chain(hide_spotify_chip).chain(quiet))
            .flex_wrap()
            .pt(cx.theme().metrics.pad)
            .into_any_element()
    }
}
