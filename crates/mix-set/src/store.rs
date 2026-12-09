//! The library's saved transitions: one `<id>.trans` file each, in `<data dir>/transitions`.

use std::path::{Path, PathBuf};

use crate::SetError;
use crate::transition::{Transition, new_transition_id};

/// Where BeatWeave keeps library data shared by every mix and setlist.
///
/// `$DJMIX_DATA_DIR` when set; otherwise macOS: `~/Library/Application Support/BeatWeave`;
/// Linux: `$XDG_DATA_HOME/beatweave`, else `~/.local/share/beatweave` (migrating once from
/// legacy `DjMixScripter` / `djmixscripter` directories if present).
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("DJMIX_DATA_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let (new_dir, legacy) = if cfg!(target_os = "macos") {
        (
            home.join("Library/Application Support/BeatWeave"),
            home.join("Library/Application Support/DjMixScripter"),
        )
    } else if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        let xdg = PathBuf::from(xdg);
        (xdg.join("beatweave"), xdg.join("djmixscripter"))
    } else {
        (home.join(".local/share/beatweave"), home.join(".local/share/djmixscripter"))
    };
    if !new_dir.exists() && legacy.is_dir() {
        if let Some(parent) = new_dir.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::rename(&legacy, &new_dir);
    }
    new_dir
}

/// Saved transitions, loaded from a directory.
#[derive(Debug, Clone, Default)]
pub struct TransitionStore {
    dir: PathBuf,
    transitions: Vec<Transition>,
    /// Files that could not be read, as `(path, message)`.
    pub problems: Vec<(PathBuf, String)>,
}

