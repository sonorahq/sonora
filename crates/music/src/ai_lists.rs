//! Community lists of artists and channels making AI music, for a service that marks nothing
//! itself. Each list is fetched from where its project publishes it, so the app hands it on to
//! no one.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use percent_encoding::percent_decode_str;
use serde_json::Value;

/// Soul Over AI's list of artists making AI music, published under CC BY 4.0 by Soul Over AI
/// (https://souloverai.com). The project stopped updating it in February 2026, so the url names
/// that last build.
const SOUL_OVER_AI: &str = "https://raw.githubusercontent.com/xoundbyte/soul-over-ai/c9e2e0f036a04d4f9f62b2614912b96bcdc8c017/dist/artists.json";
/// AiSList, a blocklist of YouTube channels posting AI content, kept up daily by its community
/// (https://github.com/Override92/AiSList) under CC BY-NC 4.0.
const AISLIST: &str =
    "https://raw.githubusercontent.com/Override92/AiSList/main/AiSList/aislist_blocklist.txt";
/// The most of AiSList read. It passed 1 MB in November 2026, and the limit leaves room for it to
/// grow while bounding what a broken mirror can make the app hold.
const AISLIST_MAX_BYTES: usize = 8 * 1024 * 1024;
/// How long a list may take to arrive. A station waits for the marks before it starts, so a
/// stalled download fails instead of holding the music back.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A service whose artist ids Soul Over AI lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    Apple,
    YouTube,
}

impl Listed {
    fn field(self) -> &'static str {
        match self {
            Self::Apple => "apple",
            Self::YouTube => "youtube",
        }
    }
}

/// What AiSList holds: YouTube channel ids and lowercased `@handles`.
#[derive(Debug, Default)]
pub struct AiSList {
    pub channels: HashSet<String>,
    pub handles: HashSet<String>,
}

impl AiSList {
    /// Whether an artist called `name` goes by one of the listed handles. A handle has no spaces,
    /// so the name is compared with its spaces and punctuation taken out, once keeping the `.`,
    /// `_` and `-` a handle may hold and once without them. A name of fewer than `min` letters
    /// and digits is never matched, since a short handle names too many people.
    pub fn names(&self, name: &str, min: usize) -> bool {
        let handle = |keep: fn(char) -> bool| -> String {
            name.chars()
                .filter(|&c| keep(c))
                .flat_map(char::to_lowercase)
                .collect()
        };
        if name.chars().filter(|c| c.is_alphanumeric()).count() < min {
            return false;
        }
        let bare = handle(char::is_alphanumeric);
        [
            handle(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-')),
            bare,
        ]
        .iter()
        .any(|squashed| self.handles.contains(&format!("@{squashed}")))
    }
}

/// The ids Soul Over AI lists for `service`. An entry the list took back is left out, and so is
/// an artist who says AI touched only the mastering, the mixing or the lyrics of their songs.
pub async fn soul_over_ai(http: &reqwest::Client, service: Listed) -> Result<HashSet<String>> {
    let list: Value = http
        .get(SOUL_OVER_AI)
        .timeout(TIMEOUT)
        .send()
        .await
        .context("cannot reach the list of ai artists")?
        .error_for_status()
        .context("the list of ai artists is not there")?
        .json()
        .await
        .context("the list of ai artists is not json")?;
    Ok(list
        .as_array()
        .into_iter()
        .flatten()
        .filter(|artist| artist["removed"].as_bool() != Some(true))
        .filter(|artist| !finishing_only(artist))
        .filter_map(|artist| artist[service.field()].as_str())
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Whether an entry says AI did no more than finish songs a person made: the list marks it
/// partial and names only the mastering, the mixing or the lyrics as AI's part.
fn finishing_only(artist: &Value) -> bool {
    let parts: Vec<&str> = artist["disclosureTypes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    artist["disclosure"].as_str() == Some("partial")
        && !parts.is_empty()
        && parts
            .iter()
            .all(|part| matches!(*part, "mastering" | "mixing" | "lyrics"))
}

/// AiSList as it stands today. A list larger than [`AISLIST_MAX_BYTES`] or with no entries at
/// all is refused, so a broken download never stands in for the list.
pub async fn aislist(http: &reqwest::Client) -> Result<AiSList> {
    let mut response = http
        .get(AISLIST)
        .timeout(TIMEOUT)
        .send()
        .await
        .context("cannot reach aislist")?
        .error_for_status()
        .context("aislist is not there")?;
    if response
        .content_length()
        .is_some_and(|length| length > AISLIST_MAX_BYTES as u64)
    {
        bail!("aislist is larger than {AISLIST_MAX_BYTES} bytes");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.context("cannot read aislist")? {
        if body.len() + chunk.len() > AISLIST_MAX_BYTES {
            bail!("aislist is larger than {AISLIST_MAX_BYTES} bytes");
        }
        body.extend_from_slice(&chunk);
    }
    let list = read_aislist(&String::from_utf8_lossy(&body));
    if list.channels.is_empty() && list.handles.is_empty() {
        bail!("aislist has no entries");
    }
    Ok(list)
}

/// The channel ids and handles of an AiSList file. Comment lines start with `!`, and anything
/// that is neither a `UC…` channel id nor an `@handle` is skipped. A handle in another script is
/// written percent-encoded there, so it is decoded to match a name.
fn read_aislist(text: &str) -> AiSList {
    let mut list = AiSList::default();
    for line in text.lines().map(str::trim) {
        if line.starts_with('@') {
            list.handles
                .insert(percent_decode_str(line).decode_utf8_lossy().to_lowercase());
        } else if is_channel_id(line) {
            list.channels.insert(line.to_owned());
        }
    }
    list
}

/// Whether `text` has the shape of a YouTube channel id, `UC` and 22 more of its id letters.
fn is_channel_id(text: &str) -> bool {
    text.len() == 24
        && text.starts_with("UC")
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
