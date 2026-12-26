use std::borrow::Cow;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::Result;
use gpui::{AssetSource, SharedString};

pub const BASE: &str = "lucide";
pub const SAMPLES: &[&str] = &["house", "heart-filled", "play-filled", "shuffle", "search"];

const SHARED: &str = "common";
const KIND: &str = ".svg";

include!(concat!(env!("OUT_DIR"), "/packs.rs"));

/// For each pack in `PACKS`, the icon it draws for each of `NAMES`.
type Chased = Box<[Box<[Option<&'static Icon>]>]>;

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
/// Every pack's icon for each name: its own, else the shared one, else the base pack's. Built
/// once, so a lookup is one search of `NAMES` whatever pack is active.
static CHASED: OnceLock<Chased> = OnceLock::new();
/// The title of each pack in `PACKS`, so drawing a pack's name allocates nothing.
static TITLES: OnceLock<Box<[SharedString]>> = OnceLock::new();

pub struct Icon {
    pub name: &'static str,
    pub path: &'static str,
    pub bytes: &'static [u8],
}

pub struct Pack {
    pub id: &'static str,
    start: usize,
    end: usize,
}

impl Pack {
    pub fn title(&self) -> SharedString {
        let titles = TITLES.get_or_init(|| PACKS.iter().map(|pack| titled(pack.id)).collect());
        titles.get(at(self)).cloned().unwrap_or_default()
    }

    pub fn icons(&self) -> &'static [Icon] {
        &ICONS[self.start..self.end]
    }

    pub fn icon(&self, name: &str) -> Option<&'static Icon> {
        let icons = self.icons();
        let at = icons.binary_search_by(|icon| icon.name.cmp(name)).ok()?;
        icons.get(at)
    }
}

pub fn packs() -> impl Iterator<Item = &'static Pack> {
    PACKS.iter().filter(|pack| pack.id != SHARED)
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    packs().find(|pack| pack.id == id)
}

pub fn active() -> &'static Pack {
    let at = ACTIVE.load(Ordering::Relaxed);
    PACKS.get(at).unwrap_or(&PACKS[0])
}

pub fn set(id: &str) {
    let chosen = PACKS
        .iter()
        .position(|pack| pack.id == id && pack.id != SHARED)
        .or_else(|| PACKS.iter().position(|pack| pack.id == BASE))
        .unwrap_or_default();

    ACTIVE.store(chosen, Ordering::Relaxed);
}

static MIRRORED: AtomicBool = AtomicBool::new(false);

/// Turns the icons that point along the reading direction around, for a right-to-left layout.
pub fn set_mirrored(mirrored: bool) {
    MIRRORED.store(mirrored, Ordering::Relaxed);
}

pub fn path(icon: impl AsRef<str>) -> SharedString {
    let icon = match MIRRORED.load(Ordering::Relaxed) {
        true => opposite(icon.as_ref()),
        false => icon.as_ref(),
    };
    shown_at(ACTIVE.load(Ordering::Relaxed), icon)
}

/// The icon pointing the other way, for an arrow that follows the reading direction.
fn opposite(icon: &str) -> &str {
    match icon {
        "icons/chevron-left.svg" => "icons/chevron-right.svg",
        "icons/chevron-right.svg" => "icons/chevron-left.svg",
        "icons/arrow-left.svg" => "icons/arrow-right.svg",
        "icons/arrow-right.svg" => "icons/arrow-left.svg",
        _ => icon,
    }
}

pub fn shown(pack: &Pack, icon: impl AsRef<str>) -> SharedString {
    shown_at(at(pack), icon.as_ref())
}

pub fn asset(path: &str) -> Option<&'static [u8]> {
    let (id, file) = path.strip_prefix("icons/")?.split_once('/')?;
    let folder = PACKS.iter().find(|pack| pack.id == id)?;
    folder.icon(stem(file)).map(|icon| icon.bytes)
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(asset(path).map(Cow::Borrowed))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|icon| icon.path.starts_with(path))
            .map(|icon| SharedString::new_static(icon.path))
            .collect())
    }
}

/// The path the pack at `pack` in `PACKS` draws `icon` from, or `icon` itself when no pack has it.
fn shown_at(pack: usize, icon: &str) -> SharedString {
    let name = stem(icon);
    match chased(pack, name) {
        Some(icon) => SharedString::new_static(icon.path),
        None => {
            log::warn!("icons: {name} is in no pack");
            SharedString::from(icon.to_owned())
        }
    }
}

fn chased(pack: usize, name: &str) -> Option<&'static Icon> {
    let at = NAMES.binary_search(&name).ok()?;
    let chased = CHASED.get_or_init(|| {
        PACKS
            .iter()
            .map(|pack| NAMES.iter().map(|name| chase(pack, name)).collect())
            .collect()
    });
    *chased.get(pack)?.get(at)?
}

/// The icon `pack` draws for `name`, looked up through its fallbacks.
fn chase(pack: &Pack, name: &str) -> Option<&'static Icon> {
    pack.icon(name)
        .or_else(|| folder(SHARED)?.icon(name))
        .or_else(|| folder(BASE)?.icon(name))
}

/// Where `pack` sits in `PACKS`. Packs are only ever handed out from there.
fn at(pack: &Pack) -> usize {
    PACKS
        .iter()
        .position(|candidate| ptr::eq(candidate, pack))
        .unwrap_or_default()
}

fn folder(id: &str) -> Option<&'static Pack> {
    PACKS.iter().find(|pack| pack.id == id)
}

fn titled(id: &str) -> SharedString {
    let mut letters = id.chars();
    match letters.next() {
        Some(first) => first
            .to_uppercase()
            .chain(letters)
            .collect::<String>()
            .into(),
        None => SharedString::default(),
    }
}

fn stem(icon: &str) -> &str {
    let name = icon.rsplit('/').next().unwrap_or(icon);
    name.strip_suffix(KIND).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_arrows_along_the_reading_direction_turn_around() {
        let turned = super::opposite("icons/chevron-left.svg");
        assert_eq!(turned, "icons/chevron-right.svg");
        assert_eq!(super::opposite("icons/play.svg"), "icons/play.svg");
    }

    #[test]
    fn every_pack_has_its_own_pin() {
        for pack in super::packs() {
            assert!(pack.icon("pin").is_some(), "{} borrows its pin", pack.id);
            let path = super::shown(pack, "icons/pin.svg");
            assert!(
                super::asset(&path).is_some(),
                "pin missing from {}",
                pack.id
            );
        }
    }
}
