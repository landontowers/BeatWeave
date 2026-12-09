//! How the library is organised: folders and crates, kept in `organization.json` beside the
//! library index.
//!
//! **Folders** nest, and each song is in at most one of them (a song in none is at the top
//! level). They exist only in the library: files stay where they are on disk. **Crates** are
//! named lists of songs; a song can be in any number of crates. Both refer to songs by their
//! fingerprint (`content_hash`), so they survive a file being moved and re-found.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryFolder {
    pub id: String,
    pub name: String,
    /// The folder it is in; `None` at the top level.
    pub parent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryCrate {
    pub id: String,
    pub name: String,
    /// Fingerprints, in the crate's order, each at most once.
    pub songs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchedFolder {
    /// Normalized filesystem path of the folder that was added to the library.
    pub path: String,
    /// Library folder id it was imported into (`None` = top level).
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LibraryOrganization {
    #[serde(default)]
    pub folders: Vec<LibraryFolder>,
    /// Fingerprint → folder id, for songs in a folder.
    #[serde(default)]
    pub song_folders: BTreeMap<String, String>,
    #[serde(default)]
    pub crates: Vec<LibraryCrate>,
    /// Filesystem folders added to the library, rescanned on app launch for new tracks.
    #[serde(default)]
    pub watched_folders: Vec<WatchedFolder>,
}

/// A change to the library's organisation, as the UI asks for it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OrganizeAction {
    CreateFolder {
        name: String,
        parent: Option<String>,
    },
    RenameFolder {
        id: String,
        name: String,
    },
    /// Into `parent` (`None`: the top level).
    MoveFolder {
        id: String,
        parent: Option<String>,
    },
    /// Its songs and folders move up into its parent; no song leaves the library.
    DeleteFolder {
        id: String,
    },
    /// Into `folder` (`None`: the top level).
    MoveSongs {
        hashes: Vec<String>,
        folder: Option<String>,
    },
    CreateCrate {
        name: String,
    },
    RenameCrate {
        id: String,
        name: String,
    },
    DeleteCrate {
        id: String,
    },
    AddToCrate {
        id: String,
        hashes: Vec<String>,
    },
    RemoveFromCrate {
        id: String,
        hashes: Vec<String>,
    },
}

fn new_id(prefix: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{prefix}{:x}", nanos.wrapping_mul(31).wrapping_add(n))
}

fn clean_name(name: &str, what: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("a {what} needs a name"));
    }
    Ok(name.to_string())
}

impl LibraryOrganization {
    pub fn folder(&self, id: &str) -> Option<&LibraryFolder> {
        self.folders.iter().find(|f| f.id == id)
    }

    fn need_folder(&self, id: &str) -> Result<&LibraryFolder, String> {
        self.folder(id).ok_or_else(|| "that folder no longer exists".to_string())
    }

    fn need_crate(&mut self, id: &str) -> Result<&mut LibraryCrate, String> {
        self.crates.iter_mut().find(|c| c.id == id).ok_or_else(|| "that crate no longer exists".to_string())
    }

    /// The folder named `name` (ignoring case) directly in `parent`, other than `except`.
    fn sibling(&self, parent: Option<&str>, name: &str, except: Option<&str>) -> Option<&LibraryFolder> {
        self.folders.iter().find(|f| {
            f.parent.as_deref() == parent && f.name.eq_ignore_ascii_case(name) && Some(f.id.as_str()) != except
        })
    }

