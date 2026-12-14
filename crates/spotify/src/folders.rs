use std::ops::RangeInclusive;

use anyhow::{Context as _, Result, bail};
use music::{Filed, ItemId, OutlineEntry, PlaylistFolder, escape};
use percent_encoding::percent_decode_str;
use spotifyapis::proto::list_read_service::{AttributeKind, ListProjection, ListQuery};
use spotifyapis::proto::playlist_v2::{self, Add, Item, Kind, Mov, Op, Rem};

use crate::auth::sign_in_error;
use crate::playlists::{projected_snapshot, rootlist_edit};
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

/// A change to the folders, worked out against the rootlist as it stands.
#[derive(Debug)]
pub(super) enum Change<'a> {
    Create {
        id: &'a str,
        name: &'a str,
        parent: Option<&'a str>,
    },
    Rename {
        id: &'a str,
        name: &'a str,
    },
    Delete(&'a str),
    Move {
        entry: &'a Filed,
        folder: Option<&'a str>,
    },
}

/// Makes `change` to the rootlist in one write against the revision it was worked out on, so a
/// change made elsewhere in between fails it rather than landing in the wrong place.
pub(super) async fn edit(session: &Session, change: Change<'_>) -> Result<()> {
    let rootlist = projected_snapshot(
        session,
        format!("spotify:user:{}:rootlist", session.username()),
    )
    .await
    .context("cannot read the playlist folders")?;
    let ops = plan(&rootlist.items, change)?;
    if ops.is_empty() {
        return Ok(());
    }
    rootlist_edit(
        session,
        &playlist_v2::changes(Some(&rootlist.revision), ops),
    )
    .await
    .context("cannot change the playlist folders")
}

/// A new folder id, sixteen hex digits as Spotify's own apps make them.
pub(super) fn fresh_id() -> String {
    format!("{:016x}", fastrand::u64(..))
}

/// The rootlist ops that make `change`, applied in turn. Spotify refuses a write that leaves a
/// start or end marker without its partner, so markers come and go in pairs, and a folder's
/// contents step out of it while its markers are replaced.
fn plan(items: &[String], change: Change<'_>) -> Result<Vec<Op>> {
    match change {
        Change::Create { id, name, parent } => {
            let at = match parent {
                Some(parent) => *span(items, parent)?.end(),
                None => items.len(),
            };
            Ok(vec![add(at, [opening(id, name), closing(id)])])
        }
        Change::Rename { id, name } => {
            let span = span(items, id)?;
            let (start, held) = (*span.start(), span.end() - span.start() - 1);
            let markers = [items[start].clone(), closing(id)];
            let mut ops = Vec::new();
            if held > 0 {
                ops.push(mov(start + 1, held, start));
            }
            ops.push(remove(start + held, markers));
            ops.push(add(start + held, [opening(id, name), closing(id)]));
            if held > 0 {
                ops.push(mov(start, held, start + held + 1));
            }
            Ok(ops)
        }
        Change::Delete(id) => {
            let span = span(items, id)?;
            let (start, held) = (*span.start(), span.end() - span.start() - 1);
            let markers = [items[start].clone(), closing(id)];
            let mut ops = Vec::new();
            if held > 0 {
                ops.push(mov(start + 1, held, start));
            }
            ops.push(remove(start + held, markers));
            Ok(ops)
        }
        Change::Move { entry, folder } => {
            let moved = match entry {
                Filed::Playlist(id) => {
                    let uri = format!("spotify:playlist:{}", id.as_str());
                    let at = items
                        .iter()
                        .position(|item| *item == uri)
                        .context("cannot find the playlist in the rootlist")?;
                    at..=at
                }
                Filed::Folder(id) => span(items, id.as_str())?,
            };
            let to = match folder {
                Some(folder) => *span(items, folder)?.end(),
                None => items.len(),
            };
            let (from, length) = (*moved.start(), moved.end() - moved.start() + 1);
            if to == from + length {
                return Ok(Vec::new());
            }
            if moved.contains(&to) {
                bail!("a folder cannot move into itself");
            }
            Ok(vec![mov(from, length, to)])
        }
    }
}

/// Where the folder `id` starts and ends in the rootlist, both markers included.
fn span(items: &[String], id: &str) -> Result<RangeInclusive<usize>> {
    let closed = closing(id);
    let start = items
        .iter()
        .position(|item| {
            item.strip_prefix(GROUP_START)
                .and_then(|group| group.split(':').next())
                == Some(id)
        })
        .context("cannot find the folder in the rootlist")?;
    let end = items[start..]
        .iter()
        .position(|item| *item == closed)
        .context("cannot find the end of the folder in the rootlist")?;
    Ok(start..=start + end)
}

/// The start marker of a folder, its name form encoded with `+` for a space as Spotify's apps
/// write it.
fn opening(id: &str, name: &str) -> String {
    let name = escape::component(name).replace("%20", "+");
    format!("{GROUP_START}{id}:{name}")
}

fn closing(id: &str) -> String {
    format!("{GROUP_END}{id}")
}

fn add(at: usize, uris: [String; 2]) -> Op {
    Op {
        kind: Kind::Add as i32,
        add: Some(Add {
            from_index: Some(at as i32),
            items: uris.into_iter().map(item).collect(),
            add_last: None,
        }),
        ..Default::default()
    }
}

