use anyhow::{Context as _, Result};
use music::{ItemId, OutlineEntry, PlaylistFolder};
use percent_encoding::percent_decode_str;
use spotifyapis::proto::list_read_service::{AttributeKind, ListProjection, ListQuery};

use crate::auth::sign_in_error;
use crate::session::Session;
use crate::wire::UNKNOWN;

const PLAYLIST_PREFIX: &str = "spotify:playlist:";
const GROUP_START: &str = "spotify:start-group:";
const GROUP_END: &str = "spotify:end-group:";

/// Reads the rootlist's uris alone and folds its start-group and end-group markers into the
/// folders they bound. Nothing but the uris is asked for, so this costs a fraction of the
/// playlist read beside it.
pub(super) async fn outline(session: &Session) -> Result<Vec<OutlineEntry>> {
    const PAGE_SIZE: i32 = 500;
    let mut query = ListQuery {
        uri: format!("spotify:user:{}:rootlist", session.username()),
        page: Some(PAGE_SIZE),
        offset: 0,
    };
    let projection = ListProjection {
        items: &[AttributeKind::Uri],
        ..Default::default()
    };
    let mut uris = Vec::new();
    loop {
        let (page, _) = session
            .api()
            .get_list(&query, projection)
            .await
            .map_err(sign_in_error)
            .context("cannot read the playlist folders")?;
        let length = page.items.len() as i32;
        uris.extend(
            page.items
                .into_iter()
                .filter_map(|item| item.attributes)
                .map(|entry| entry.uri),
        );
        if length < PAGE_SIZE {
            break;
        }
        query.offset += length;
    }
    Ok(outline_from(uris.iter().map(String::as_str)))
}

/// Builds the folder tree out of rootlist uris in listing order. A folder left open at the end
/// closes there, and an end marker naming no open folder is ignored. One naming a folder below
/// the innermost closes everything up to it.
fn outline_from<'a>(uris: impl IntoIterator<Item = &'a str>) -> Vec<OutlineEntry> {
    let mut open: Vec<PlaylistFolder> = Vec::new();
    let mut root = Vec::new();
    for uri in uris {
        if let Some(group) = uri.strip_prefix(GROUP_START) {
            let (id, name) = group.split_once(':').unwrap_or((group, ""));
            open.push(PlaylistFolder {
                id: ItemId::provider(id),
                name: folder_name(name),
                entries: Vec::new(),
            });
        } else if let Some(id) = uri.strip_prefix(GROUP_END) {
            let id = ItemId::provider(id);
            if let Some(depth) = open.iter().rposition(|folder| folder.id == id) {
                while open.len() > depth {
                    close(&mut open, &mut root);
                }
            }
        } else if let Some(id) = uri.strip_prefix(PLAYLIST_PREFIX) {
            shelve(
                &mut open,
                &mut root,
                OutlineEntry::Playlist(ItemId::provider(id)),
            );
        }
    }
    while !open.is_empty() {
        close(&mut open, &mut root);
    }
    root
}

fn close(open: &mut Vec<PlaylistFolder>, root: &mut Vec<OutlineEntry>) {
    if let Some(folder) = open.pop() {
        shelve(open, root, OutlineEntry::Folder(folder));
    }
}

/// Puts `entry` into the innermost open folder, or the top level when none is open.
fn shelve(open: &mut [PlaylistFolder], root: &mut Vec<OutlineEntry>, entry: OutlineEntry) {
    match open.last_mut() {
        Some(folder) => folder.entries.push(entry),
        None => root.push(entry),
    }
}

/// A folder's name as the uri carries it, form encoded with `+` for a space.
fn folder_name(encoded: &str) -> String {
    let spaced = encoded.replace('+', " ");
    let name = percent_decode_str(&spaced).decode_utf8_lossy();
    match name.trim() {
        "" => UNKNOWN.to_owned(),
        name => name.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(entries: &[OutlineEntry]) -> Vec<String> {
        let mut lines = Vec::new();
        for entry in entries {
            match entry {
                OutlineEntry::Playlist(id) => lines.push(id.as_str().to_owned()),
                OutlineEntry::Folder(folder) => {
                    lines.push(format!("[{}]", folder.name));
                    lines.extend(lines_of(&folder.entries));
                }
            }
        }
        lines
    }

    fn lines_of(entries: &[OutlineEntry]) -> Vec<String> {
        lines(entries)
            .into_iter()
            .map(|line| format!("  {line}"))
            .collect()
    }

    #[test]
    fn a_rootlist_without_groups_stays_flat() {
        let entries = outline_from(["spotify:playlist:a", "spotify:playlist:b"]);

        assert_eq!(lines(&entries), ["a", "b"]);
    }

    #[test]
    fn folders_nest_in_listing_order() {
        let entries = outline_from([
            "spotify:playlist:a",
            "spotify:start-group:outer:Road+trip",
            "spotify:playlist:b",
            "spotify:start-group:inner:Inner",
            "spotify:playlist:c",
            "spotify:end-group:inner",
            "spotify:end-group:outer",
            "spotify:playlist:d",
        ]);

        assert_eq!(
            lines(&entries),
            ["a", "[Road trip]", "  b", "  [Inner]", "    c", "d"]
        );
    }

    #[test]
    fn a_stray_end_is_ignored_and_a_skipped_one_closes_through() {
        let entries = outline_from([
            "spotify:end-group:nobody",
            "spotify:start-group:outer:Outer",
            "spotify:start-group:inner:Inner",
            "spotify:playlist:a",
            "spotify:end-group:outer",
            "spotify:playlist:b",
            "spotify:start-group:open:Open",
            "spotify:playlist:c",
        ]);

        assert_eq!(
            lines(&entries),
            ["[Outer]", "  [Inner]", "    a", "b", "[Open]", "  c"]
        );
    }

    #[test]
    fn folder_names_are_form_decoded() {
        assert_eq!(folder_name("Road+trip"), "Road trip");
        assert_eq!(folder_name("Rock%2FMetal"), "Rock/Metal");
        assert_eq!(folder_name("A%2BB"), "A+B");
        assert_eq!(folder_name(""), UNKNOWN);
    }
}
