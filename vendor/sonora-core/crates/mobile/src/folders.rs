//! The folders an account files its playlists into, which the phone shows and does not change. The
//! desktop app's own index of them, which also changes them, is `logic::outline`.

use std::collections::{HashMap, HashSet};

use music::{ItemId, OutlineEntry, Playlist};

use crate::arrange::{self, Arrangement};
use crate::models::Copier;

/// A folder of playlists as a row shows it.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct PlaylistFolder {
    pub provider: String,
    pub id: String,
    pub name: String,
    /// How many playlists and folders sit directly inside.
    pub playlists: u32,
    pub folders: u32,
    /// The names and owners of the playlists inside, however deep, for a search in the list.
    pub inside: Vec<String>,
}

/// A row of a list of playlists.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum PlaylistRow {
    Folder { folder: PlaylistFolder },
    Playlist { playlist: crate::Playlist },
}

/// What sits directly inside a folder, in the provider's order.
#[derive(Debug, Default)]
struct Folder {
    name: String,
    playlists: Vec<ItemId>,
    folders: Vec<ItemId>,
}

/// How an account files its playlists. It names them by id only, and one it does not name sits at
/// the top level.
#[derive(Debug, Default)]
pub(crate) struct Outline {
    held: HashMap<ItemId, Folder>,
    top: Vec<ItemId>,
    filed: HashSet<ItemId>,
}

impl Outline {
    pub fn read(entries: Vec<OutlineEntry>) -> Self {
        let mut outline = Self::default();
        for entry in entries {
            if let OutlineEntry::Folder(folder) = entry
                && !outline.held.contains_key(&folder.id)
            {
                outline.top.push(folder.id.clone());
                outline.file(folder);
            }
        }
        outline
    }

    /// Takes in `folder` and everything inside it. A folder seen before is left out, so one that
    /// is listed inside itself cannot loop.
    fn file(&mut self, folder: music::PlaylistFolder) {
        self.held.insert(folder.id.clone(), Folder::default());
        let mut read = Folder {
            name: folder.name,
            ..Folder::default()
        };
        for entry in folder.entries {
            match entry {
                OutlineEntry::Playlist(id) => {
                    self.filed.insert(id.clone());
                    read.playlists.push(id);
                }
                OutlineEntry::Folder(inner) if !self.held.contains_key(&inner.id) => {
                    read.folders.push(inner.id.clone());
                    self.file(inner);
                }
                OutlineEntry::Folder(_) => {}
            }
        }
        self.held.insert(folder.id, read);
    }

    /// How many folders there are at the top level.
    pub fn len(&self) -> usize {
        self.top.len()
    }

    /// The top level of `playlists`: the folders first and then what sits in none, in the order
    /// and with the filters the listener chose.
    pub fn top(
        &self,
        playlists: &[Playlist],
        wanted: &Arrangement,
        copier: &Copier,
    ) -> Vec<PlaylistRow> {
        let loose = playlists
            .iter()
            .filter(|playlist| !self.filed.contains(&playlist.id))
            .cloned()
            .collect();
        self.rows(&self.top, loose, playlists, wanted, copier)
    }

    /// What sits directly in the folder `id`, folders first and each in the provider's order.
    /// Nothing when the library has no such folder.
    pub fn inside(
        &self,
        id: &str,
        playlists: &[Playlist],
        copier: &Copier,
    ) -> Option<Vec<PlaylistRow>> {
        let folder = self.held.get(&ItemId::provider(id))?;
        let held = known(&folder.playlists, playlists);
        Some(self.rows(
            &folder.folders,
            held,
            playlists,
            &Arrangement::default(),
            copier,
        ))
    }

    fn rows(
        &self,
        folders: &[ItemId],
        held: Vec<Playlist>,
        playlists: &[Playlist],
        wanted: &Arrangement,
        copier: &Copier,
    ) -> Vec<PlaylistRow> {
        let filtered = wanted.sieve.by_you || wanted.sieve.tracks.is_some();
        let shown: Vec<PlaylistFolder> = folders
            .iter()
            .filter_map(|id| {
                let folder = self.held.get(id)?;
                let mut inside = Vec::new();
                self.gather(folder, &mut inside);
                let inside = known(&inside, playlists);
                let kept = arrange::playlists(&inside, wanted);
                // A filter keeps a folder for the sake of a playlist inside it.
                (!filtered || !kept.is_empty()).then(|| PlaylistFolder {
                    provider: copier.slug.to_owned(),
                    id: id.as_str().to_owned(),
                    name: folder.name.clone(),
                    playlists: known(&folder.playlists, playlists).len() as u32,
                    folders: folder.folders.len() as u32,
                    inside: kept
                        .iter()
                        .flat_map(|row| [&inside[*row].name, &inside[*row].owner])
                        .cloned()
                        .collect(),
                })
            })
            .collect();
        let names: Vec<&str> = shown.iter().map(|folder| folder.name.as_str()).collect();
        let folders = arrange::folders(&names, wanted).into_iter();
        let folders = folders.map(|row| PlaylistRow::Folder {
            folder: shown[row].clone(),
        });
        let listed = arrange::playlists(&held, wanted).into_iter();
        let listed = listed.map(|row| PlaylistRow::Playlist {
            playlist: copier.playlist(&held[row]),
        });
        folders.chain(listed).collect()
    }

