use anyhow::{Context as _, Result, ensure};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use music::TrackId;
use music::features::TransitionEditing;
use music::mixing::{
    Bars, Beat, DraftPreset, MusicalKey, TrackAnalysis, TransitionAnalysis, TransitionDraft,
    TransitionPair, Waveform,
};
use prost::Message as _;
use spotifyapis::id::{track_id, track_uri};
use spotifyapis::proto::automix::{Overlap, Preset, Transition, TransitionSignal};
use spotifyapis::proto::extended_metadata::{
    AudioAttributes, Beats, ExtensionKind, MetadataKey, MetadataPayload, Mixability,
    ThreeBandWaveforms,
};
use spotifyapis::proto::playlist_v2::{Item, ListSignals, SelectedListContent, Signal, SignalData};

use crate::auth::sign_in_error;
use crate::collection::take;
use crate::mixing::attribute;
use crate::playback::playable_id;
use crate::session::Session;
use crate::wire::append_hex;

const CUSTOM: &str = "automix.auto_transition_recipe";
const AUTO: &str = "automix.backend_auto_transition";
const EXTENSIONS: [ExtensionKind; 4] = [
    ExtensionKind::AudioAttributesV2,
    ExtensionKind::Beats,
    ExtensionKind::ThreeBandWaveforms,
    ExtensionKind::Mixability,
];

/// Edits the Spotify mix lens using the signed-in account.
pub(super) struct Transitions(Session);

/// The current playlist entries and revision, with Spotify's original recipe bytes.
struct Pair {
    revision: Bytes,
    items: [Item; 2],
}

impl Transitions {
    pub(super) fn new(session: Session) -> Self {
        Self(session)
    }

    /// Fetches the actual occurrences again before editing and rejects a stale revision.
    async fn pair(&self, playlist: &str, pair: &TransitionPair) -> Result<Pair> {
        let response = self
            .0
            .api()
            .playlist_mix(playlist)
            .await
            .map_err(sign_in_error)?;
        let attributes = response
            .attributes
            .as_ref()
            .context("missing playlist attributes")?;
        ensure!(
            attribute(&attributes.format_attributes, "mix") == Some("true")
                && attribute(&attributes.format_attributes, "mix-type") == Some("allow-custom"),
            "Spotify does not allow custom transitions in this playlist"
        );
        let revision = response
            .revision
            .filter(|r| !r.is_empty())
            .context("missing playlist revision")?;
        ensure!(
            revision.as_ref() == pair.revision.as_slice(),
            "the playlist changed after the transition was opened"
        );
        let mut rows = response
            .contents
            .context("missing playlist contents")?
            .items
            .into_iter()
            .skip(pair.outgoing as usize);
        let items = [
            rows.next().context("missing outgoing playlist item")?,
            rows.next().context("missing incoming playlist item")?,
        ];
        for item in &items {
            ensure!(
                track_id(&item.uri).is_some(),
                "the pair needs two Spotify tracks"
            );
            item_id(item)?;
        }
        ensure!(
            format(&items[0], "not-mixable") != Some("true"),
            "Spotify cannot mix this pair"
        );
        Ok(Pair { revision, items })
    }

    /// Uses the recipe's exact version, or the same market relinking as native playback.
    async fn playable(&self, item: &Item, known: Option<&str>) -> Result<String> {
        match known.and_then(track_id) {
            Some(id) => Ok(track_uri(id)),
            None => {
                let id = track_id(&item.uri).context("invalid Spotify track URI")?;
                Ok(track_uri(&playable_id(&self.0, id).await?))
            }
        }
    }

