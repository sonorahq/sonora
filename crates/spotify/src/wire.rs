use std::fmt::Write as _;

use spotifyapis::proto::extended_metadata::Image;
use spotifyapis::proto::extended_metadata::ImageSize;

pub const UNKNOWN: &str = "Unknown";
const IMAGE_CDN: &str = "https://image-cdn-fa.spotifycdn.com/image/";
const IMAGE_PREFIXES: [&str; 3] = [
    IMAGE_CDN,
    "https://i.scdn.co/image/",
    "https://image-cdn-ak.spotifycdn.com/image/",
];
const ALBUM_COVER: &str = "ab67616d0000";
const ARTIST_PORTRAIT: &str = "ab6761610000";
/// What an editorial playlist picture's id starts with, such as Today's Top Hits.
const EDITORIAL: &str = "ab67706f0000";
const MOSAIC: &str = "https://mosaic.scdn.co/";
/// The size codes that follow `ALBUM_COVER` in an album cover id.
const LARGE: &str = "b273";
const MEDIUM: &str = "1e02";
const ORIGINAL: &str = "82c1";
/// The sides in pixels each kind of picture is served at, and the code that names each. The
/// original upload has no known side, so it is never swapped for a smaller copy.
const ALBUM_SIZES: [(u32, &str); 3] = [(64, "4851"), (300, MEDIUM), (640, LARGE)];
const PORTRAIT_SIZES: [(u32, &str); 3] = [(160, "f178"), (320, "5174"), (640, "e5eb")];
const EDITORIAL_SIZES: [(u32, &str); 4] =
    [(64, "0001"), (300, "0002"), (640, "0003"), (1280, "0004")];
const MOSAIC_SIZES: [(u32, &str); 3] = [(64, "64"), (300, "300"), (640, "640")];
const BLEND: &str = "blend";
const BY_SIZE: [&str; 4] = ["xlarge", "large", "default", "small"];

pub fn image_url(file_id: &[u8]) -> Option<String> {
    if file_id.is_empty() {
        return None;
    }

    let mut url = String::with_capacity(IMAGE_CDN.len() + file_id.len() * 2);
    url.push_str(IMAGE_CDN);
    append_hex(&mut url, file_id);
    Some(url)
}

/// Appends a lower-case hexadecimal representation without allocating per byte.
pub(super) fn append_hex(output: &mut String, bytes: &[u8]) {
    for byte in bytes {
        let _ = write!(output, "{byte:02x}");
    }
}

/// Joins credit names directly into the result string.
pub(super) fn join_names<'a>(mut names: impl Iterator<Item = &'a str>) -> String {
    let mut joined = names.next().unwrap_or_default().to_owned();
    for name in names {
        joined.push_str(", ");
        joined.push_str(name);
    }
    joined
}

