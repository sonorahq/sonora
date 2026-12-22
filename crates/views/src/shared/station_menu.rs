use gpui::App;
use i18n::t;
use music::Track;
use state::{Listed, Sonora, station_pin};
use ui::{Menu, MenuItem};

use crate::shared::copy_text;
use crate::shared::local::{pick_path, save_path};
use crate::shared::menus::{pin_shell, sections};
use crate::shared::station_editor::{StationEdit, StationEditor};

/// The menu of a station: its pin on top, then tune in, open its website, copy its address,
/// change or remove it.
pub(crate) fn station_menu(listed: &Listed, cx: &App) -> Menu {
    let pin = station_pin(&listed.station.track());
    sections(pin_shell("station-menu", pin, cx), station_groups(listed))
}

/// The station menu's items in its groups, for a menu that adds its own beside them.
pub(crate) fn station_groups(listed: &Listed) -> Vec<Vec<MenuItem>> {
    let track = listed.station.track();
    let homepage = listed.station.website().map(str::to_owned);
    let address = listed.station.address.clone();
    let (changed, removed) = (listed.clone(), listed.clone());

    let mut heard = vec![
        MenuItem::new("station-play", t!("station-play"))
            .icon("icons/radio.svg")
            .on_click(move |_, _, cx| tune_all(&track, cx)),
    ];
    heard.extend(homepage.map(|homepage| {
        MenuItem::new("station-website", t!("station-website"))
            .icon("icons/link.svg")
            .on_click(move |_, _, cx| cx.open_url(&homepage))
    }));
    heard.push(
        MenuItem::new("station-copy", t!("station-copy-address"))
            .icon("icons/copy.svg")
            .on_click(move |_, _, cx| copy_text(address.clone(), "toast-link-copied", cx)),
    );
    let kept = vec![
        MenuItem::new("station-edit", t!("station-edit"))
            .icon("icons/pencil.svg")
            .on_click(move |_, window, cx| {
                StationEditor::open(StationEdit::Change(changed.clone()), window, cx);
            }),
        MenuItem::new("station-remove", t!("station-remove"))
            .icon("icons/trash-2.svg")
            .on_click(move |_, window, cx| {
                StationEditor::open(StationEdit::Delete(removed.clone()), window, cx);
            }),
    ];
    vec![heard, kept]
}

/// Tunes in to `station` with every station queued around it in the order the Radio page
/// lists them, so next and previous move along them.
pub(crate) fn tune_all(station: &Track, cx: &mut App) {
    let tracks = Sonora::global(cx).radio_stations.read(cx).tracks().to_vec();
    let index = tracks.iter().position(|track| track.id == station.id);
    let (tracks, index) = match index {
        Some(index) => (tracks, index),
        None => (vec![station.clone()], 0),
    };
    let playback = Sonora::global(cx).playback.clone();
    playback.update(cx, |playback, cx| playback.start(tracks, index, None, cx));
}

/// Asks for an `.m3u` or `.pls` file and adds every station it lists.
pub(crate) fn import(cx: &mut App) {
    let stations = Sonora::global(cx).radio_stations.clone();
    pick_path(
        false,
        "radio",
        move |path, cx| stations.update(cx, |stations, cx| stations.import(path, cx)),
        cx,
    );
}

/// Asks where to save the stations and writes them there as an `.m3u` file.
pub(crate) fn export(cx: &mut App) {
    let stations = Sonora::global(cx).radio_stations.clone();
    save_path(
        &format!("{}.m3u", t!("nav-radio")),
        "radio",
        move |path, cx| stations.update(cx, |stations, cx| stations.export(path, cx)),
        cx,
    );
}
