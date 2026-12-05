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

        let host_row = self.row(t!("settings-song-api-host"), host.into_any_element());
        let port_row = self.row(t!("settings-song-api-port"), port.into_any_element());
        let token_row = self.row(t!("settings-song-api-token"), token.into_any_element());

        let save = Button::new("song-api-save")
            .secondary()
            .small()
            .label(t!("common-save"))
            .on_click(cx.listener(|this, _, _, cx| this.save_song_api(cx)));

        let status_row = self.row(
            t!("settings-song-api-status"),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(status)
                .into_any_element(),
        );

        let (rest_url, websocket_url) = self.song_api_urls(cx);
        let rest_copy = Button::new("song-api-copy-rest")
            .secondary()
            .small()
            .label(t!("common-copy"))
            .on_click(cx.listener({
                let url = rest_url.clone();
                move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                }
            }));
        let websocket_copy = Button::new("song-api-copy-websocket")
            .secondary()
            .small()
            .label(t!("common-copy"))
            .on_click(cx.listener({
                let url = websocket_url.clone();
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

    fn save_song_api(&mut self, cx: &mut Context<Self>) {
        let host = self.song_api_host.read(cx).text().trim().to_owned();
        let port_text = self.song_api_port.read(cx).text().trim().to_owned();
        let token = self.song_api_token.read(cx).text().to_owned();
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

        self.settings.update(cx, |settings, cx| {
            settings.set_song_api_config(host, port, token, cx);
        });
    }

    fn song_api_urls(&self, cx: &App) -> (String, String) {
        let typed_host = self.song_api_host.read(cx).text().trim().to_owned();
        let host = match typed_host.parse::<IpAddr>() {
            Ok(ip) if ip.is_unspecified() && ip.is_ipv6() => "[::1]".to_owned(),
            Ok(ip) if ip.is_unspecified() => "127.0.0.1".to_owned(),
            Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
            Ok(ip) => ip.to_string(),
            Err(_) => "127.0.0.1".to_owned(),
        };
        let port = self.song_api_port.read(cx).text().trim().to_owned();
        let token = self.song_api_token.read(cx).text().to_owned();
        let token_query = if token.is_empty() {
            String::new()
        } else {
            format!("?token={}", encode_query_component(&token))
        };
        let rest = format!("http://{host}:{port}/api/v1/current{token_query}");
        let websocket = format!("ws://{host}:{port}/ws{token_query}");
        (rest, websocket)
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