    /// Sends the signal against the checked revision, then verifies the outgoing item by ID.
    async fn write(&self, playlist: &str, pair: Pair, recipe: Option<String>) -> Result<Vec<u8>> {
        let a = &pair.items[0];
        let custom = format(a, CUSTOM).map(str::to_owned);
        let payload = recipe.as_ref().map_or_else(Vec::new, |recipe| {
            TransitionSignal {
                transition: recipe.clone(),
                completed: true,
                auto: custom
                    .is_none()
                    .then(|| format(a, AUTO))
                    .flatten()
                    .map(str::to_owned),
                user_defined: custom,
            }
            .encode_to_vec()
        });
        let outgoing_id = item_id(a)?;
        let signal = Signal {
            identifier: "set-transition".to_owned(),
            data: SignalData {
                lens_identifier: "mix".to_owned(),
                uri: a.uri.clone(),
                item_id: outgoing_id.to_vec(),
            }
            .encode_to_vec(),
            client_payload: payload,
        };
        let response = self
            .0
            .api()
            .playlist_signals(
                playlist,
                &ListSignals {
                    base_revision: Some(pair.revision),
                    emitted_signals: vec![signal],
                },
                &self.0.connection_id(),
            )
            .await
            .map_err(sign_in_error)
            .context("cannot write the Spotify playlist transition")?;

        let answer = SelectedListContent::decode(response)?;
        let latest = self
            .0
            .api()
            .playlist_mix(playlist)
            .await
            .map_err(sign_in_error)?;
        let latest_revision = latest
            .revision
            .context("missing updated playlist revision")?;
        let saved = latest
            .contents
            .context("missing updated playlist contents")?
            .items;
        let incoming_id = item_id(&pair.items[1])?;
        let pair = saved
            .windows(2)
            .find(|items| {
                item_id(&items[0]).is_ok_and(|id| id == outgoing_id)
                    && item_id(&items[1]).is_ok_and(|id| id == incoming_id)
            })
            .context("the edited playlist items are no longer adjacent")?;
        ensure!(
            format(&pair[0], CUSTOM) == recipe.as_deref(),
            "Spotify did not apply the transition"
        );
        // Use the acknowledged revision when a separate edit raced our read-back.
        Ok(answer.revision.unwrap_or(latest_revision).to_vec())
    }
}

#[async_trait]
impl TransitionEditing for Transitions {
    async fn analysis(&self, playlist: &str, pair: &TransitionPair) -> Result<TransitionAnalysis> {
        let Pair { items: [a, b], .. } = self.pair(playlist, pair).await?;
        // Like the mix reader, an unreadable custom recipe falls back to the automatic one.
        let decode = |key| {
            format(&a, key)
                .and_then(|encoded| STANDARD.decode(encoded).ok())
                .and_then(|bytes| Transition::decode(bytes.as_slice()).ok())
                .filter(|wire| wire.preset.is_some() || wire.overlap.is_some())
        };
        let (custom, wire) = match decode(CUSTOM) {
            Some(wire) => (true, Some(wire)),
            None => (false, decode(AUTO)),
        };
        let overlap = wire
            .as_ref()
            .and_then(|wire| wire.overlap.as_ref())
            .filter(|overlap| {
                overlap.track_a_uri == a.uri
                    && overlap.track_b_uri == b.uri
                    && hex_id(&a).is_ok_and(|id| id == overlap.track_a_row_id)
                    && hex_id(&b).is_ok_and(|id| id == overlap.track_b_row_id)
            });
        let (playable_a, playable_b) = tokio::try_join!(
            self.playable(&a, overlap.map(|o| o.track_a_playable_uri.as_str())),
            self.playable(&b, overlap.map(|o| o.track_b_playable_uri.as_str()))
        )?;
        let playable = [playable_a.as_str(), playable_b.as_str()];
        let mut metadata = self
            .0
            .api()
            .extended_metadata(
                playable
                    .into_iter()
                    .flat_map(|uri| EXTENSIONS.map(|kind| (uri, kind))),
            )
            .await
            .map_err(sign_in_error)?;
        // Both occurrences of the same track share the very same analysis payloads.
        let first = track_analysis(&mut metadata.clone(), &playable_a)?;
        let second = track_analysis(&mut metadata, &playable_b)?;
        let tracks = [first, second];
        let mut initial = TransitionDraft::propose(&tracks[0], &tracks[1]);
        if let Some(overlap) = overlap {
            initial.beatmatch = overlap.is_beatmatched;
            initial.bars = Bars::nearest(overlap.duration_bars.unwrap_or(2).max(0) as u32);
            initial.start_a_ms = overlap.start_a_ms.max(0) as u32;
            initial.start_b_ms = overlap.start_b_ms.max(0) as u32;
        }
        if custom {
            let cut = wire
                .and_then(|wire| wire.preset)
                .is_some_and(|preset| preset.id == 11 || matches!(preset.kind, 2 | 4));
            initial.preset = if cut {
                DraftPreset::Cut
            } else {
                DraftPreset::Fade
            };
        }
        Ok(TransitionAnalysis { tracks, initial })
    }