    /// Adds every playlist in `folder` to `found`, however deep.
    fn gather(&self, folder: &Folder, found: &mut Vec<ItemId>) {
        found.extend(folder.playlists.iter().cloned());
        for inner in folder.folders.iter().filter_map(|id| self.held.get(id)) {
            self.gather(inner, found);
        }
    }
}

/// The playlists `ids` name, in that order, without those the library does not list.
fn known(ids: &[ItemId], playlists: &[Playlist]) -> Vec<Playlist> {
    let by_id: HashMap<&ItemId, &Playlist> = playlists
        .iter()
        .map(|playlist| (&playlist.id, playlist))
        .collect();
    ids.iter()
        .filter_map(|id| by_id.get(id).copied().cloned())
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::arrange::{Sieve, SortField, Sorting, find_playlists};
    use crate::session::Accounts;

    fn list(id: &str) -> OutlineEntry {
        OutlineEntry::Playlist(ItemId::provider(id))
    }

    fn folder(id: &str, entries: Vec<OutlineEntry>) -> OutlineEntry {
        OutlineEntry::Folder(music::PlaylistFolder {
            id: ItemId::provider(id),
            name: id.to_owned(),
            entries,
        })
    }

    pub fn playlist(id: &str, owned: bool) -> Playlist {
        Playlist {
            id: ItemId::provider(id),
            name: format!("List {id}"),
            owned,
            ..Playlist::default()
        }
    }

    /// "Rock" holds "a", a playlist the library has not, and "Punk" with "b". "Ambient" is empty.
    pub fn entries() -> Vec<OutlineEntry> {
        let punk = folder("Punk", vec![list("b"), folder("Rock", vec![list("c")])]);
        vec![
            list("c"),
            folder("Rock", vec![punk, list("gone"), list("a")]),
            folder("Ambient", vec![]),
        ]
    }

    /// The rows by name, with a slash after a folder's.
    pub fn names(rows: &[PlaylistRow]) -> Vec<String> {
        let name = |row: &PlaylistRow| match row {
            PlaylistRow::Folder { folder } => format!("{}/", folder.name),
            PlaylistRow::Playlist { playlist } => playlist.id.clone(),
        };
        rows.iter().map(name).collect()
    }

    fn library() -> [Playlist; 4] {
        [
            playlist("d", true),
            playlist("b", false),
            playlist("a", true),
            playlist("c", false),
        ]
    }

    #[test]
    fn folders_come_first_and_a_filed_playlist_is_listed_only_inside() {
        let accounts = Accounts::of(Vec::new());
        let (outline, copier, lists) =
            (Outline::read(entries()), accounts.copier("one"), library());
        let top = outline.top(&lists, &Arrangement::default(), &copier);
        assert_eq!(names(&top), ["Rock/", "Ambient/", "d", "c"]);
        let PlaylistRow::Folder { folder } = &top[0] else {
            panic!("no folder")
        };
        assert_eq!(
            (folder.playlists, folder.folders),
            (1, 1),
            "a playlist the library lacks does not count"
        );
        let inside = |id: &str| outline.inside(id, &lists, &copier).map(|rows| names(&rows));
        assert_eq!(inside("Rock").unwrap(), ["Punk/", "a"]);
        assert_eq!(
            inside("Punk").unwrap(),
            ["b"],
            "a folder listed inside itself is left out"
        );
        assert_eq!(inside("Ambient").unwrap(), [""; 0]);
        assert_eq!(inside("Jazz"), None);
    }

    #[test]
    fn an_order_by_name_reaches_the_folders_and_a_filter_looks_into_them() {
        let accounts = Accounts::of(Vec::new());
        let (outline, copier, lists) =
            (Outline::read(entries()), accounts.copier("one"), library());
        let top = |sorting, by_you| {
            let wanted = Arrangement {
                sorting,
                sieve: Sieve {
                    by_you,
                    ..Sieve::default()
                },
                ..Arrangement::default()
            };
            outline.top(&lists, &wanted, &copier)
        };
        let by = |field, descending| Some(Sorting { field, descending });
        assert_eq!(
            names(&top(by(SortField::Name, false), false)),
            ["Ambient/", "Rock/", "c", "d"]
        );
        assert_eq!(
            names(&top(by(SortField::Name, true), false)),
            ["Rock/", "Ambient/", "d", "c"]
        );
        assert_eq!(
            names(&top(by(SortField::Tracks, true), false))[..2],
            ["Rock/", "Ambient/"]
        );
        let mine = top(None, true);
        assert_eq!(names(&mine), ["Rock/", "d"]);
        assert_eq!(
            find_playlists(mine, "list b".into()),
            [0; 0],
            "the filter hides that one"
        );
    }

    #[test]
    fn a_search_finds_a_folder_by_its_name_and_by_what_is_in_it() {
        let accounts = Accounts::of(Vec::new());
        let rows = Outline::read(entries()).top(
            &library(),
            &Arrangement::default(),
            &accounts.copier("one"),
        );
        assert_eq!(find_playlists(rows.clone(), "ambi".into()), [1]);
        assert_eq!(find_playlists(rows.clone(), "List B".into()), [0]);
        assert_eq!(find_playlists(rows, "list".into()), [0, 2, 3]);
    }
}