/// Reads a playlist picture URL or Spotify image URI from a projected list.
pub(super) fn playlist_image(address: &str) -> Option<String> {
    if let Some(ids) = address.strip_prefix("spotify:mosaic:") {
        let mut ids = ids.split(':');
        let images = [ids.next()?, ids.next()?, ids.next()?, ids.next()?];
        if ids.next().is_some()
            || !images
                .iter()
                .all(|id| id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        {
            return None;
        }
        let prefix = "https://mosaic.scdn.co/640/";
        let mut url = String::with_capacity(prefix.len() + 4 * 40);
        url.push_str(prefix);
        for image in images {
            url.push_str(image);
        }
        return Some(url);
    }
    if let Some(id) = address.strip_prefix("spotify:image:") {
        return (id.len() == 40 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .then(|| format!("{IMAGE_CDN}{id}"));
    }
    fetchable(address).then(|| address.to_owned())
}

/// Replaces the cover's size code while preserving its hash.
pub fn cover_at(url: &str, size: music::CoverSize) -> Option<String> {
    let code = match size {
        music::CoverSize::Large => LARGE,
        music::CoverSize::Full => ORIGINAL,
    };
    let (_, hash) = album_cover_id(url)?;
    Some(format!("{IMAGE_CDN}{ALBUM_COVER}{code}{hash}"))
}

/// The smallest copy Spotify's image server holds of an album cover, artist portrait, editorial
/// playlist picture or playlist mosaic that still covers `edge` pixels. `None` for any other url,
/// or when the url already names the smallest copy that does.
pub(super) fn thumbnail_at(url: &str, edge: u32) -> Option<String> {
    if let Some(grid) = url.strip_prefix(MOSAIC) {
        let (current, ids) = grid.split_once('/')?;
        if ids.len() != 160 || !ids.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let smaller = smaller(&MOSAIC_SIZES, current, edge)?;
        return Some(format!("{MOSAIC}{smaller}/{ids}"));
    }
    [
        (ALBUM_COVER, &ALBUM_SIZES[..]),
        (ARTIST_PORTRAIT, &PORTRAIT_SIZES[..]),
        (EDITORIAL, &EDITORIAL_SIZES[..]),
    ]
    .into_iter()
    .find_map(|(kind, sizes)| {
        let (current, hash) = sized_image_id(url, kind)?;
        let smaller = smaller(sizes, current, edge)?;
        Some(format!("{IMAGE_CDN}{kind}{smaller}{hash}"))
    })
}

/// The code of the smallest of `sizes` that covers `edge` and is smaller than the one `current`
/// names, when `current` is one of them.
fn smaller<'a>(sizes: &[(u32, &'a str)], current: &str, edge: u32) -> Option<&'a str> {
    let (pixels, _) = sizes.iter().find(|(_, code)| *code == current)?;
    sizes
        .iter()
        .find(|(side, _)| *side >= edge && side < pixels)
        .map(|(_, code)| *code)
}

fn album_cover_id(url: &str) -> Option<(&str, &str)> {
    sized_image_id(url, ALBUM_COVER)
}

fn sized_image_id<'a>(url: &'a str, kind: &str) -> Option<(&'a str, &'a str)> {
    let id = IMAGE_PREFIXES
        .iter()
        .find_map(|prefix| url.strip_prefix(*prefix))?
        .strip_prefix(kind)?;
    if id.len() != 28 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(id.split_at(4))
}

/// Uses the size class when the image has no explicit width.
pub fn image_width(image: &Image) -> i32 {
    if image.width() > 0 {
        return image.width();
    }

    match image.size() {
        ImageSize::Small => 64,
        ImageSize::Default => 300,
        ImageSize::Large => 640,
        ImageSize::Xlarge => 1_000,
    }
}

fn blend_format<'a>(format: &str, mut keys: impl Iterator<Item = &'a str>) -> bool {
    format.to_ascii_lowercase().contains(BLEND)
        || keys.any(|key| key.to_ascii_lowercase().starts_with(BLEND))
}

pub fn fetchable(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn cover_from<'a>(
    mut sizes: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    picture: &[u8],
) -> Option<String> {
    for target in BY_SIZE {
        if let Some((_, url)) = sizes
            .clone()
            .find(|(name, _)| *name == target)
            .filter(|(_, url)| fetchable(url))
        {
            return Some(url.to_owned());
        }
    }

    sizes
        .next()
        .map(|(_, url)| url)
        .filter(|url| fetchable(url))
        .map(str::to_owned)
        .or_else(|| image_url(picture))
}

