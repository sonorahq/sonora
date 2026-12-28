//! The universal links of sono.rs, which open a song on whatever service a friend has.

use anyhow::Result;
use music::features::Profiles;
use music::link::Linked;
use music::universal::{self, Lookup};
use music::{Features, SongRef};

/// How many sono.rs links are kept before the oldest asks start over.
pub const UNIVERSAL_KEPT: usize = 256;

/// What `linked` stands for where only music fits, such as a search hit or the queue: an account
/// that puts out music becomes its artist page, and anything else stays what it is.
pub async fn as_music(linked: Linked, features: &Features) -> Result<Linked> {
    let Linked::User(id) = linked else {
        return Ok(linked);
    };
    let artist = match features.get::<dyn Profiles>() {
        Some(profiles) => profiles.artist_page(&id).await?,
        None => None,
    };
    Ok(match artist {
        Some(artist) => Linked::Artist(artist.as_str().to_owned()),
        None => Linked::User(id),
    })
}

/// The universal link of a song whose ISRC is known and that has no `address` on a public
/// service, which needs no lookup. A song with an address is asked for, since its service may
/// list a hidden copy under an ISRC sono.rs cannot find.
pub fn instant(lookup: &Lookup, address: Option<&str>) -> Option<String> {
    match (lookup, address) {
        (
            Lookup::Song(SongRef {
                isrc: Some(isrc), ..
            }),
            None,
        ) => Some(universal::song_link(isrc)),
        _ => None,
    }
}

/// What a sono.rs lookup is remembered by: the provider link when there is one, else the name.
pub fn universal_key(lookup: &Lookup, address: Option<&str>) -> String {
    match address {
        Some(address) => address.to_owned(),
        None => format!("{lookup:?}"),
    }
}