impl TransitionStore {
    /// Loads every `*.trans` file in `dir` (which need not exist yet).
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, SetError> {
        let dir = dir.into();
        let mut store = TransitionStore { dir: dir.clone(), ..Default::default() };
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(store),
            Err(e) => return Err(SetError::Io(format!("{}: {e}", dir.display()))),
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "trans"))
            .collect();
        paths.sort();
        for path in paths {
            let loaded = std::fs::read_to_string(&path).map_err(SetError::from).and_then(|src| Transition::parse(&src));
            match loaded {
                Ok(t) if store.get(&t.id).is_some() => {
                    store.problems.push((path, format!("another file already has id {}", t.id)));
                }
                Ok(t) => store.transitions.push(t),
                Err(e) => store.problems.push((path, e.to_string())),
            }
        }
        Ok(store)
    }

    /// A store kept only in memory (for tests and previews): saving writes nothing.
    pub fn in_memory(transitions: Vec<Transition>) -> Self {
        TransitionStore { dir: PathBuf::new(), transitions, problems: Vec::new() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn all(&self) -> &[Transition] {
        &self.transitions
    }

    pub fn get(&self, id: &str) -> Option<&Transition> {
        self.transitions.iter().find(|t| t.id == id)
    }

    /// Every saved transition from one song into another, default first, then by name.
    pub fn variants(&self, from_hash: &str, to_hash: &str) -> Vec<&Transition> {
        let mut out: Vec<&Transition> = self.transitions.iter().filter(|t| t.is_for(from_hash, to_hash)).collect();
        out.sort_by(|a, b| {
            b.is_default.cmp(&a.is_default).then_with(|| a.name.cmp(&b.name)).then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    /// A saved transition that sounds the same as `t` (see [`Transition::same_as`]).
    pub fn find_same(&self, t: &Transition) -> Option<&Transition> {
        self.transitions.iter().find(|x| x.same_as(t))
    }

    /// The transition a setlist uses for a pair unless it picks one: the marked default, else
    /// the first variant by name.
    pub fn default_for(&self, from_hash: &str, to_hash: &str) -> Option<&Transition> {
        self.variants(from_hash, to_hash).into_iter().next()
    }

    /// Saves a transition: a new one gets an id if it has none; an existing one (same id) is
    /// overwritten. The revision goes up by one. The first variant saved for a pair becomes
    /// its default. Returns the saved transition's id.
    pub fn save(&mut self, mut t: Transition) -> Result<String, SetError> {
        if t.id.is_empty() {
            t.id = new_transition_id();
        }
        let problems = t.problems();
        if !problems.is_empty() {
            return Err(SetError::Invalid(format!("cannot save transition \"{}\": {}", t.name, problems.join("; "))));
        }
        let existing = self.transitions.iter().position(|x| x.id == t.id);
        t.revision = existing.map_or(1, |i| self.transitions[i].revision + 1).max(t.revision);
        if existing.is_none() && self.variants(&t.from.hash, &t.to.hash).is_empty() {
            t.is_default = true;
        }
        if t.is_default {
            self.clear_default(&t.from.hash.clone(), &t.to.hash.clone(), &t.id.clone())?;
        }
        self.write(&t)?;
        let id = t.id.clone();
        match existing {
            Some(i) => self.transitions[i] = t,
            None => self.transitions.push(t),
        }
        Ok(id)
    }

    /// Saves a copy of a transition as a new variant of its pair, under a new id and name.
    pub fn save_as_variant(&mut self, t: &Transition, name: &str) -> Result<String, SetError> {
        let copy =
            Transition { id: new_transition_id(), name: name.into(), revision: 0, is_default: false, ..t.clone() };
        self.save(copy)
    }

    /// Makes `id` the default variant of its pair.
    pub fn set_default(&mut self, id: &str) -> Result<(), SetError> {
        let mut t = self.get(id).cloned().ok_or_else(|| SetError::Invalid(format!("no transition {id}")))?;
        if t.is_default {
            return Ok(());
        }
        t.is_default = true;
        self.clear_default(&t.from.hash, &t.to.hash, id)?;
        self.write(&t)?;
        if let Some(slot) = self.transitions.iter_mut().find(|x| x.id == id) {
            *slot = t;
        }
        Ok(())
    }

    /// Deletes a transition. If it was its pair's default, the next variant takes over.
    pub fn delete(&mut self, id: &str) -> Result<(), SetError> {
        let i = self
            .transitions
            .iter()
            .position(|t| t.id == id)
            .ok_or_else(|| SetError::Invalid(format!("no transition {id}")))?;
        if !self.dir.as_os_str().is_empty() {
            match std::fs::remove_file(self.path_of(id)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
        }
        let gone = self.transitions.remove(i);
        if gone.is_default
            && let Some(next) = self.default_for(&gone.from.hash, &gone.to.hash).map(|t| t.id.clone())
        {
            self.set_default(&next)?;
        }
        Ok(())
    }

    fn clear_default(&mut self, from: &str, to: &str, except: &str) -> Result<(), SetError> {
        let others: Vec<Transition> =
            self.transitions.iter().filter(|x| x.is_for(from, to) && x.is_default && x.id != except).cloned().collect();
        for mut other in others {
            other.is_default = false;
            self.write(&other)?;
            if let Some(slot) = self.transitions.iter_mut().find(|x| x.id == other.id) {
                *slot = other;
            }
        }
        Ok(())
    }

    /// The audio of a clip that is not a library song, kept by content fingerprint in
    /// `<transitions dir>/media`, if it is there.
    pub fn media_file(&self, hash: &str) -> Option<PathBuf> {
        if self.dir.as_os_str().is_empty() || !usable_hash(hash) {
            return None;
        }
        std::fs::read_dir(self.dir.join("media"))
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.file_stem().is_some_and(|s| s == hash) && p.is_file())
    }

    /// Keeps a copy of `from` (fingerprint `hash`) for clips, unless one is kept already, and
    /// returns where it is. A store kept in memory keeps nothing and returns `from`.
    pub fn keep_media(&self, hash: &str, from: &Path) -> Result<PathBuf, SetError> {
        if self.dir.as_os_str().is_empty() {
            return Ok(from.to_path_buf());
        }
        if !usable_hash(hash) {
            return Err(SetError::Invalid(format!("fingerprint `{hash}` is not usable as a file name")));
        }
        if let Some(kept) = self.media_file(hash) {
            return Ok(kept);
        }
        let dir = self.dir.join("media");
        std::fs::create_dir_all(&dir)?;
        let ext = from.extension().map_or_else(|| "flac".to_string(), |e| e.to_string_lossy().to_lowercase());
        let path = dir.join(format!("{hash}.{ext}"));
        let tmp = dir.join(format!("{hash}.{ext}.tmp"));
        std::fs::copy(from, &tmp).map_err(|e| SetError::Io(format!("{}: {e}", from.display())))?;
        std::fs::rename(&tmp, &path)?;
        Ok(path)
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.trans"))
    }

    /// Writes a transition's file through a temporary file, so a crash never leaves half a file.
    fn write(&self, t: &Transition) -> Result<(), SetError> {
        if self.dir.as_os_str().is_empty() {
            return Ok(());
        }
        if !crate::transition::is_valid_id(&t.id) {
            return Err(SetError::Invalid(format!("transition id `{}` is not usable as a file name", t.id)));
        }
        std::fs::create_dir_all(&self.dir)?;
        let path = self.path_of(&t.id);
        mix_types::write_replace(&path, t.to_text())?;
        Ok(())
    }
}

fn usable_hash(hash: &str) -> bool {
    !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transition::tests::sample;

    fn temp_dir(name: &str) -> tempfile::TempDir {
        tempfile::Builder::new().prefix(&format!("djmix-{name}-")).tempdir().unwrap()
    }

    #[test]
    fn saved_transitions_reload_with_their_variants_and_default() {
        let dir = temp_dir("store");
        let mut store = TransitionStore::open(dir.path()).unwrap();
        assert!(store.all().is_empty());
        let first = store.save(sample("", "a", "b")).unwrap();
        assert!(store.get(&first).unwrap().is_default, "the first variant of a pair is its default");
        let base = store.get(&first).unwrap().clone();
        let second = store.save_as_variant(&base, "a into b, long").unwrap();
        store.save(sample("tr_other", "b", "c")).unwrap();
        assert_eq!(store.variants("a", "b").len(), 2);
        assert_eq!(store.default_for("a", "b").unwrap().id, first);

        store.set_default(&second).unwrap();
        let mut edited = store.get(&first).unwrap().clone();
        edited.length = 32.0;
        edited.tempo.end = 32.0;
        store.save(edited).unwrap();

        let reloaded = TransitionStore::open(dir.path()).unwrap();
        assert!(reloaded.problems.is_empty(), "{:?}", reloaded.problems);
        assert_eq!(reloaded.all().len(), 3);
        assert_eq!(reloaded.default_for("a", "b").unwrap().id, second);
        let first_back = reloaded.get(&first).unwrap();
        assert_eq!((first_back.revision, first_back.length, first_back.is_default), (2, 32.0, false));

        store.delete(&second).unwrap();
        assert_eq!(store.default_for("a", "b").unwrap().id, first);
        let reloaded = TransitionStore::open(dir.path()).unwrap();
        assert!(reloaded.get(&first).unwrap().is_default, "the default passed on when it was deleted");
    }

    #[test]
    fn broken_files_are_reported_not_fatal() {
        let dir = temp_dir("broken");
        std::fs::write(dir.path().join("bad.trans"), "transition \"x\" { length = }").unwrap();
        let mut store = TransitionStore::open(dir.path()).unwrap();
        assert_eq!(store.problems.len(), 1);
        let mut bad = sample("", "a", "b");
        bad.length = -1.0;
        assert!(store.save(bad).is_err());
    }
}
