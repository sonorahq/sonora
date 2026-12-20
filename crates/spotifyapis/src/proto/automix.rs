//! Spotify's per-pair playlist mix recipe.

/// The overlap and preset carried by an outgoing playlist item.
#[derive(prost::Message)]
pub struct Transition {
    #[prost(message, optional, tag = "1")]
    pub overlap: Option<Overlap>,
    #[prost(message, optional, tag = "2")]
    pub preset: Option<Preset>,
    #[prost(bool, tag = "3")]
    pub is_overlap_override: bool,
    // bool is_preset_id_override = 4;
    #[prost(int32, tag = "5")]
    pub beatmatch_preference: i32,
}

/// Where Spotify blends the outgoing and incoming items and how it aligns their beats.
#[derive(prost::Message)]
pub struct Overlap {
    #[prost(string, tag = "1")]
    pub track_a_row_id: String,
    #[prost(string, tag = "2")]
    pub track_b_row_id: String,
    #[prost(int32, tag = "3")]
    pub start_a_ms: i32,
    #[prost(int32, tag = "4")]
    pub start_b_ms: i32,
    #[prost(int32, tag = "5")]
    pub duration_ms: i32,
    #[prost(float, optional, tag = "6")]
    pub speed_a: Option<f32>,
    #[prost(float, optional, tag = "7")]
    pub speed_b: Option<f32>,
    #[prost(int32, optional, tag = "8")]
    pub duration_bars: Option<i32>,
    #[prost(bool, tag = "9")]
    pub is_beatmatched: bool,
    #[prost(string, tag = "10")]
    pub track_a_uri: String,
    #[prost(string, tag = "11")]
    pub track_b_uri: String,
    #[prost(string, tag = "12")]
    pub track_a_playable_uri: String,
    #[prost(string, tag = "13")]
    pub track_b_playable_uri: String,
    #[prost(string, tag = "14")]
    pub track_a_playable_beats_hash: String,
    #[prost(string, tag = "15")]
    pub track_b_playable_beats_hash: String,
    #[prost(float, tag = "16")]
    pub bpm_a: f32,
    #[prost(float, tag = "17")]
    pub bpm_b: f32,
    #[prost(double, tag = "18")]
    pub item_speed_a: f64,
    #[prost(double, tag = "19")]
    pub item_speed_b: f64,
}

/// A preset's identity and blend type, without the curve and style overrides.
#[derive(prost::Message)]
pub struct Preset {
    #[prost(int32, tag = "1")]
    pub id: i32,
    #[prost(int32, tag = "2")]
    pub kind: i32,
    // message volume_style_override = 3;
    // message eq_style_override = 4;
    // message filter_fx_style_override = 5;
    // message volume_out_curve_override = 6;
    // message volume_in_curve_override = 7;
    // message eq_out_curve_overrides = 8;
    // message eq_in_curve_overrides = 9;
    // message filter_out_curve_overrides = 10;
    // message filter_in_curve_overrides = 11;
    // message fx_style_override = 12;
    // message fx_out_curve_overrides = 13;
    // message fx_in_curve_overrides = 14;
    // message jogwheel_style_override = 15;
    // message looping_style_override = 16;
    // message looping_out_blocks_override;
}

/// The client payload of a `set-transition` signal: the new recipe and the one it replaces,
/// each a base64 `Transition`.
#[derive(prost::Message)]
pub struct TransitionSignal {
    #[prost(string, tag = "1")]
    pub transition: String,
    #[prost(bool, tag = "2")]
    pub completed: bool,
    #[prost(string, optional, tag = "3")]
    pub auto: Option<String>,
    #[prost(string, optional, tag = "4")]
    pub user_defined: Option<String>,
    // string user_defined_uri = 5;
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message as _;

    #[test]
    fn reads_captured_recipe_values_and_skips_filter_overrides() {
        // Recreated from the reported overlap and preset, with both filter fields present.
        let bytes = [
            0x0a, 0x1f, 0x18, 0xf0, 0x8e, 0x09, 0x20, 0xfb, 0x42, 0x28, 0xbe, 0x1a, 0x3d, 0xec,
            0x51, 0x80, 0x3f, 0x40, 0x02, 0x48, 0x01, 0x85, 0x01, 0x0a, 0x97, 0x0d, 0x43, 0x8d,
            0x01, 0x0a, 0x97, 0x0d, 0x43, 0x12, 0x0c, 0x08, 0x0a, 0x10, 0x03, 0x52, 0x02, 0x0a,
            0x00, 0x5a, 0x02, 0x0a, 0x00,
        ];
        let transition = Transition::decode(bytes.as_slice()).unwrap();
        let overlap = transition.overlap.unwrap();
        let preset = transition.preset.unwrap();
        assert_eq!((preset.id, preset.kind), (10, 3));
        assert_eq!(overlap.start_a_ms, 149_360);
        assert_eq!(overlap.start_b_ms, 8_571);
        assert_eq!(overlap.duration_ms, 3_390);
        assert_eq!(overlap.duration_bars, Some(2));
        assert_eq!(overlap.speed_a, None);
        assert_eq!(overlap.speed_b, Some(1.0025));
        assert_eq!((overlap.bpm_a, overlap.bpm_b), (141.59, 141.59));
        assert!(overlap.is_beatmatched);
    }
}
