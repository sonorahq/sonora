//! How loud a track is along its length, as the web player draws it under the track: a list of
//! levels SoundCloud keeps as a JSON file beside the track's media.

use anyhow::{Context as _, Result};
use serde_json::Value;

use crate::client::{PATIENCE, SoundCloudClient};

/// The hosts SoundCloud serves waveforms from.
const HOST: &str = ".sndcdn.com";

impl SoundCloudClient {
    /// How loud `track` is at evenly spaced moments from its start to its end, each level
    /// between 0 and 1, or `None` for a track SoundCloud drew no waveform for. The track is read
    /// for where its waveform is only when no read of it just noted that.
    pub(crate) async fn levels(&self, track: &str) -> Result<Option<Vec<f32>>> {
        let noted = match self.waveform_of(track) {
            Some(noted) => Some(noted),
            None => {
                let listed = self.get(&format!("tracks/{track}"), &[]).await?;
                listed["waveform_url"].as_str().map(str::to_owned)
            }
        };
        let Some(address) = noted.as_deref().and_then(address) else {
            return Ok(None);
        };
        let drawn: Value = self
            .http()
            .get(address)
            .timeout(PATIENCE)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .context("cannot read the waveform")?;
        Ok(levels(&drawn))
    }
}

/// Where a track's waveform is kept, when `address` names a JSON file on SoundCloud's own
/// hosts. Old tracks name a picture of the waveform instead, which holds no levels.
fn address(address: &str) -> Option<reqwest::Url> {
    let address = reqwest::Url::parse(address).ok()?;
    let ours = address.scheme() == "https"
        && address.host_str().is_some_and(|host| host.ends_with(HOST))
        && address.path().ends_with(".json");
    ours.then_some(address)
}

/// The levels of a waveform file, whose samples run from nothing up to its `height`.
fn levels(drawn: &Value) -> Option<Vec<f32>> {
    let height = drawn["height"].as_f64().filter(|height| *height > 0.)?;
    let levels: Vec<f32> = drawn["samples"]
        .as_array()?
        .iter()
        // a sample that is no number stays in its place as silence, so the rest keep theirs
        .map(|sample| (sample.as_f64().unwrap_or(0.) / height).clamp(0., 1.) as f32)
        .collect();
    (!levels.is_empty()).then_some(levels)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn samples_are_scaled_by_the_height_of_the_file() {
        let drawn = json!({ "width": 4, "height": 140, "samples": [0, 70, 140, 200] });
        assert_eq!(levels(&drawn), Some(vec![0., 0.5, 1., 1.]));
        assert_eq!(levels(&json!({ "height": 140, "samples": [] })), None);
        let holed = json!({ "height": 140, "samples": [140, null, 70] });
        assert_eq!(levels(&holed), Some(vec![1., 0., 0.5]));
    }

    #[test]
    fn only_a_json_file_on_soundcloud_is_fetched() {
        assert!(address("https://wave.sndcdn.com/abc_m.json").is_some());
        assert!(address("https://w1.sndcdn.com/abc_m.png").is_none());
        assert!(address("https://example.com/abc_m.json").is_none());
        assert!(address("http://wave.sndcdn.com/abc_m.json").is_none());
    }
}
