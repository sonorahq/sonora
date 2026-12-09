use gpui::prelude::*;
use gpui::{AnyElement, ClipboardItem, Context, SharedString, div};
use i18n::t;
use state::phone;
use ui::{ActiveTheme as _, Button, Label};

use super::Row;
use super::{Group, SettingsView, Slot};

impl SettingsView {
    /// The phone group: the code and address the Sonora phone app is paired with. The address
    /// row stands only once there is a code, since no phone is answered before that.
    pub(super) fn phone_groups(&self) -> Vec<Group> {
        let mut slots = vec![Slot::PhoneCode];
        if phone::code().is_some() {
            slots.push(Slot::PhoneAddress);
        }
        vec![Group::new("settings-group-phone").rows(slots)]
    }

    /// The pairing code with a button that copies it, or the button that makes one.
    pub(super) fn phone_code_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let control = match phone::code() {
            Some(code) => div()
                .flex()
                .items_center()
                .gap_3()
                .child(Label::new(SharedString::from(code.clone())).spoken("phone-code"))
                .child(
                    Button::new("phone-code-copy")
                        .label(t!("common-copy"))
                        .small()
                        .outline()
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                        })),
                ),
            None => div().child(
                Button::new("phone-code-make")
                    .label(t!("settings-phone-pair"))
                    .small()
                    .outline()
                    .on_click(cx.listener(|_, _, _, cx| {
                        phone::code_or_new();
                        cx.notify();
                    })),
            ),
        };
        Row::new(t!("settings-phone-code"), control)
            .detail(t!("settings-phone-code-detail"))
            .into_any_element()
    }

    /// Where the phone finds this computer: its address on the local network and the port.
    pub(super) fn phone_address_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let address = phone::address().map_or_else(
            || t!("settings-phone-no-network"),
            |address| SharedString::from(format!("{address}:{}", phone::PORT)),
        );
        Row::new(
            t!("settings-phone-address"),
            Label::new(address)
                .spoken("phone-address")
                .text_color(theme.muted_foreground),
        )
        .detail(t!("settings-phone-address-detail"))
        .into_any_element()
    }
}