/// Takes out the two markers of an emptied folder, which sit side by side from `at`.
fn remove(at: usize, markers: [String; 2]) -> Op {
    Op {
        kind: Kind::Rem as i32,
        rem: Some(Rem {
            from_index: Some(at as i32),
            length: Some(2),
            items: markers.into_iter().map(item).collect(),
            items_as_key: Some(true),
        }),
        ..Default::default()
    }
}

/// Moves `length` items from `from` to sit before `to`, both counted in the list before the
/// move.
fn mov(from: usize, length: usize, to: usize) -> Op {
    Op {
        kind: Kind::Mov as i32,
        mov: Some(Mov {
            from_index: Some(from as i32),
            length: Some(length as i32),
            to_index: Some(to as i32),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn item(uri: String) -> Item {
    Item {
        uri,
        attributes: None,
    }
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

    /// Applies rootlist ops the way Spotify does: in turn, each counted on the list the one
    /// before it left, a move placing its run before `to_index` of the list as it stood.
    fn apply(items: &[&str], ops: Vec<Op>) -> Vec<String> {
        let mut list: Vec<String> = items.iter().map(|item| item.to_string()).collect();
        for op in ops {
            if let Some(add) = op.add {
                let at = add.from_index.unwrap() as usize;
                for (offset, item) in add.items.into_iter().enumerate() {
                    list.insert(at + offset, item.uri);
                }
            } else if let Some(rem) = op.rem {
                let at = rem.from_index.unwrap() as usize;
                let gone: Vec<String> = list.drain(at..at + rem.length.unwrap() as usize).collect();
                let named: Vec<String> = rem.items.into_iter().map(|item| item.uri).collect();
                assert_eq!(gone, named, "a removal names what it takes out");
            } else if let Some(mov) = op.mov {
                let (from, length) = (
                    mov.from_index.unwrap() as usize,
                    mov.length.unwrap() as usize,
                );
                let to = mov.to_index.unwrap() as usize;
                let run: Vec<String> = list.drain(from..from + length).collect();
                let at = if to > from { to - length } else { to };
                list.splice(at..at, run);
            }
        }
        list
    }

    const ROOT: [&str; 6] = [
        "spotify:playlist:a",
        "spotify:start-group:rock:Rock",
        "spotify:playlist:b",
        "spotify:playlist:c",
        "spotify:end-group:rock",
        "spotify:playlist:d",
    ];

    fn planned(change: Change<'_>) -> Vec<String> {
        let items: Vec<String> = ROOT.iter().map(|item| item.to_string()).collect();
        apply(&ROOT, plan(&items, change).unwrap())
    }

    #[test]
    fn a_new_folder_goes_at_the_end_of_its_parent() {
        let list = planned(Change::Create {
            id: "new",
            name: "Road trip",
            parent: Some("rock"),
        });

        assert_eq!(
            lines(&outline_from(list.iter().map(String::as_str))),
            ["a", "[Rock]", "  b", "  c", "  [Road trip]", "d"]
        );
    }

    #[test]
    fn renaming_keeps_what_the_folder_holds() {
        let list = planned(Change::Rename {
            id: "rock",
            name: "Rock & Metal",
        });

        assert_eq!(list[1], "spotify:start-group:rock:Rock+%26+Metal");
        assert_eq!(
            lines(&outline_from(list.iter().map(String::as_str))),
            ["a", "[Rock & Metal]", "  b", "  c", "d"]
        );
    }

    #[test]
    fn deleting_leaves_the_playlists_where_they_were() {
        let list = planned(Change::Delete("rock"));

        assert_eq!(
            list,
            [
                "spotify:playlist:a",
                "spotify:playlist:b",
                "spotify:playlist:c",
                "spotify:playlist:d"
            ]
        );
    }

    #[test]
    fn a_playlist_moves_into_a_folder_and_out_to_the_end() {
        let into = Filed::Playlist(ItemId::provider("a"));
        let list = planned(Change::Move {
            entry: &into,
            folder: Some("rock"),
        });
        assert_eq!(
            lines(&outline_from(list.iter().map(String::as_str))),
            ["[Rock]", "  b", "  c", "  a", "d"]
        );

        let out = Filed::Playlist(ItemId::provider("b"));
        let list = planned(Change::Move {
            entry: &out,
            folder: None,
        });
        assert_eq!(
            lines(&outline_from(list.iter().map(String::as_str))),
            ["a", "[Rock]", "  c", "d", "b"]
        );
    }

    #[test]
    fn a_folder_never_moves_into_itself() {
        let items: Vec<String> = ROOT.iter().map(|item| item.to_string()).collect();
        let rock = Filed::Folder(ItemId::provider("rock"));
        let change = Change::Move {
            entry: &rock,
            folder: Some("rock"),
        };

        assert!(plan(&items, change).is_err());
    }

    #[test]
    fn folder_names_are_form_decoded() {
        assert_eq!(folder_name("Road+trip"), "Road trip");
        assert_eq!(folder_name("Rock%2FMetal"), "Rock/Metal");
        assert_eq!(folder_name("A%2BB"), "A+B");
        assert_eq!(folder_name(""), UNKNOWN);
    }
}
