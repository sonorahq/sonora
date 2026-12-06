use std::net::IpAddr;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClipboardItem, Context, div};
use i18n::t;
use state::{SongApiStatus, Sonora};
use ui::{Button, Field, Form, Picker, Switch};

use super::{Group, SettingsView, Slot};

impl SettingsView {
    pub(super) fn song_api_group(&self) -> Group {
        Group::new("settings-group-song-api").rows([Slot::SongApi])
    }

    pub(super) fn song_api_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let api = Sonora::global(cx).song_api.clone();
        let enabled = api.read(cx).enabled();
        let status = match api.read(cx).status() {
            SongApiStatus::Stopped => t!("settings-song-api-status-stopped"),
            SongApiStatus::Starting => t!("settings-song-api-status-starting"),
            SongApiStatus::Running { address } => {
                t!(
                    "settings-song-api-status-running",
                    address = address.clone()
                )
            }
            SongApiStatus::Failed(error) => {
                t!("settings-song-api-status-failed", error = error.clone())
            }
        };

        let enable = self.row(
            t!("settings-song-api-enable"),
            Switch::new("song-api-enable", enabled)
                .name(t!("settings-song-api-enable"))
                .on_click(cx.listener(move |_, _, _, cx| {
                    api.update(cx, |api, cx| api.set_enabled(!enabled, cx));
                }))
                .into_any_element(),
        );

