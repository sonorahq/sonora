use std::collections::HashMap;

pub use music::Filed;
use music::{ItemId, OutlineEntry};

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

/// A change to the folders the provider confirmed. The library keeps it until the provider's
/// own listing shows it, and plays it over every listing read before then.
#[derive(Clone, Debug)]
pub enum OutlineChange {
    Add {
        id: ItemId,
        name: String,
        parent: Option<ItemId>,
    },
    Rename {
        id: ItemId,
        name: String,
    },
    Place {
        entry: Filed,
        folder: Option<ItemId>,
    },
    Dissolve(ItemId),
    /// A playlist that left the library.
    Forget(ItemId),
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

    pub fn apply(&mut self, change: &OutlineChange) {
        match change {
            OutlineChange::Add { id, name, parent } => {
                self.add(id.clone(), name.clone(), parent.clone())
            }
            OutlineChange::Rename { id, name } => self.rename(id, name.clone()),
            OutlineChange::Place { entry, folder } => self.place(entry.clone(), folder.clone()),
            OutlineChange::Dissolve(id) => self.dissolve(id),
            OutlineChange::Forget(playlist) => self.forget(playlist),
        }
    }

    /// Plays confirmed `changes` over this listing, oldest first, and answers how many leading
    /// ones it showed already, which the caller can let go. A listing shows a change only after
    /// the ones before it, so a later change is never let go while an earlier one is kept.
    pub fn settle(&mut self, changes: &[OutlineChange]) -> usize {
        let shown = changes
            .iter()
            .take_while(|change| self.shows(change))
            .count();
        for change in &changes[shown..] {
            self.apply(change);
        }
        shown
    }

    /// Whether the outline already shows `change`, as a listing that caught up with it does.
    fn shows(&self, change: &OutlineChange) -> bool {
        match change {
            OutlineChange::Add { id, .. } => self.folders.contains_key(id),
            OutlineChange::Rename { id, name } => self.folder(id).is_some_and(|f| f.name == *name),
            OutlineChange::Place {
                entry: Filed::Folder(id),
                ..
            } if !self.folders.contains_key(id) => false,
            OutlineChange::Place { entry, folder } => self.parent(entry) == folder.as_ref(),
            OutlineChange::Dissolve(id) => !self.folders.contains_key(id),
            OutlineChange::Forget(playlist) => !self.is_filed(playlist),
        }
    }

    /// The folder `entry` sits in, or `None` at the top level and for an entry the outline does
    /// not know.
    pub fn parent(&self, entry: &Filed) -> Option<&ItemId> {
        match entry {
            Filed::Playlist(id) => self.filed.get(id),
            Filed::Folder(id) => self.folders.get(id)?.parent.as_ref(),
        }
    }

    /// Whether `folder` is `inner` or holds it, however deep. A folder moved there would end up
    /// inside itself.
    pub fn holds(&self, folder: &ItemId, inner: &ItemId) -> bool {
        self.path(inner).iter().any(|step| step.id == *folder)
    }

    /// Adds an empty folder at the end of `parent`, or after the top-level folders, as a provider
    /// files a new one.
    fn add(&mut self, id: ItemId, name: String, parent: Option<ItemId>) {
        if self.folders.contains_key(&id) {
            return;
        }
        self.folders.insert(
            id.clone(),
            Folder {
                id: id.clone(),
                name,
                parent: None,
                entries: Vec::new(),
            },
        );
        self.attach(Filed::Folder(id), parent);
    }

    fn rename(&mut self, id: &ItemId, name: String) {
        if let Some(folder) = self.folders.get_mut(id) {
            folder.name = name;
        }
    }

    /// Moves `entry` to the end of `folder`, or to the top level. A move into the entry itself
    /// or a folder inside it is ignored, and so is a move of a folder or into a folder the
    /// outline does not know, since a listing that no longer has the folder holds the truth.
    fn place(&mut self, entry: Filed, folder: Option<ItemId>) {
        let ignored = match (&entry, &folder) {
            (_, Some(into)) if !self.folders.contains_key(into) => true,
            (Filed::Folder(moved), _) if !self.folders.contains_key(moved) => true,
            (Filed::Folder(moved), Some(into)) => self.holds(moved, into),
            _ => false,
        };
        if ignored {
            return;
        }
        self.detach(&entry);
        self.attach(entry, folder);
    }

    /// Takes a playlist that left the library out of the folder it sat in.
    fn forget(&mut self, playlist: &ItemId) {
        self.detach(&Filed::Playlist(playlist.clone()));
    }

    /// Takes the folder `id` out and moves what it held to the end of the folder around it, the
    /// way deleting a folder leaves its playlists in the library.
    fn dissolve(&mut self, id: &ItemId) {
        let entry = Filed::Folder(id.clone());
        let parent = self.parent(&entry).cloned();
        self.detach(&entry);
        let Some(folder) = self.folders.remove(id) else {
            return;
        };
        self.filed.retain(|_, holder| holder != id);
        for inner in folder.entries {
            if let Filed::Folder(inner) = &inner
                && let Some(moved) = self.folders.get_mut(inner)
            {
                moved.parent = None;
            }
            self.attach(inner, parent.clone());
        }
    }

    /// Takes `entry` out of the folder or top level it sits in.
    fn detach(&mut self, entry: &Filed) {
        match self.parent(entry).cloned() {
            Some(parent) => {
                if let Some(holder) = self.folders.get_mut(&parent) {
                    holder.entries.retain(|inner| inner != entry);
                }
            }
            None => self
                .top
                .retain(|id| !matches!(entry, Filed::Folder(folder) if folder == id)),
        }
        match entry {
            Filed::Playlist(id) => {
                self.filed.remove(id);
            }
            Filed::Folder(id) => {
                if let Some(folder) = self.folders.get_mut(id) {
                    folder.parent = None;
                }
            }
        }
    }