    async fn set_transition(
        &self,
        playlist: &str,
        pair: &TransitionPair,
        analysis: &TransitionAnalysis,
        draft: TransitionDraft,
    ) -> Result<Vec<u8>> {
        ensure!(
            draft.fits(&analysis.tracks),
            "the overlap does not fit both tracks"
        );
        let pair = self.pair(playlist, pair).await?;
        let recipe = encode_recipe(&pair.items, &analysis.tracks, draft)?;
        self.write(playlist, pair, Some(recipe)).await
    }

    async fn reset_transition(&self, playlist: &str, pair: &TransitionPair) -> Result<Vec<u8>> {
        let pair = self.pair(playlist, pair).await?;
        self.write(playlist, pair, None).await
    }
}

/// Builds a fresh recipe. Existing curves and speed overrides are left out.
fn encode_recipe(
    items: &[Item; 2],
    tracks: &[TrackAnalysis; 2],
    draft: TransitionDraft,
) -> Result<String> {
    let (a, b) = (&items[0], &items[1]);
    let [outgoing, incoming] = tracks;
    let (id, kind) = match (draft.preset, draft.beatmatch) {
        (DraftPreset::Fade, false) => (1, 1),
        (DraftPreset::Cut, false) => (11, 2),
        (DraftPreset::Fade, true) => (1, 3),
        (DraftPreset::Cut, true) => (11, 4),
        (DraftPreset::Auto, _) => anyhow::bail!("Automatic does not have a custom recipe"),
    };
    let playable = |track: &TrackAnalysis| {
        track
            .playable
            .provider()
            .map(track_uri)
            .context("missing playable Spotify URI")
    };
    let wire = Transition {
        overlap: Some(Overlap {
            track_a_row_id: hex_id(a)?,
            track_b_row_id: hex_id(b)?,
            start_a_ms: i32::try_from(draft.start_a_ms)?,
            start_b_ms: i32::try_from(draft.start_b_ms)?,
            duration_ms: i32::try_from(outgoing.bars_ms(draft.bars))?,
            duration_bars: Some(draft.bars as i32),
            is_beatmatched: draft.beatmatch,
            track_a_uri: a.uri.clone(),
            track_b_uri: b.uri.clone(),
            track_a_playable_uri: playable(outgoing)?,
            track_b_playable_uri: playable(incoming)?,
            track_a_playable_beats_hash: outgoing.beats_hash.clone(),
            track_b_playable_beats_hash: incoming.beats_hash.clone(),
            bpm_a: outgoing.bpm as f32,
            bpm_b: incoming.bpm as f32,
            item_speed_a: 1.,
            item_speed_b: 1.,
            ..Default::default()
        }),
        preset: Some(Preset { id, kind }),
        is_overlap_override: true,
        beatmatch_preference: if draft.beatmatch { 2 } else { 1 },
    };
    Ok(STANDARD.encode(wire.encode_to_vec()))
}