    /// Whether `id` is `ancestor` or inside it.
    fn is_within(&self, id: &str, ancestor: &str) -> bool {
        let mut cur = Some(id.to_string());
        let mut seen = HashSet::new();
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            if !seen.insert(c.clone()) {
                return false;
            }
            cur = self.folder(&c).and_then(|f| f.parent.clone());
        }
        false
    }

    /// The folder `name` directly in `parent`, made if there is none. Returns its id.
    pub fn ensure_folder(&mut self, name: &str, parent: Option<&str>) -> String {
        if let Some(f) = self.sibling(parent, name, None) {
            return f.id.clone();
        }
        let id = new_id("f");
        self.folders.push(LibraryFolder { id: id.clone(), name: name.to_string(), parent: parent.map(str::to_string) });
        id
    }

    /// Applies `action`; returns the id of a folder or crate it made.
    pub fn apply(&mut self, action: OrganizeAction) -> Result<Option<String>, String> {
        match action {
            OrganizeAction::CreateFolder { name, parent } => {
                let name = clean_name(&name, "folder")?;
                if let Some(p) = &parent {
                    self.need_folder(p)?;
                }
                if self.sibling(parent.as_deref(), &name, None).is_some() {
                    return Err(format!("there is already a folder named “{name}” there"));
                }
                let id = new_id("f");
                self.folders.push(LibraryFolder { id: id.clone(), name, parent });
                Ok(Some(id))
            }
            OrganizeAction::RenameFolder { id, name } => {
                let name = clean_name(&name, "folder")?;
                let parent = self.need_folder(&id)?.parent.clone();
                if self.sibling(parent.as_deref(), &name, Some(&id)).is_some() {
                    return Err(format!("there is already a folder named “{name}” there"));
                }
                if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
                    f.name = name;
                }
                Ok(None)
            }
            OrganizeAction::MoveFolder { id, parent } => {
                let name = self.need_folder(&id)?.name.clone();
                if let Some(p) = &parent {
                    self.need_folder(p)?;
                    if self.is_within(p, &id) {
                        return Err("a folder can't go inside itself".into());
                    }
                }
                if self.sibling(parent.as_deref(), &name, Some(&id)).is_some() {
                    return Err(format!("there is already a folder named “{name}” there"));
                }
                if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
                    f.parent = parent;
                }
                Ok(None)
            }
            OrganizeAction::DeleteFolder { id } => {
                let parent = self.need_folder(&id)?.parent.clone();
                // Its folders move up, taking a free name if their own is taken there.
                let children: Vec<String> = self
                    .folders
                    .iter()
                    .filter(|f| f.parent.as_deref() == Some(id.as_str()))
                    .map(|f| f.id.clone())
                    .collect();
                self.folders.retain(|f| f.id != id);
                for child in children {
                    let base = self.folder(&child).map(|f| f.name.clone()).unwrap_or_default();
                    let mut name = base.clone();
                    let mut n = 2;
                    while self.sibling(parent.as_deref(), &name, Some(&child)).is_some() {
                        name = format!("{base} ({n})");
                        n += 1;
                    }
                    if let Some(f) = self.folders.iter_mut().find(|f| f.id == child) {
                        f.parent = parent.clone();
                        f.name = name;
                    }
                }
                for folder in self.song_folders.values_mut() {
                    if *folder == id {
                        folder.clone_from(parent.as_ref().unwrap_or(&String::new()));
                    }
                }
                self.song_folders.retain(|_, f| !f.is_empty());
                Ok(None)
            }
            OrganizeAction::MoveSongs { hashes, folder } => {
                if let Some(f) = &folder {
                    self.need_folder(f)?;
                }
                for h in hashes {
                    match &folder {
                        Some(f) => self.song_folders.insert(h, f.clone()),
                        None => self.song_folders.remove(&h),
                    };
                }
                Ok(None)
            }
            OrganizeAction::CreateCrate { name } => {
                let name = clean_name(&name, "crate")?;
                if self.crates.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
                    return Err(format!("there is already a crate named “{name}”"));
                }
                let id = new_id("c");
                self.crates.push(LibraryCrate { id: id.clone(), name, songs: Vec::new() });
                Ok(Some(id))
            }
            OrganizeAction::RenameCrate { id, name } => {
                let name = clean_name(&name, "crate")?;
                if self.crates.iter().any(|c| c.id != id && c.name.eq_ignore_ascii_case(&name)) {
                    return Err(format!("there is already a crate named “{name}”"));
                }
                self.need_crate(&id)?.name = name;
                Ok(None)
            }
            OrganizeAction::DeleteCrate { id } => {
                self.need_crate(&id)?;
                self.crates.retain(|c| c.id != id);
                Ok(None)
            }
            OrganizeAction::AddToCrate { id, hashes } => {
                let c = self.need_crate(&id)?;
                for h in hashes {
                    if !c.songs.contains(&h) {
                        c.songs.push(h);
                    }
                }
                Ok(None)
            }
            OrganizeAction::RemoveFromCrate { id, hashes } => {
                self.need_crate(&id)?.songs.retain(|h| !hashes.contains(h));
                Ok(None)
            }
        }
    }

    /// Drops a song that left the library from its folder and every crate.
    pub fn forget_song(&mut self, hash: &str) {
        self.song_folders.remove(hash);
        for c in &mut self.crates {
            c.songs.retain(|h| h != hash);
        }
    }

    /// Records a filesystem folder added to the library; returns `true` if `watched_folders` changed.
    pub fn watch_folder(&mut self, path: String, folder: Option<String>) -> bool {
        if let Some(existing) = self.watched_folders.iter_mut().find(|w| w.path == path) {
            if existing.folder != folder {
                existing.folder = folder;
                return true;
            }
            return false;
        }
        self.watched_folders.push(WatchedFolder { path, folder });
        true
    }

    /// Drops references to songs not in `known`, and to folders that no longer exist.
    pub fn prune(&mut self, known: &HashSet<String>) {
        let folders: HashSet<String> = self.folders.iter().map(|f| f.id.clone()).collect();
        self.song_folders.retain(|h, f| known.contains(h) && folders.contains(f));
        for c in &mut self.crates {
            c.songs.retain(|h| known.contains(h));
        }
        let ids = folders;
        for f in &mut self.folders {
            if f.parent.as_ref().is_some_and(|p| !ids.contains(p)) {
                f.parent = None;
            }
        }
        for w in &mut self.watched_folders {
            if w.folder.as_ref().is_some_and(|f| !ids.contains(f)) {
                w.folder = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(org: &mut LibraryOrganization, action: OrganizeAction) -> String {
        org.apply(action).unwrap().unwrap()
    }

    #[test]
    fn folders_nest_rename_move_and_delete_without_losing_songs() {
        let mut org = LibraryOrganization::default();
        let house = make(&mut org, OrganizeAction::CreateFolder { name: "House".into(), parent: None });
        let deep = make(&mut org, OrganizeAction::CreateFolder { name: "Deep".into(), parent: Some(house.clone()) });
        assert!(org.apply(OrganizeAction::CreateFolder { name: " house ".into(), parent: None }).is_err(), "taken");
        assert!(org.apply(OrganizeAction::CreateFolder { name: "  ".into(), parent: None }).is_err(), "no name");
        org.apply(OrganizeAction::MoveSongs { hashes: vec!["a".into()], folder: Some(deep.clone()) }).unwrap();
        org.apply(OrganizeAction::MoveSongs { hashes: vec!["b".into()], folder: Some(house.clone()) }).unwrap();

        assert!(
            org.apply(OrganizeAction::MoveFolder { id: house.clone(), parent: Some(deep.clone()) }).is_err(),
            "a cycle"
        );
        org.apply(OrganizeAction::RenameFolder { id: deep.clone(), name: "Deep house".into() }).unwrap();
        assert_eq!(org.folder(&deep).unwrap().name, "Deep house");

        // Deleting House moves Deep house and song b up to the top level.
        org.apply(OrganizeAction::DeleteFolder { id: house.clone() }).unwrap();
        assert_eq!(org.folder(&deep).unwrap().parent, None);
        assert_eq!(org.song_folders.get("a"), Some(&deep));
        assert_eq!(org.song_folders.get("b"), None);
        assert!(org.folder(&house).is_none());
    }

    #[test]
    fn a_folder_moved_up_onto_a_taken_name_gets_a_free_one() {
        let mut org = LibraryOrganization::default();
        let a = make(&mut org, OrganizeAction::CreateFolder { name: "Edits".into(), parent: None });
        let b = make(&mut org, OrganizeAction::CreateFolder { name: "Old".into(), parent: None });
        let inner = make(&mut org, OrganizeAction::CreateFolder { name: "Edits".into(), parent: Some(b.clone()) });
        org.apply(OrganizeAction::DeleteFolder { id: b }).unwrap();
        assert_eq!(org.folder(&inner).unwrap().name, "Edits (2)");
        assert_eq!(org.folder(&a).unwrap().name, "Edits");
    }

    #[test]
    fn a_song_can_be_in_many_crates_but_once_in_each() {
        let mut org = LibraryOrganization::default();
        let warm = make(&mut org, OrganizeAction::CreateCrate { name: "Warm up".into() });
        let peak = make(&mut org, OrganizeAction::CreateCrate { name: "Peak".into() });
        assert!(org.apply(OrganizeAction::CreateCrate { name: "peak".into() }).is_err());
        for id in [&warm, &peak] {
            org.apply(OrganizeAction::AddToCrate { id: id.clone(), hashes: vec!["a".into(), "b".into(), "a".into()] })
                .unwrap();
        }
        assert_eq!(org.crates[0].songs, vec!["a", "b"]);
        org.apply(OrganizeAction::RemoveFromCrate { id: warm.clone(), hashes: vec!["a".into()] }).unwrap();
        assert_eq!((org.crates[0].songs.len(), org.crates[1].songs.len()), (1, 2));

        org.forget_song("b");
        assert!(org.crates.iter().all(|c| !c.songs.contains(&"b".to_string())));
        org.apply(OrganizeAction::DeleteCrate { id: peak }).unwrap();
        assert_eq!(org.crates.len(), 1);
    }

    #[test]
    fn pruning_drops_songs_that_left_the_library() {
        let mut org = LibraryOrganization::default();
        let f = make(&mut org, OrganizeAction::CreateFolder { name: "F".into(), parent: None });
        let c = make(&mut org, OrganizeAction::CreateCrate { name: "C".into() });
        org.apply(OrganizeAction::MoveSongs { hashes: vec!["a".into(), "gone".into()], folder: Some(f) }).unwrap();
        org.apply(OrganizeAction::AddToCrate { id: c, hashes: vec!["a".into(), "gone".into()] }).unwrap();
        org.prune(&["a".to_string()].into_iter().collect());
        assert_eq!(org.song_folders.len(), 1);
        assert_eq!(org.crates[0].songs, vec!["a"]);
    }
}
