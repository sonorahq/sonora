use std::collections::HashMap;

use music::{ItemId, OutlineEntry};

/// One row inside a folder: a playlist or another folder, by id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filed {
    Playlist(ItemId),
    Folder(ItemId),
}

/// A folder of playlists as a page shows it.
#[derive(Clone, Debug)]
pub struct Folder {
    pub id: ItemId,
    pub name: String,
    /// The folder this one sits in, or `None` at the top level.
    pub parent: Option<ItemId>,
    /// What sits directly inside, in the provider's order.
    pub entries: Vec<Filed>,
}

impl Folder {
    /// How many playlists sit directly inside, leaving out those in a folder further down.
    pub fn playlists(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry, Filed::Playlist(_)))
            .count()
    }

    /// How many folders sit directly inside.
    pub fn folders(&self) -> usize {
        self.entries.len() - self.playlists()
    }
}

/// How a shelf's playlists are filed into folders. It names playlists by id only, so the shelf's
/// playlist list stays flat and every page that reads it keeps working. A playlist the outline
/// does not name, such as one made after it was read, sits at the top level.
#[derive(Default)]
pub struct Outline {
    folders: HashMap<ItemId, Folder>,
    /// The top-level folders in the provider's order.
    top: Vec<ItemId>,
    /// The folder each filed playlist sits in.
    filed: HashMap<ItemId, ItemId>,
}

impl Outline {
    /// Indexes the tree a provider listed, so a page that shows one folder never walks the rest.
    pub fn read(entries: Vec<OutlineEntry>) -> Self {
        let mut outline = Self::default();
        for entry in entries {
            if let OutlineEntry::Folder(folder) = entry
                && !outline.folders.contains_key(&folder.id)
            {
                outline.top.push(folder.id.clone());
                outline.file(folder, None);
            }
        }
        outline
    }

    /// Whether there are no folders at all, as on a provider without them.
    pub fn is_empty(&self) -> bool {
        self.folders.is_empty()
    }

    /// The folders at the top level, in the provider's order.
    pub fn top(&self) -> &[ItemId] {
        &self.top
    }

    pub fn folder(&self, id: &ItemId) -> Option<&Folder> {
        self.folders.get(id)
    }

    /// Whether `playlist` sits inside a folder, where the folder lists it rather than the top
    /// level.
    pub fn is_filed(&self, playlist: &ItemId) -> bool {
        self.filed.contains_key(playlist)
    }

    /// The folders leading to `id`, outermost first and the folder itself last. Empty when no
    /// folder answers to `id`.
    pub fn path(&self, id: &ItemId) -> Vec<&Folder> {
        let mut path = Vec::new();
        let mut step = self.folders.get(id);
        while let Some(folder) = step {
            path.push(folder);
            step = folder
                .parent
                .as_ref()
                .and_then(|parent| self.folders.get(parent));
        }
        path.reverse();
        path
    }

    /// Every folder, top-level ones first and each followed by the folders inside it.
    pub fn folders(&self) -> Vec<&Folder> {
        let mut found = Vec::with_capacity(self.folders.len());
        let mut waiting: Vec<&ItemId> = self.top.iter().rev().collect();
        while let Some(id) = waiting.pop() {
            let Some(folder) = self.folders.get(id) else {
                continue;
            };
            found.push(folder);
            waiting.extend(folder.entries.iter().rev().filter_map(|entry| match entry {
                Filed::Folder(id) => Some(id),
                Filed::Playlist(_) => None,
            }));
        }
        found
    }

    /// Every playlist inside `folder`, however deep, in the provider's order.
    pub fn playlists_in(&self, folder: &ItemId) -> Vec<&ItemId> {
        let mut found = Vec::new();
        self.gather(folder, &mut found);
        found
    }

    fn gather<'a>(&'a self, folder: &ItemId, found: &mut Vec<&'a ItemId>) {
        let Some(folder) = self.folders.get(folder) else {
            return;
        };
        for entry in &folder.entries {
            match entry {
                Filed::Playlist(id) => found.push(id),
                Filed::Folder(id) => self.gather(id, found),
            }
        }
    }

    /// Indexes `folder` and everything inside it. A folder id seen before is skipped, so a tree
    /// that names a folder inside itself cannot loop.
    fn file(&mut self, folder: music::PlaylistFolder, parent: Option<ItemId>) {
        if self.folders.contains_key(&folder.id) {
            return;
        }
        self.folders.insert(
            folder.id.clone(),
            Folder {
                id: folder.id.clone(),
                name: folder.name,
                parent,
                entries: Vec::new(),
            },
        );
        let mut entries = Vec::with_capacity(folder.entries.len());
        for entry in folder.entries {
            match entry {
                OutlineEntry::Playlist(id) => {
                    self.filed.insert(id.clone(), folder.id.clone());
                    entries.push(Filed::Playlist(id));
                }
                OutlineEntry::Folder(inner) if !self.folders.contains_key(&inner.id) => {
                    entries.push(Filed::Folder(inner.id.clone()));
                    self.file(inner, Some(folder.id.clone()));
                }
                OutlineEntry::Folder(_) => {}
            }
        }
        if let Some(filed) = self.folders.get_mut(&folder.id) {
            filed.entries = entries;
        }
    }
}
