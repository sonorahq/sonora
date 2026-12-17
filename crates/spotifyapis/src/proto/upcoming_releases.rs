//! The Upcoming Releases hub's Webgate RPC and the music sections it returns.

use anyhow::{Context as _, Result};
use prost::Message;

use crate::{Session, http};

const ENDPOINT: &str =
    "/spotify.upcomingreleases.v1.UpcomingReleasesService/GetUpcomingReleasesPage";

#[derive(Message)]
struct Request {
    #[prost(bool, tag = "1")]
    is_http_request: bool,
}

#[derive(Message)]
struct Response {
    #[prost(message, optional, tag = "1")]
    page: Option<Page>,
}

#[derive(Message)]
struct Page {
    #[prost(message, repeated, tag = "1")]
    sections: Vec<Section>,
}

#[derive(Message)]
struct Section {
    // Listening parties occupy tag 2 and are not album sections.
    #[prost(message, optional, tag = "1")]
    prereleases: Option<Prereleases>,
}

/// One ordered shelf of forthcoming albums.
#[derive(Message)]
pub struct Prereleases {
    #[prost(enumeration = "Shelf", tag = "1")]
    pub id: i32,
    #[prost(message, repeated, tag = "2")]
    pub albums: Vec<Prerelease>,
}

/// Which albums Spotify puts on a shelf.
#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Shelf {
    Unspecified = 0,
    Personalized = 1,
    TopPresaved = 2,
}

/// The album summary carried by a countdown entry.
#[derive(Message)]
pub struct Prerelease {
    #[prost(string, tag = "2")]
    pub album_uri: String,
    #[prost(string, tag = "3")]
    pub cover_url: String,
    #[prost(string, tag = "4")]
    pub name: String,
    #[prost(message, optional, tag = "5")]
    pub release_date: Option<prost_types::Timestamp>,
    #[prost(message, repeated, tag = "6")]
    pub artists: Vec<Artist>,
    #[prost(int64, optional, tag = "8")]
    pub presave_count: Option<i64>,
}

/// An artist credited on a countdown entry.
#[derive(Message)]
pub struct Artist {
    #[prost(string, tag = "1")]
    pub uri: String,
    #[prost(string, tag = "2")]
    pub name: String,
}

impl Session {
    /// Loads the hub's album shelves in the order Spotify sends them.
    pub async fn upcoming_releases(&self) -> Result<Vec<Prereleases>> {
        let response: Response = http::read_rpc(
            self,
            ENDPOINT,
            &Request {
                is_http_request: true,
            },
        )
        .await?;
        let page = response
            .page
            .context("Spotify omitted the upcoming releases page")?;
        Ok(page
            .sections
            .into_iter()
            .filter_map(|section| section.prereleases)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_decodes_album_shelves_alongside_other_sections() {
        assert_eq!(
            Request {
                is_http_request: true
            }
            .encode_to_vec(),
            [8, 1]
        );
        let response = Response::decode(
            &[
                0x0a, 18, // response page
                0x0a, 2, 0x12, 0, // listening parties
                0x0a, 12, 0x0a, 10, 0x08, 2, // album shelf
                0x12, 6, 0x22, 2, b'E', b'P', 0x40, 4, // album name and pre-saves
            ][..],
        )
        .unwrap();
        let sections = response.page.unwrap().sections;
        assert!(sections[0].prereleases.is_none());
        let shelf = sections[1].prereleases.as_ref().unwrap();
        assert_eq!(shelf.id, 2);
        assert_eq!(shelf.albums[0].name, "EP");
        assert_eq!(shelf.albums[0].presave_count, Some(4));
    }
}
