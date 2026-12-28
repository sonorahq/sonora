//! The body of an answer read with a limit, for servers nobody vouches for. A few megabytes of gzip
//! unpack into tens of gigabytes, and an allocation that fails ends the app.

use std::future::Future;

use anyhow::{Context as _, Result, bail};
use reqwest::Response;
use serde::de::DeserializeOwned;

/// The most bytes an answer may take once unpacked, enough for a playlist of a hundred thousand
/// songs.
const LARGEST: usize = 128 * 1024 * 1024;

/// The most entries of a listing read page after page, more than any library holds. A server that
/// never sends its last page would otherwise be read for ever.
pub const MOST_ENTRIES: usize = 2_000_000;

/// Why a listing that passed [`MOST_ENTRIES`] or began to repeat itself failed. What came of it is not
/// the whole, so it must not pass for the listener's library.
pub fn endless() -> anyhow::Error {
    anyhow::anyhow!("the server's listing does not end")
}

/// The readers to use in place of `json` and `text`, which take whatever a server sends.
pub trait Bounded {
    /// Reads the body as json.
    fn json_within<T: DeserializeOwned>(self) -> impl Future<Output = Result<T>> + Send;

    /// Reads the body as text, with anything that is not UTF-8 replaced.
    fn text_within(self) -> impl Future<Output = Result<String>> + Send;
}

impl Bounded for Response {
    async fn json_within<T: DeserializeOwned>(self) -> Result<T> {
        let body = within(self, LARGEST).await?;
        serde_json::from_slice(&body).context("cannot decode the answer")
    }

    async fn text_within(self) -> Result<String> {
        let body = within(self, LARGEST).await?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

/// The body of `answer` when it takes at most `most` bytes, whatever length it announces. A connection
/// lost on the way is a `reqwest::Error` at the root of the error, without the address.
pub(crate) async fn within(mut answer: Response, most: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(reqwest::Error::without_url)? {
        if body.len() + chunk.len() > most {
            bail!("the answer is too large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
