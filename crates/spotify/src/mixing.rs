use std::collections::BTreeMap;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use music::features::PlaylistMixing;
use music::mixing::{Overlap, PlaylistMix, Preset, PresetId, PresetKind, Recipe, Transition};
use prost::Message as _;
use spotifyapis::id::track_id;
use spotifyapis::proto::automix;
use spotifyapis::proto::playlist_v2::{FormatListAttribute, Item};

use crate::auth::sign_in_error;
use crate::session::Session;

/// Reads the mix lens using the signed-in Spotify account.
pub(super) struct Mixing(Session);

impl Mixing {
    pub(super) fn new(session: Session) -> Self {
        Self(session)
    }
}

#[async_trait]
impl PlaylistMixing for Mixing {
    async fn playlist_mix(&self, playlist_id: &str) -> Result<PlaylistMix> {
        let page = self
            .0
            .api()
            .playlist_mix(playlist_id)
            .await
            .map_err(sign_in_error)
            .context("cannot read the Spotify playlist mix")?;
        let attributes = page
            .attributes
            .as_ref()
            .map_or(&[][..], |attrs| attrs.format_attributes.as_slice());
        let mut mix = PlaylistMix {
            enabled: attribute(attributes, "mix") == Some("true"),
            allows_custom: attribute(attributes, "mix-type") == Some("allow-custom"),
            revision: page
                .revision
                .filter(|revision| !revision.is_empty())
                .map(|revision| revision.to_vec()),
            ..Default::default()
        };
        if mix.enabled
            && let Some(contents) = &page.contents
        {
            mix.transitions = transitions(&contents.items);
        }
        Ok(mix)
    }
}

/// Keeps position keys in the full playlist, even when a slot is not a song.
fn transitions(items: &[Item]) -> BTreeMap<u32, Transition> {
    items
        .windows(2)
        .enumerate()
        .filter_map(|(position, pair)| {
            track_id(&pair[0].uri)?;
            track_id(&pair[1].uri)?;
            Some((position as u32, transition(&pair[0])))
        })
        .collect()
}

pub(super) fn attribute<'a>(attributes: &'a [FormatListAttribute], key: &str) -> Option<&'a str> {
    attributes
        .iter()
        .find(|attribute| attribute.key.as_deref() == Some(key))?
        .value
        .as_deref()
}

/// Spotify attaches the recipe and opt-out to the item leaving the mix.
fn transition(item: &Item) -> Transition {
    let attrs = item
        .attributes
        .as_ref()
        .map_or(&[][..], |attrs| attrs.format_attributes.as_slice());
    if attribute(attrs, "not-mixable") == Some("true") {
        return Transition::NotMixable;
    }
    if let Some(Recipe { preset, overlap }) =
        attribute(attrs, "automix.auto_transition_recipe").and_then(recipe)
    {
        return Transition::Custom { preset, overlap };
    }
    Transition::Auto(attribute(attrs, "automix.backend_auto_transition").and_then(recipe))
}

/// An unreadable recipe falls back to the provider's automatic transition.
fn recipe(encoded: &str) -> Option<Recipe> {
    let bytes = STANDARD.decode(encoded).ok()?;
    let wire = automix::Transition::decode(bytes.as_slice()).ok()?;
    if wire.preset.is_none() && wire.overlap.is_none() {
        return None;
    }
    Some(Recipe {
        preset: wire.preset.map(preset),
        overlap: wire.overlap.map(|overlap| Overlap {
            start_a_ms: overlap.start_a_ms,
            start_b_ms: overlap.start_b_ms,
            duration_ms: overlap.duration_ms,
            speed_a: overlap.speed_a,
            speed_b: overlap.speed_b,
            duration_bars: overlap.duration_bars,
            beatmatched: overlap.is_beatmatched,
            bpm_a: overlap.bpm_a,
            bpm_b: overlap.bpm_b,
            item_speed_a: overlap.item_speed_a,
            item_speed_b: overlap.item_speed_b,
        }),
    })
}

fn preset(wire: automix::Preset) -> Preset {
    let id = match wire.id {
        0 => PresetId::None,
        1 => PresetId::SimpleFade,
        2 => PresetId::EqSwap,
        3 => PresetId::BassSwap,
        4 => PresetId::BassSwapFilterIn,
        11 => PresetId::SimpleCut,
        17 => PresetId::BassSwapLowPassFilterIn,
        20 => PresetId::Dissolve,
        21 => PresetId::Surge,
        22 => PresetId::Afterglow,
        other => PresetId::Other(other),
    };
    let kind = match wire.kind {
        0 => PresetKind::Unspecified,
        1 => PresetKind::Fade,
        2 => PresetKind::Cut,
        3 => PresetKind::BeatmatchedFade,
        4 => PresetKind::BeatmatchedCut,
        other => PresetKind::Other(other),
    };
    Preset { id, kind }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spotifyapis::proto::playlist_v2::ItemAttributes;

    #[test]
    fn repeated_tracks_keep_distinct_positions_across_non_track_slots() {
        let track = || Item {
            uri: "spotify:track:repeat".into(),
            ..Default::default()
        };
        let mut opted_out = track();
        opted_out.attributes = Some(ItemAttributes {
            format_attributes: vec![FormatListAttribute {
                key: Some("not-mixable".into()),
                value: Some("true".into()),
            }],
            ..Default::default()
        });
        let items = [track(), track(), Item::default(), opted_out, track()];
        assert_eq!(
            transitions(&items),
            BTreeMap::from([(0, Transition::Auto(None)), (3, Transition::NotMixable)])
        );
    }

    #[test]
    fn prefers_opt_out_then_custom_then_backend_automatic() {
        let item = |attrs: &[(&str, &str)]| Item {
            attributes: Some(ItemAttributes {
                format_attributes: attrs
                    .iter()
                    .map(|(key, value)| FormatListAttribute {
                        key: Some((*key).to_owned()),
                        value: Some((*value).to_owned()),
                    })
                    .collect(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let custom = "automix.auto_transition_recipe";
        let automatic = "automix.backend_auto_transition";
        let fade = "EgQIARAB";
        assert!(matches!(
            transition(&item(&[(custom, fade), (automatic, fade)])),
            Transition::Custom {
                preset: Some(Preset {
                    id: PresetId::SimpleFade,
                    kind: PresetKind::Fade
                }),
                ..
            }
        ));
        assert!(matches!(
            transition(&item(&[(custom, "!"), (automatic, fade)])),
            Transition::Auto(Some(_))
        ));
        assert_eq!(
            transition(&item(&[("not-mixable", "true"), (custom, fade)])),
            Transition::NotMixable
        );
        assert_eq!(transition(&item(&[])), Transition::Auto(None));
    }
}