    /// Puts `entry`, which sits nowhere yet, at the end of `folder` or of the top level.
    fn attach(&mut self, entry: Filed, folder: Option<ItemId>) {
        let folder = folder.filter(|id| self.folders.contains_key(id));
        match &entry {
            Filed::Playlist(id) => {
                if let Some(folder) = &folder {
                    self.filed.insert(id.clone(), folder.clone());
                }
            }
            Filed::Folder(id) => {
                if let Some(moved) = self.folders.get_mut(id) {
                    moved.parent = folder.clone();
                }
                if folder.is_none() {
                    self.top.push(id.clone());
                }
            }
        }
        if let Some(holder) = folder.and_then(|folder| self.folders.get_mut(&folder)) {
            holder.entries.push(entry);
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

#[cfg(test)]
mod tests {
    use music::PlaylistFolder;

    use super::*;

    fn id(text: &str) -> ItemId {
        ItemId::provider(text)
    }

    /// Rock holds playlist a and folder Punk, which holds playlist b.
    fn outline() -> Outline {
        Outline::read(vec![OutlineEntry::Folder(PlaylistFolder {
            id: id("rock"),
            name: "Rock".into(),
            entries: vec![
                OutlineEntry::Playlist(id("a")),
                OutlineEntry::Folder(PlaylistFolder {
                    id: id("punk"),
                    name: "Punk".into(),
                    entries: vec![OutlineEntry::Playlist(id("b"))],
                }),
            ],
        })])
    }

    #[test]
    fn a_dissolved_folder_leaves_its_contents_to_its_parent() {
        let mut outline = outline();
        outline.dissolve(&id("punk"));

        assert!(outline.folder(&id("punk")).is_none());
        assert_eq!(outline.parent(&Filed::Playlist(id("b"))), Some(&id("rock")));
        assert_eq!(
            outline.folder(&id("rock")).unwrap().entries,
            [Filed::Playlist(id("a")), Filed::Playlist(id("b"))]
        );

        outline.dissolve(&id("rock"));
        assert!(outline.is_empty());
        assert!(!outline.is_filed(&id("a")));
        assert!(!outline.is_filed(&id("b")));
    }

    #[test]
    fn a_folder_moves_out_but_never_into_itself() {
        let mut outline = outline();
        outline.place(Filed::Folder(id("rock")), Some(id("punk")));
        assert_eq!(outline.top(), [id("rock")]);

        outline.place(Filed::Folder(id("punk")), None);
        assert_eq!(outline.top(), [id("rock"), id("punk")]);
        assert_eq!(outline.parent(&Filed::Folder(id("punk"))), None);
        assert_eq!(outline.playlists_in(&id("rock")), [&id("a")]);
    }

    /// A folder delete moves what the outline holds, so a playlist that left the library must
    /// not stay behind in its folder.
    #[test]
    fn a_forgotten_playlist_leaves_its_folder() {
        let mut outline = outline();
        outline.forget(&id("b"));

        assert!(outline.folder(&id("punk")).unwrap().entries.is_empty());
        assert!(!outline.is_filed(&id("b")));
    }

    /// A listing read before the provider caught up must not undo a confirmed move, or a folder
    /// delete on Apple would miss the playlist and Apple would delete it with the folder.
    #[test]
    fn a_confirmed_move_is_played_over_a_stale_listing() {
        let change = OutlineChange::Place {
            entry: Filed::Playlist(id("a")),
            folder: Some(id("punk")),
        };
        let mut stale = outline();
        assert!(!stale.shows(&change));

        stale.apply(&change);
        assert!(stale.shows(&change));
        assert_eq!(
            stale.folder(&id("punk")).unwrap().entries,
            [Filed::Playlist(id("b")), Filed::Playlist(id("a"))]
        );
    }

    /// A move there and back leaves the listing where it started, which shows the second move
    /// but not the first. Letting the second go alone would put the playlist in the wrong folder,
    /// and a delete of the right one would then take it along.
    #[test]
    fn a_move_there_and_back_is_never_half_let_go() {
        let place = |folder: &str| OutlineChange::Place {
            entry: Filed::Playlist(id("b")),
            folder: Some(id(folder)),
        };
        let changes = [place("rock"), place("punk")];
        let mut listing = outline();

        assert_eq!(listing.settle(&changes), 0);
        assert_eq!(listing.parent(&Filed::Playlist(id("b"))), Some(&id("punk")));
    }

    /// A playlist moved into a folder that was deleted before the listing showed the move sits
    /// where the delete put it, so playing the old move over a listing without the folder must
    /// leave it there rather than send it to the top level.
    #[test]
    fn a_move_into_a_deleted_folder_leaves_the_playlist_where_the_delete_put_it() {
        let changes = [
            OutlineChange::Place {
                entry: Filed::Playlist(id("a")),
                folder: Some(id("punk")),
            },
            OutlineChange::Dissolve(id("punk")),
        ];
        let mut listing = Outline::read(vec![OutlineEntry::Folder(PlaylistFolder {
            id: id("rock"),
            name: "Rock".into(),
            entries: vec![
                OutlineEntry::Playlist(id("a")),
                OutlineEntry::Playlist(id("b")),
            ],
        })]);

        listing.settle(&changes);
        assert_eq!(listing.parent(&Filed::Playlist(id("a"))), Some(&id("rock")));
    }
}