/// Decodes and validates the data used to draw and save an alignment.
fn track_analysis(
    metadata: &mut std::collections::HashMap<MetadataKey, MetadataPayload>,
    uri: &str,
) -> Result<TrackAnalysis> {
    let mixable: Option<Mixability> = take(metadata, ExtensionKind::Mixability, uri);
    ensure!(
        mixable.is_none_or(|value| value.mixable),
        "Spotify cannot mix the track"
    );
    let audio: AudioAttributes = take(metadata, ExtensionKind::AudioAttributesV2, uri)
        .context("Spotify omitted the track's tempo")?;
    let beats: Beats = take(metadata, ExtensionKind::Beats, uri)
        .context("Spotify omitted the track's beat grid")?;
    let wave: ThreeBandWaveforms = take(metadata, ExtensionKind::ThreeBandWaveforms, uri)
        .context("Spotify omitted the track's waveforms")?;
    ensure!(
        audio.bpm.is_finite()
            && audio.bpm > 0.
            && audio.bpm <= f64::from(f32::MAX)
            && (1..=16).contains(&beats.beats_per_bar)
            && !beats.hash.is_empty(),
        "invalid Spotify tempo or beat grid"
    );
    ensure!(
        wave.period_ms > 0
            && !wave.low.is_empty()
            && wave.low.len() == wave.mid.len()
            && wave.low.len() == wave.high.len(),
        "invalid Spotify waveform"
    );
    let bands = [wave.low, wave.mid, wave.high];
    let max = bands.iter().flatten().copied().max().unwrap_or(1).max(1);
    let waveform = Waveform {
        period_ms: wave.period_ms,
        bands: bands.map(|band| {
            band.into_iter()
                .map(|value| (u64::from(value) * u64::from(u8::MAX) / u64::from(max)) as u8)
                .collect()
        }),
    };
    let mut grid: Vec<_> = beats
        .beats
        .into_iter()
        .filter(|beat| {
            beat.time.is_finite()
                && beat.time >= 0.
                && (1..=beats.beats_per_bar).contains(&beat.value)
        })
        .map(|beat| Beat {
            at_ms: (f64::from(beat.time) * 1000.).round() as u32,
            downbeat: beat.value == 1,
        })
        .filter(|beat| beat.at_ms < waveform.duration_ms())
        .collect();
    grid.sort_unstable_by_key(|beat| beat.at_ms);
    ensure!(
        grid.iter().any(|beat| beat.downbeat),
        "Spotify supplied no downbeats"
    );
    Ok(TrackAnalysis {
        playable: TrackId::Provider(
            track_id(uri)
                .context("invalid Spotify playable URI")?
                .to_owned(),
        ),
        bpm: audio.bpm,
        key: audio.key.map(|key| {
            let (camelot, color) = key.camelot.map_or_else(
                || (String::new(), None),
                |badge| (badge.name, rgb(&badge.color)),
            );
            MusicalKey {
                name: key.name,
                camelot,
                color,
            }
        }),
        beats_per_bar: beats.beats_per_bar,
        beats: grid,
        waveform,
        beats_hash: beats.hash,
    })
}

fn rgb(color: &str) -> Option<[u8; 3]> {
    let hex = color.strip_prefix('#')?;
    if hex.len() != 6 || !hex.is_ascii() {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let [_, red, green, blue] = value.to_be_bytes();
    Some([red, green, blue])
}

fn format<'a>(item: &'a Item, key: &str) -> Option<&'a str> {
    attribute(&item.attributes.as_ref()?.format_attributes, key)
}

fn item_id(item: &Item) -> Result<&[u8]> {
    item.attributes
        .as_ref()
        .and_then(|attrs| attrs.item_id.as_deref())
        .filter(|id| !id.is_empty())
        .context("Spotify omitted a playlist item ID")
}

fn hex_id(item: &Item) -> Result<String> {
    let id = item_id(item)?;
    let mut hex = String::with_capacity(id.len() * 2);
    append_hex(&mut hex, id);
    Ok(hex)
}