        let auto_start = self.settings.read(cx).song_api_auto_start();
        let startup = self.row(
            t!("settings-song-api-auto-start"),
            Switch::new("song-api-auto-start", auto_start)
                .name(t!("settings-song-api-auto-start"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_song_api_auto_start(!auto_start, cx)
                    });
                }))
                .into_any_element(),
        );

        let share_artwork = self.settings.read(cx).song_api_share_artwork();
        let artwork = self.row(
            t!("settings-song-api-share-artwork"),
            Switch::new("song-api-share-artwork", share_artwork)
                .name(t!("settings-song-api-share-artwork"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.update(cx, |settings, cx| {
                        settings.set_song_api_share_artwork(!share_artwork, cx)
                    });
                }))
                .into_any_element(),
        );

        let host = Form::new("song-api-host-form")
            .name(t!("settings-song-api-host"))
            .w(Picker::WIDE)
            .field(Field::new(&self.song_api_host, cx));
        let port = Form::new("song-api-port-form")
            .name(t!("settings-song-api-port"))
            .w(Picker::WIDE)
            .field(Field::new(&self.song_api_port, cx));
        let token = Form::new("song-api-token-form")
            .name(t!("settings-song-api-token"))
            .w(Picker::WIDE)
            .field(Field::new(&self.song_api_token, cx));
        let reveal_token = Button::new("song-api-token-reveal")
            .secondary()
            .small()
            .label(if self.song_api_token_revealed {
                t!("settings-song-api-hide-token")
            } else {
                t!("settings-song-api-show-token")
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.song_api_token_revealed = !this.song_api_token_revealed;
                let masked = !this.song_api_token_revealed;
                this.song_api_token
                    .update(cx, |input, cx| input.set_masked(masked, cx));
            }));
        let copy_token = Button::new("song-api-token-copy")
            .secondary()
            .small()
            .label(t!("common-copy"))
            .on_click(cx.listener(|this, _, _, cx| {
                let token = this.song_api_token.read(cx).text().to_owned();
                cx.write_to_clipboard(ClipboardItem::new_string(token));
            }));

        let host_row = self.row(t!("settings-song-api-host"), host.into_any_element());
        let port_row = self.row(t!("settings-song-api-port"), port.into_any_element());
        let token_row = self.row(
            t!("settings-song-api-token"),
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(token.into_any_element())
                .child(reveal_token)
                .child(copy_token)
                .into_any_element(),
        );

        let save = Button::new("song-api-save")
            .secondary()
            .small()
            .label(t!("common-save"))
            .on_click(cx.listener(|this, _, _, cx| this.save_song_api(cx)));
        let save = if self.song_api_external_change {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(save)
                .child(t!("settings-song-api-external-change"))
                .into_any_element()
        } else {
            save.into_any_element()
        };

        let status_row = self.row(
            t!("settings-song-api-status"),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(status)
                .into_any_element(),
        );

        let (rest_url, websocket_url, rest_copy_url, websocket_copy_url) =
            self.song_api_urls(cx);
        let rest_copy = Button::new("song-api-copy-rest")
            .secondary()
            .small()
            .label(t!("common-copy"))
            .on_click(cx.listener({
                let url = rest_copy_url.clone();
                move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            }));
        let websocket_copy = Button::new("song-api-copy-websocket")
            .secondary()
            .small()
            .label(t!("common-copy"))
            .on_click(cx.listener({
                let url = websocket_copy_url.clone();
                move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            }));

        let endpoints = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(t!("settings-song-api-rest-url"))
                            .child("  ")
                            .child(rest_url),
                    )
                    .child(rest_copy),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(t!("settings-song-api-websocket-url"))
                            .child("  ")
                            .child(websocket_url),
                    )
                    .child(websocket_copy),
            );

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(enable)
            .child(startup)
            .child(artwork)
            .child(status_row)
            .child(host_row)
            .child(port_row)
            .child(token_row)
            .child(save)
            .child(endpoints)
            .into_any_element()
    }

    /// Reloads untouched fields from settings while keeping any text the user has edited.
    ///
    /// Each initial value is the clean baseline for its draft. It advances only while that
    /// field is untouched, so repeated reloads cannot accidentally make an unsaved draft clean.
    pub(super) fn song_api_settings_changed(&mut self, cx: &mut Context<Self>) {
        let (host, port, token) = {
            let settings = self.settings.read(cx);
            (
                settings.song_api_host().to_owned(),
                settings.song_api_port().to_string(),
                settings.song_api_token().to_owned(),
            )
        };

        let host_draft = self.song_api_host.read(cx).text().trim().to_owned();
        let host_edited = host_draft != self.song_api_host_initial.trim();
        if host != self.song_api_host_initial {
            if !host_edited {
                self.song_api_host
                    .update(cx, |input, cx| input.set_text(host.clone(), cx));
                self.song_api_host_initial = host;
            } else {
                self.song_api_external_change = true;
            }
        }

        let port_draft = self.song_api_port.read(cx).text().trim().to_owned();
        let port_edited = port_draft != self.song_api_port_initial.trim();
        if port != self.song_api_port_initial {
            if !port_edited {
                self.song_api_port
                    .update(cx, |input, cx| input.set_text(port.clone(), cx));
                self.song_api_port_initial = port;
            } else {
                self.song_api_external_change = true;
            }
        }

        let token_draft = self.song_api_token.read(cx).text().to_owned();
        let token_edited = token_draft != self.song_api_token_initial;
        if token != self.song_api_token_initial {
            if !token_edited {
                self.song_api_token
                    .update(cx, |input, cx| input.set_text(token.clone(), cx));
                self.song_api_token_initial = token;
            } else {
                self.song_api_external_change = true;
            }
        }

        cx.notify();
    }

    fn save_song_api(&mut self, cx: &mut Context<Self>) {
        let (saved_host, saved_port, saved_token) = {
            let saved = self.settings.read(cx);
            (
                saved.song_api_host().to_owned(),
                saved.song_api_port().to_string(),
                saved.song_api_token().to_owned(),
            )
        };
        let host_draft = self.song_api_host.read(cx).text().trim().to_owned();
        let port_draft = self.song_api_port.read(cx).text().trim().to_owned();
        let token_draft = self.song_api_token.read(cx).text().to_owned();

        // The same per-field dirty checks used during reload decide what Save should keep.
        let host_edited = host_draft != self.song_api_host_initial.trim();
        let port_edited = port_draft != self.song_api_port_initial.trim();
        let token_edited = token_draft != self.song_api_token_initial;
        let host = if host_edited { host_draft } else { saved_host };
        let port_text = if port_edited { port_draft } else { saved_port };
        let token = if token_edited { token_draft } else { saved_token };
        let valid_host = host.parse::<IpAddr>().is_ok();
        let port = port_text.parse::<u16>().ok().filter(|port| *port != 0);

        self.song_api_host
            .update(cx, |input, cx| input.set_invalid(!valid_host, cx));
        self.song_api_port
            .update(cx, |input, cx| input.set_invalid(port.is_none(), cx));

        let Some(port) = port else {
            return;
        };
        if !valid_host {
            return;
        }

        self.song_api_host_initial = host.clone();
        self.song_api_port_initial = port.to_string();
        self.song_api_token_initial = token.clone();
        self.song_api_external_change = false;
        self.song_api_host
            .update(cx, |input, cx| input.set_text(host.clone(), cx));
        self.song_api_port
            .update(cx, |input, cx| input.set_text(port.to_string(), cx));
        self.song_api_token
            .update(cx, |input, cx| input.set_text(token.clone(), cx));

        self.settings.update(cx, |settings, cx| {
            settings.set_song_api_config(host, port, token, cx);
        });
    }

    /// Builds visible and copyable endpoint URLs from the saved listener configuration.
    fn song_api_urls(&self, cx: &App) -> (String, String, String, String) {
        let settings = self.settings.read(cx);
        let typed_host = settings.song_api_host().trim();
        let host = match typed_host.parse::<IpAddr>() {
            Ok(ip) if ip.is_unspecified() && ip.is_ipv6() => "[::1]".to_owned(),
            Ok(ip) if ip.is_unspecified() => "127.0.0.1".to_owned(),
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            Ok(ip) => ip.to_string(),
            Err(_) => "127.0.0.1".to_owned(),
        };
        let port = settings.song_api_port();
        let token = settings.song_api_token().to_owned();
        let rest = format!("http://{host}:{port}/api/v1/current");
        let websocket = format!("ws://{host}:{port}/ws");
        let token_query = if token.is_empty() {
            String::new()
        } else {
            format!("?token={}", encode_query_component(&token))
        };
        (
            rest.clone(),
            websocket.clone(),
            format!("{rest}{token_query}"),
            format!("{websocket}{token_query}"),
        )
    }
}

fn encode_query_component(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}
