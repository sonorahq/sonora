use gpui::prelude::*;
use gpui::{Context, ElementId, Hsla};
use router::NavEntry;
use state::AppSettings;
use ui::Button;

/// A navigation row as the sidebars draw it: a ghost button with its label at the start, in
/// `tint`, that takes `accent` while hovered or pressed and lets it fade once the pointer
/// leaves. The caller adds the icon and lights the row it considers current with
/// `.lit(true, accent)`.
pub(crate) fn nav_row(
    id: impl Into<ElementId>,
    key: &'static str,
    tint: Hsla,
    accent: Hsla,
) -> Button {
    Button::new(id)
        .ghost()
        .label(i18n::lookup(key, None))
        .tint(tint)
        .gap_2p5()
        .justify_start()
        .lit(false, accent)
        .active(move |style| style.bg(accent))
}

/// A navigation row reduced to its icon, named by a tooltip beside it.
pub(crate) fn nav_icon(
    id: impl Into<ElementId>,
    key: &'static str,
    icon: &'static str,
    tint: Hsla,
    accent: Hsla,
) -> Button {
    Button::new(id)
        .ghost()
        .icon(icon)
        .tooltip_trailing(key)
        .tint(tint)
        // Its fill hugs the icon rather than spanning the rail.
        .self_center()
        .lit(false, accent)
        .active(move |style| style.bg(accent))
}

/// Whether the listener keeps `entry` in the sidebar. An optional row shows once they add it,
/// any other until they hide it.
pub(crate) fn entry_shown(entry: NavEntry, settings: &AppSettings) -> bool {
    match entry.optional() {
        true => settings.nav_added(entry.id()),
        false => settings.nav_shown(entry.id()),
    }
}

/// Whether the app offers `entry` at all. New Releases exists only while the provider can list
/// the releases of followed artists, and New only while it has a page of what is new, so the
/// sidebar and the settings never name them otherwise.
pub(crate) fn entry_offered(entry: NavEntry, cx: &gpui::App) -> bool {
    match entry {
        NavEntry::New => {
            let session = state::Sonora::global(cx).session.read(cx);
            session.capabilities().new_feed && !session.local_only()
        }
        NavEntry::Releases => {
            let session = state::Sonora::global(cx).session.read(cx);
            session.capabilities().new_releases && !session.local_only()
        }
        _ => true,
    }
}

/// Whether the sidebar draws `entry` now. Radio has nothing to show without `stations`, so it
/// waits for the first one even when the listener keeps it.
pub(crate) fn entry_present(entry: NavEntry, settings: &AppSettings, stations: bool) -> bool {
    entry_shown(entry, settings) && (entry != NavEntry::Radio || stations)
}

/// Shows or hides `entry` in the sidebar, the counterpart of `entry_shown`.
pub(crate) fn set_entry_shown(
    entry: NavEntry,
    shown: bool,
    settings: &mut AppSettings,
    cx: &mut Context<AppSettings>,
) {
    match entry.optional() {
        true => settings.set_nav_added(entry.id(), shown, cx),
        false => settings.set_nav_shown(entry.id(), shown, cx),
    }
}

/// Whether there is any radio station to play, which brings Radio into the sidebar.
pub(crate) fn any_stations(cx: &gpui::App) -> bool {
    state::Sonora::global(cx).radio_stations.read(cx).any()
}
