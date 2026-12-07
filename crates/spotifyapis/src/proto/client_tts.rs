//! Spotify's voice for spoken links, such as the DJ's: a request for speech becomes a URL of
//! the audio Spotify synthesised for it.

use anyhow::{Context as _, Result};
use bytes::Bytes;
use prost::Message as _;

use crate::{Session, http};

const FULFILL: &str = "/client-tts/v1/fulfill";

/// What to say and in which voice. Spotify hands it out ready made as the media id of a spoken
/// link, so Sonora only reads it back and passes it on.
#[derive(prost::Message)]
struct TtsRequest {
    #[prost(string, optional, tag = "1")]
    pub text: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub ssml: Option<String>,
    #[prost(int32, tag = "3")]
    pub audio_format: i32,
    #[prost(string, tag = "4")]
    pub language: String,
    #[prost(int32, tag = "5")]
    pub tts_voice: i32,
    #[prost(int32, tag = "6")]
    pub tts_provider: i32,
    #[prost(int32, tag = "7")]
    pub sample_rate_hz: i32,
}

impl Session {
    /// The URL of the audio Spotify synthesises for `media`, the media id of a spoken link.
    pub async fn speech_url(&self, media: Bytes) -> Result<String> {
        let request = TtsRequest::decode(media).context("cannot read a Spotify speech request")?;
        http::redirect(self, FULFILL, &request).await
    }
}
