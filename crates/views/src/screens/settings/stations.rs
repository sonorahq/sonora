use gpui::accesskit::Role;
use gpui::prelude::*;
use gpui::{AnyElement, Context, SharedString, div};
use i18n::t;
use router::{Destination, SettingsPage, navigate};
use state::{Listed, Sonora};
use ui::{ActiveTheme as _, Artwork, Button, Label, Text};

use super::{Group, SettingsView, Slot};
use crate::shared::row_button::RowButton as _;
use crate::shared::station_editor::{StationEdit, StationEditor};
use crate::shared::station_menu::{export, import};

impl SettingsView {
    pub(super) fn radio_stations_groups(&self) -> Vec<Group> {
        vec![Group::untitled().rows([Slot::Stations])]
    }

    /// The row that opens the radio stations page, saying how many stations there are.
    pub(super) fn radio_link_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = Sonora::global(cx).radio_stations.read(cx).stations().len();
        let value = match count {
            0 => t!("settings-radio-stations-none"),
            count => t!("count-stations", count = count),
        };

        Button::new("radio-stations")
            .label(t!("settings-radio-stations"))
            .detail(value)
            .drill(cx)
            .on_click(|_, _, cx| navigate(Destination::Settings(SettingsPage::RadioStations), cx))
            .into_any_element()
    }

    /// The radio stations page's list: one row per station with its edit and remove buttons,
    /// then the buttons that add a station, import a list of them or export them all.
    pub(super) fn stations(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = *cx.theme();
        let stations = Sonora::global(cx).radio_stations.read(cx);
        let listed = stations.stations();
        let failed = stations.error().is_some();

        let count = listed.len();
        let items = listed
            .iter()
            .enumerate()
            .map(|(index, listed)| Self::station_item((index, count), listed, cx))
            .collect::<Vec<_>>();
        let list = (!items.is_empty()).then(|| {
            div()
                .id("settings-stations")
                .role(Role::List)
                .aria_label(t!("settings-radio-stations"))
                .flex()
                .flex_col()
                .children(items)
        });
        let empty = list.is_none().then(|| {
            let note = match failed {
                true => t!("stations-not-loaded"),
                false => t!("settings-radio-stations-none"),
            };
            Label::new(note)
                .spoken("settings-stations-empty")
                .flex()
                .items_center()
                .h(theme.metrics.list_row)
                .text_color(theme.muted_foreground)
        });

        let export = (count > 0).then(|| {
            Button::new("settings-export-stations")
                .label(t!("stations-export"))
                .icon("icons/upload.svg")
                .small()
                .outline()
                .on_click(|_, _, cx| export(cx))
        });

        div()
            .flex()
            .flex_col()
            .children(list)
            .children(empty)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .flex_wrap()
                    .min_h(theme.metrics.list_row)
                    .child(
                        Button::new("settings-new-station")
                            .label(t!("station-create"))
                            .icon("icons/plus.svg")
                            .small()
                            .primary()
                            .on_click(|_, window, cx| {
                                StationEditor::open(StationEdit::Create, window, cx)
                            }),
                    )
                    .child(
                        Button::new("settings-import-stations")
                            .label(t!("stations-import"))
                            .icon("icons/file-music.svg")
                            .small()
                            .outline()
                            .on_click(|_, _, cx| import(cx)),
                    )
                    .children(export),
            )
            .into_any_element()
    }

    /// One station, placed by its index and the list's length: its logo, name and host, with
    /// the buttons that change it and remove it.
    fn station_item(
        (index, count): (usize, usize),
        listed: &Listed,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *cx.theme();
        let key = listed.key();
        let station = &listed.station;
        let host = music::stations::host(&station.address).map(str::to_owned);
        let (changed, removed) = (listed.clone(), listed.clone());

        div()
            .id(SharedString::from(format!("settings-station-{key}")))
            .role(Role::ListItem)
            .aria_label(SharedString::from(station.name.clone()))
            .aria_position_in_set(index + 1)
            .aria_size_of_set(count)
            .flex()
            .items_center()
            .gap_3()
            .h(theme.metrics.list_row)
            .child(
                Artwork::new(station.artwork().map(str::to_owned))
                    .size(theme.metrics.table_thumb)
                    .corner_radius(theme.radius)
                    .fallback("icons/radio.svg")
                    .flex_none(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(ui::ClippedText::new("name", station.name.clone())),
                    )
                    .children(host.map(|host| {
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(theme.text(Text::Small))
                            .text_color(theme.muted_foreground)
                            .child(ui::ClippedText::new("host", host))
                    })),
            )
            .child(
                Button::new(SharedString::from(format!("edit-station-{key}")))
                    .ghost()
                    .icon("icons/pencil.svg")
                    .size_8()
                    .px_0()
                    .flex_none()
                    .tooltip("station-edit")
                    .tint(theme.muted_foreground)
                    .on_click(move |_, window, cx| {
                        StationEditor::open(StationEdit::Change(changed.clone()), window, cx)
                    }),
            )
            .child(
                Button::new(SharedString::from(format!("remove-station-{key}")))
                    .ghost()
                    .icon("icons/trash-2.svg")
                    .size_8()
                    .px_0()
                    .flex_none()
                    .tooltip("station-remove")
                    .tint(theme.muted_foreground)
                    .on_click(move |_, window, cx| {
                        StationEditor::open(StationEdit::Delete(removed.clone()), window, cx)
                    }),
            )
            .into_any_element()
    }
}
