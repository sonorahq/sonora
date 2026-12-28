//! Which lyrics sources there are, the order the listener put them in and the writing systems shown
//! romanized.

use lyrics::LOCAL;
use lyrics::romanize::Scripts;
use music::WritingSystem;
use serde::{Deserialize, Serialize};

/// The writing systems lyrics romanization applies to. Only CJK are enabled by default.
/// A partial table in `settings.toml` keeps the defaults for the scripts it leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RomanizationScripts {
    japanese: bool,
    chinese: bool,
    korean: bool,
    cyrillic: bool,
    greek: bool,
    arabic: bool,
    other: bool,
}

impl RomanizationScripts {
    pub fn contains(self, writing_system: WritingSystem) -> bool {
        match writing_system {
            WritingSystem::Japanese => self.japanese,
            WritingSystem::Chinese => self.chinese,
            WritingSystem::Korean => self.korean,
            WritingSystem::Cyrillic => self.cyrillic,
            WritingSystem::Greek => self.greek,
            WritingSystem::Arabic => self.arabic,
            WritingSystem::Other => self.other,
        }
    }

    /// The writing systems turned on, as the romanizer takes them.
    pub fn scripts(self) -> Scripts {
        WritingSystem::ALL
            .into_iter()
            .filter(|system| self.contains(*system))
            .collect()
    }

    pub fn set(&mut self, writing_system: WritingSystem, enabled: bool) {
        match writing_system {
            WritingSystem::Japanese => self.japanese = enabled,
            WritingSystem::Chinese => self.chinese = enabled,
            WritingSystem::Korean => self.korean = enabled,
            WritingSystem::Cyrillic => self.cyrillic = enabled,
            WritingSystem::Greek => self.greek = enabled,
            WritingSystem::Arabic => self.arabic = enabled,
            WritingSystem::Other => self.other = enabled,
        }
    }
}

impl Default for RomanizationScripts {
    fn default() -> Self {
        Self {
            japanese: true,
            chinese: true,
            korean: true,
            cyrillic: false,
            greek: false,
            arabic: false,
            other: false,
        }
    }
}

/// Every lyrics source Sonora knows by the name its provider reports, in the order a fresh
/// install prefers them.
pub const LYRICS_SOURCES: [&str; 12] = [
    LOCAL,
    "Subsonic",
    "Jellyfin",
    "Plex",
    lyrics::UNISON,
    "Apple Music",
    "Spotify",
    "YouTube Music",
    "LrcLib",
    "Kugou",
    "NetEase",
    "Genius",
];

/// The saved source order with every source it does not know put in, each right after the nearest
/// source before it in the default order, or last when the list has none of those. A source added
/// since a list was saved then ranks where a fresh install has it.
pub fn lyrics_priority(saved: &[String]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    for name in saved.iter().map(String::as_str) {
        if LYRICS_SOURCES.contains(&name) && !order.iter().any(|held| held == name) {
            order.push(name.to_owned());
        }
    }
    for (index, name) in LYRICS_SOURCES.iter().enumerate() {
        if order.iter().any(|held| held == name) {
            continue;
        }
        let after = LYRICS_SOURCES[..index]
            .iter()
            .rev()
            .find_map(|before| order.iter().position(|held| held == before));
        order.insert(after.map_or(order.len(), |at| at + 1), (*name).to_owned());
    }
    order
}

/// The positions in `order` that hold an enabled source.
pub fn enabled_slots(order: &[String], enabled: &[String]) -> Vec<usize> {
    (0..order.len())
        .filter(|index| enabled.contains(&order[*index]))
        .collect()
}

/// Moves `provider` into a gap between the enabled sources and writes them back into the slots
/// they held, so disabled sources stay where they were. Returns whether anything moved.
pub fn place_lyrics_provider(
    order: &mut [String],
    enabled: &[String],
    provider: &str,
    gap: usize,
) -> bool {
    let slots = enabled_slots(order, enabled);
    let mut visible: Vec<String> = slots.iter().map(|index| order[*index].clone()).collect();
    let Some(from) = visible.iter().position(|name| name == provider) else {
        return false;
    };
    let to = match gap > from {
        true => gap - 1,
        false => gap,
    };
    if to == from || to >= visible.len() {
        return false;
    }
    let moved = visible.remove(from);
    visible.insert(to, moved);
    for (index, name) in slots.into_iter().zip(visible) {
        order[index] = name;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_priority_ignores_unknown_and_duplicate_sources_and_appends_missing_ones() {
        let order = lyrics_priority(&["LrcLib".into(), "unknown".into(), "LrcLib".into()]);
        assert_eq!(order[0], "LrcLib");
        assert_eq!(order.len(), LYRICS_SOURCES.len());
        assert!(!order.iter().any(|name| name == "unknown"));
        assert_eq!(order.iter().filter(|name| *name == "LrcLib").count(), 1);
    }

    #[test]
    fn dropping_lyrics_sources_lands_in_the_gap_and_preserves_disabled_slots() {
        let mut order = vec![
            "Spotify".into(),
            "YouTube Music".into(),
            "LrcLib".into(),
            "Apple Music".into(),
        ];
        let enabled = vec!["Spotify".into(), "LrcLib".into(), "Apple Music".into()];
        assert!(place_lyrics_provider(
            &mut order,
            &enabled,
            "Apple Music",
            0
        ));
        assert_eq!(
            order,
            vec!["Apple Music", "YouTube Music", "Spotify", "LrcLib"]
        );
        assert!(place_lyrics_provider(
            &mut order,
            &enabled,
            "Apple Music",
            3
        ));
        assert_eq!(
            order,
            vec!["Spotify", "YouTube Music", "LrcLib", "Apple Music"]
        );
        assert!(place_lyrics_provider(&mut order, &enabled, "Spotify", 2));
        assert_eq!(
            order,
            vec!["LrcLib", "YouTube Music", "Spotify", "Apple Music"]
        );
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 1));
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 2));
        assert!(!place_lyrics_provider(&mut order, &enabled, "Spotify", 9));
        assert!(!place_lyrics_provider(
            &mut order,
            &enabled,
            "YouTube Music",
            0
        ));
        assert!(!place_lyrics_provider(&mut order, &[], "Spotify", 0));
    }
}