/// Maps a GetLists summary with the same cover preference as a playlist snapshot.
pub(super) fn playlist_summary(
    id: String,
    attrs: spotifyapis::proto::list_read_service::Attributes,
    username: &str,
) -> music::Playlist {
    let cover = cover_from(
        attrs
            .picture_sizes
            .iter()
            .flat_map(|sizes| &sizes.picture_size)
            .map(|size| (size.target_name.as_str(), size.url.as_str())),
        &attrs.picture_file_id,
    );
    music::Playlist {
        id,
        name: playlist_label(&attrs.name),
        owner: playlist_label(&attrs.owner_username),
        owned: attrs.owner_username == username,
        owner_id: attrs.owner_username,
        collaborative: attrs
            .capabilities
            .is_some_and(|value| value.can_edit_items()),
        blend: blend_format(
            attrs.format.as_deref().unwrap_or_default(),
            attrs
                .format_attributes
                .iter()
                .flat_map(|attrs| attrs.entries.keys())
                .map(String::as_str),
        ),
        cover,
        track_count: u32::try_from(
            attrs
                .approximate_length
                .unwrap_or_default()
                .clamp(0, i64::from(u32::MAX)),
        )
        .unwrap_or_default(),
        modified_at: attrs
            .updated_at
            .filter(|stamp| stamp.seconds > 0)
            .map(|stamp| stamp.seconds),
        ..Default::default()
    }
}

fn playlist_label(name: &str) -> String {
    if name.is_empty() {
        UNKNOWN.to_owned()
    } else {
        name.to_owned()
    }
}

/// Adds the recording or work copyright symbol when missing.
pub fn copyright(recording: bool, text: &str) -> String {
    match text.starts_with(['©', '℗']) {
        true => text.to_owned(),
        false => match recording {
            true => format!("℗ {text}"),
            false => format!("© {text}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "2c5b24ecfa39523a75c993c4";

    fn album(code: &str) -> String {
        format!("{IMAGE_CDN}{ALBUM_COVER}{code}{HASH}")
    }

    #[test]
    fn a_thumbnail_takes_the_smallest_album_cover_that_covers_the_edge() {
        let large = album(LARGE);
        assert_eq!(thumbnail_at(&large, 64), Some(album("4851")));
        assert_eq!(thumbnail_at(&large, 128), Some(album(MEDIUM)));
        assert_eq!(thumbnail_at(&large, 320), None);
        assert_eq!(
            thumbnail_at(
                &format!("https://i.scdn.co/image/{ALBUM_COVER}{MEDIUM}{HASH}"),
                64
            ),
            Some(album("4851"))
        );
        assert_eq!(thumbnail_at(&album(MEDIUM), 192), None);
    }

    #[test]
    fn a_thumbnail_leaves_the_original_upload_alone() {
        assert_eq!(thumbnail_at(&album(ORIGINAL), 64), None);
    }

    #[test]
    fn a_thumbnail_shrinks_a_portrait_an_editorial_picture_and_a_mosaic() {
        assert_eq!(
            thumbnail_at(&format!("{IMAGE_CDN}{ARTIST_PORTRAIT}e5eb{HASH}"), 192),
            Some(format!("{IMAGE_CDN}{ARTIST_PORTRAIT}5174{HASH}"))
        );
        assert_eq!(
            thumbnail_at(
                &format!("https://i.scdn.co/image/{EDITORIAL}0004{HASH}"),
                384
            ),
            Some(format!("{IMAGE_CDN}{EDITORIAL}0003{HASH}"))
        );
        let ids = "ab67616d0000b2732c5b24ecfa39523a75c993c4".repeat(4);
        assert_eq!(
            thumbnail_at(&format!("{MOSAIC}640/{ids}"), 256),
            Some(format!("{MOSAIC}300/{ids}"))
        );
    }

    #[test]
    fn a_thumbnail_refuses_a_foreign_or_reshaped_url() {
        assert_eq!(
            thumbnail_at("https://example.com/image/ab67616d0000b273", 64),
            None
        );
        assert_eq!(thumbnail_at(&format!("{}00", album(LARGE)), 64), None);
        assert_eq!(thumbnail_at(&format!("{MOSAIC}640/abc"), 64), None);
        assert_eq!(
            thumbnail_at(&format!("{IMAGE_CDN}ab67706c0000bebb{HASH}"), 64),
            None
        );
    }
}
