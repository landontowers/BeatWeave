use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use mix_analysis::{
    AnalysisCache, AnalyzedTrack, CachedAnalysisMeta, fingerprint_file, read_display_metadata, write_atomic,
};
use mix_stems::{ExecutionProviderKind, StemCache};
use mix_types::StemKind;
use serde::{Deserialize, Serialize};

use crate::library_org::{LibraryCrate, LibraryFolder, LibraryOrganization, OrganizeAction, WatchedFolder};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LibraryTrackStatus {
    Pending,
    Analyzing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StemStatus {
    #[default]
    NotSplit,
    Queued,
    Splitting,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub path: String,
    pub title: String,
    pub artist: Option<String>,
    pub duration_sec: Option<f64>,
    pub bpm: Option<f64>,
    pub first_downbeat_sec: Option<f64>,
    pub key: Option<String>,
    pub integrated_lufs: Option<f64>,
    pub status: LibraryTrackStatus,
    pub error: Option<String>,
    pub added_at_ms: u64,
    #[serde(default)]
    pub content_hash: Option<String>,
    #[serde(default)]
    pub stem_status: StemStatus,
    #[serde(default)]
    pub stem_progress: Option<f32>,
    #[serde(default)]
    pub stem_stage: Option<String>,
    #[serde(default)]
    pub stem_provider: Option<String>,
    #[serde(default)]
    pub stem_error: Option<String>,
    #[serde(default)]
    pub stem_files: Option<HashMap<StemKind, String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct LibrarySnapshot {
    pub tracks: Vec<LibraryEntry>,
    pub total: usize,
    pub pending: usize,
    pub analyzing: Option<String>,
    pub ready: usize,
    pub failed: usize,
    #[serde(default)]
    pub stem_splitting: Option<String>,
    #[serde(default)]
    pub stem_queued: usize,
    /// The library's folders and crates (see [`crate::library_org`]).
    #[serde(default)]
    pub folders: Vec<LibraryFolder>,
    #[serde(default)]
    pub crates: Vec<LibraryCrate>,
    /// Fingerprint → folder id, for songs in a folder.
    #[serde(default)]
    pub song_folders: std::collections::BTreeMap<String, String>,
    /// Last library persistence error, if saving `index.json` or `organization.json` failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// The song files an import found, with what can be read of them without the library: walked,
/// fingerprinted, tagged and looked up in the analysis cache. That is the slow part of an import
/// (seconds to minutes for a big folder), so it runs before taking the library's lock.
#[derive(Default)]
pub struct ImportScan {
    files: Vec<ScannedFile>,
    /// Directory trees (as component chains starting at the imported root's name) to create even
    /// if a subfolder has no new songs.
    dirs: Vec<Vec<String>>,
    /// Normalized directory paths from `inputs` that were imported as folders.
    roots: Vec<PathBuf>,
}

struct ScannedFile {
    path: PathBuf,
    /// The directory imported, when the file was found inside one.
    root: Option<PathBuf>,
    hash: Option<String>,
    title: String,
    artist: Option<String>,
    duration_sec: Option<f64>,
    cached: Option<CachedAnalysisMeta>,
}

impl ImportScan {
    /// Reads the `.flac` files in `inputs` (files, or directories searched recursively), except
    /// those in `skip`.
    pub fn read(cache: &AnalysisCache, inputs: &[PathBuf], skip: &HashSet<String>) -> Self {
        let mut files = Vec::new();
        let mut dirs = Vec::new();
        let mut roots = Vec::new();
        let mut seen = HashSet::new();
        for input in inputs {
            let root = input.is_dir().then(|| normalize_path(input));
            if let Some(root_path) = &root {
                collect_dir_chains(root_path, &mut dirs);
                if !roots.contains(root_path) {
                    roots.push(root_path.clone());
                }
            }
            for path in collect_flac_files(std::slice::from_ref(input)) {
                let key = path.to_string_lossy().into_owned();
                if skip.contains(&key) || !seen.insert(key) {
                    continue;
                }
                let hash = fingerprint_file(&path).ok();
                let (title, artist, duration_sec) = read_display_metadata(&path);
                let cached = cache.try_load_cached_meta(title.clone(), &path).ok().flatten();
                files.push(ScannedFile { path, root: root.clone(), hash, title, artist, duration_sec, cached });
            }
        }
        ImportScan { files, dirs, roots }
    }
}

fn collect_dir_chains(root: &Path, out: &mut Vec<Vec<String>>) {
    let Some(root_name) = root.file_name().map(|n| n.to_string_lossy().into_owned()) else {
        return;
    };
    let mut seen = HashSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let norm = normalize_path(&dir);
        if !seen.insert(norm) {
            continue;
        }
        let mut chain = vec![root_name.clone()];
        if let Ok(rel) = dir.strip_prefix(root) {
            chain.extend(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()));
        }
        out.push(chain);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut subdirs: Vec<PathBuf> =
            entries.filter_map(|e| e.ok().map(|x| x.path())).filter(|p| p.is_dir()).collect();
        subdirs.sort();
        for sub in subdirs.into_iter().rev() {
            stack.push(sub);
        }
    }
}

/// What an import did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportReport {
    /// Songs new to the library.
    pub added: usize,
    /// Of those, the ones queued for analysis (the rest were analysed before).
    pub queued: usize,
    /// Songs the library had at a path that no longer exists, now found at the new one.
    pub relocated: usize,
    /// Files skipped because the library has the same song at another path.
    pub duplicates: Vec<String>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn is_supported_audio_file(path: &Path) -> bool {
    mix_analysis::is_supported_audio_path(path)
}

fn normalize_path(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Expands files and directories into a deduplicated, deterministic list of `.flac` files.
pub fn collect_flac_files(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();
    let mut stack: Vec<PathBuf> = inputs.iter().rev().cloned().collect();

    while let Some(path) = stack.pop() {
        if path.is_dir() {
            let canon = normalize_path(&path);
            if !seen_dirs.insert(canon) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&path) else {
                continue;
            };
            let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|x| x.path())).collect();
            children.sort();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        } else if is_supported_audio_file(&path) {
            let norm = normalize_path(&path);
            if seen_files.insert(norm.clone()) {
                out.push(norm);
            }
        }
    }
    out
}

fn entry_from_meta(entry: &mut LibraryEntry, meta: &CachedAnalysisMeta) {
    entry.bpm = Some(meta.asset.beatgrid.bpm);
    entry.first_downbeat_sec = Some(meta.asset.beatgrid.first_downbeat_sec);
    entry.key = meta.asset.beatgrid.key.clone();
    entry.integrated_lufs = Some(meta.asset.integrated_lufs);
    if meta.asset.sample_rate > 0 {
        entry.duration_sec = Some(meta.asset.duration_samples as f64 / meta.asset.sample_rate as f64);
    }
    entry.status = LibraryTrackStatus::Ready;
    entry.error = None;
    if entry.content_hash.is_none() {
        entry.content_hash = fingerprint_file(&meta.asset.path).ok();
    }
}

fn entry_from_analysis(entry: &mut LibraryEntry, analyzed: &AnalyzedTrack) {
    entry_from_meta(entry, &analyzed.meta());
}

fn populate_stem_cache_state(entry: &mut LibraryEntry, stem_cache: Option<&StemCache>) {
    let Some(stem_cache) = stem_cache else {
        return;
    };
    if entry.content_hash.is_none() {
        entry.content_hash = fingerprint_file(Path::new(&entry.path)).ok();
    }
    let Some(hash) = entry.content_hash.as_deref() else {
        return;
    };
    if let Some(cached) = stem_cache.get_cached(hash) {
        entry.stem_status = StemStatus::Ready;
        entry.stem_progress = Some(1.0);
        entry.stem_stage = None;
        entry.stem_provider = Some(cached.metadata.provider.label().to_string());
        entry.stem_error = None;
        entry.stem_files = Some(cached.files.into_iter().map(|(k, p)| (k, p.to_string_lossy().into_owned())).collect());
    } else if entry.stem_status == StemStatus::Ready {
        entry.stem_status = StemStatus::NotSplit;
        entry.stem_progress = None;
        entry.stem_stage = None;
        entry.stem_files = None;
    }
}

/// Serialized library index/organisation files ready to be written after dropping the index lock.
pub struct PendingLibraryWrite {
    pub generation: u64,
    files: Vec<(PathBuf, Vec<u8>)>,
}

impl PendingLibraryWrite {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn flush(self) -> Result<(), String> {
        for (path, bytes) in self.files {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("failed creating library directory '{}': {e}", parent.display()))?;
            }
            write_atomic(&path, &bytes)
                .map_err(|e| format!("failed writing library file '{}': {e}", path.display()))?;
        }
        Ok(())
    }
}

/// Persistent index of imported library tracks and their cached analysis summaries.
pub struct LibraryIndex {
    index_path: PathBuf,
    entries: HashMap<String, LibraryEntry>,
    org: LibraryOrganization,
    auto_persist: bool,
    write_gen: u64,
    dirty_index: bool,
    dirty_org: bool,
    last_persist_error: Option<String>,
}

impl LibraryIndex {
    pub fn load_or_new(index_path: PathBuf, cache: &AnalysisCache) -> Self {
        Self::load_or_new_with_stems(index_path, cache, None)
    }

    pub fn load_or_new_with_stems(index_path: PathBuf, cache: &AnalysisCache, stem_cache: Option<&StemCache>) -> Self {
        let mut entries: HashMap<String, LibraryEntry> = HashMap::new();
        if let Ok(bytes) = std::fs::read(&index_path) {
            let parsed = serde_json::from_slice::<Vec<LibraryEntry>>(&bytes);
            if parsed.is_err() {
                // Keep an unreadable index for inspection instead of overwriting it with an
                // empty library at the next save.
                let _ = std::fs::rename(&index_path, index_path.with_extension("json.unreadable"));
            }
            if let Ok(list) = parsed {
                for mut item in list {
                    if item.status == LibraryTrackStatus::Analyzing {
                        item.status = LibraryTrackStatus::Pending;
                    }
                    if item.stem_status == StemStatus::Splitting {
                        item.stem_status = StemStatus::Queued;
                        item.stem_stage = Some("Queued".into());
                    }
                    if item.status == LibraryTrackStatus::Ready {
                        let p = Path::new(&item.path);
                        if !p.exists() {
                            item.status = LibraryTrackStatus::Failed;
                            item.error = Some("File not found on disk".into());
                        }
                    } else if item.status == LibraryTrackStatus::Pending {
                        let p = Path::new(&item.path);
                        if let Ok(Some(cached)) = cache.try_load_cached_meta(item.title.clone(), p) {
                            entry_from_meta(&mut item, &cached);
                        }
                    }
                    populate_stem_cache_state(&mut item, stem_cache);
                    entries.insert(item.path.clone(), item);
                }
            }
        }
        let org = Self::load_org(&index_path, &entries);
        Self {
            index_path,
            entries,
            org,
            auto_persist: true,
            write_gen: 0,
            dirty_index: false,
            dirty_org: false,
            last_persist_error: None,
        }
    }

    pub fn set_persist_error(&mut self, error: Option<String>) {
        self.last_persist_error = error;
    }

    /// Defers disk writes so callers holding a mutex can serialize under the lock and write after
    /// releasing it via [`Self::take_pending_writes`].
    pub fn with_deferred_writes(mut self) -> Self {
        self.auto_persist = false;
        self
    }

    /// Serializes any dirty `index.json` / `organization.json` bytes in memory so they can be
    /// flushed after releasing the mutex.
    pub fn take_pending_writes(&mut self) -> PendingLibraryWrite {
        let mut files = Vec::new();
        if self.dirty_index {
            let list: Vec<&LibraryEntry> = self.entries.values().collect();
            if let Ok(json) = serde_json::to_vec(&list) {
                files.push((self.index_path.clone(), json));
            }
            self.dirty_index = false;
        }
        if self.dirty_org {
            if let Ok(json) = serde_json::to_vec_pretty(&self.org) {
                files.push((Self::org_path(&self.index_path), json));
            }
            self.dirty_org = false;
        }
        PendingLibraryWrite { generation: self.write_gen, files }
    }

    fn org_path(index_path: &Path) -> PathBuf {
        index_path.with_file_name("organization.json")
    }

    /// The saved organisation, without songs that left the library. With none saved yet (a
    /// library from before folders), one folder per folder the songs are in on disk.
    fn load_org(index_path: &Path, entries: &HashMap<String, LibraryEntry>) -> LibraryOrganization {
        let path = Self::org_path(index_path);
        let known: HashSet<String> = entries.values().filter_map(|e| e.content_hash.clone()).collect();
        let saved = std::fs::read(&path).ok().map(|bytes| serde_json::from_slice::<LibraryOrganization>(&bytes));
        let mut org = match saved {
            Some(Ok(org)) => org,
            Some(Err(_)) => {
                let _ = std::fs::rename(&path, path.with_extension("json.unreadable"));
                LibraryOrganization::default()
            }
            None => {
                let mut org = LibraryOrganization::default();
                let mut sorted: Vec<&LibraryEntry> = entries.values().collect();
                sorted.sort_by(|a, b| a.path.cmp(&b.path));
                for e in sorted {
                    let (Some(hash), Some(dir)) =
                        (&e.content_hash, Path::new(&e.path).parent().and_then(|d| d.file_name()))
                    else {
                        continue;
                    };
                    let folder = org.ensure_folder(&dir.to_string_lossy(), None);
                    org.song_folders.insert(hash.clone(), folder);
                }
                if !entries.is_empty() {
                    let _ = Self::write_org(&path, &org);
                }
                org
            }
        };
        org.prune(&known);
        org
    }

    fn write_org(path: &Path, org: &LibraryOrganization) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed creating library directory '{}': {e}", parent.display()))?;
        }
        let json =
            serde_json::to_vec_pretty(org).map_err(|e| format!("failed serializing '{}': {e}", path.display()))?;
        write_atomic(path, &json).map_err(|e| format!("failed writing '{}': {e}", path.display()))
    }

    fn persist_org(&mut self) {
        self.write_gen = self.write_gen.wrapping_add(1);
        if self.auto_persist {
            self.last_persist_error = Self::write_org(&Self::org_path(&self.index_path), &self.org).err();
        } else {
            self.dirty_org = true;
        }
    }

    /// Changes the library's folders or crates; returns the id of a folder or crate it made.
    pub fn organize(&mut self, action: OrganizeAction) -> Result<Option<String>, String> {
        let made = self.org.apply(action)?;
        self.persist_org();
        Ok(made)
    }

    fn persist(&mut self) {
        self.write_gen = self.write_gen.wrapping_add(1);
        if self.auto_persist {
            let res = (|| -> Result<(), String> {
                if let Some(parent) = self.index_path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("failed creating library directory '{}': {e}", parent.display()))?;
                }
                let list: Vec<&LibraryEntry> = self.entries.values().collect();
                let json = serde_json::to_vec(&list)
                    .map_err(|e| format!("failed serializing '{}': {e}", self.index_path.display()))?;
                write_atomic(&self.index_path, &json)
                    .map_err(|e| format!("failed writing '{}': {e}", self.index_path.display()))
            })();
            self.last_persist_error = res.err();
        } else {
            self.dirty_index = true;
        }
    }

    /// Imports `.flac` files and directories recursively; see [`Self::import_into`]. Returns the
    /// number of tracks newly queued for analysis.
    pub fn import_paths(&mut self, cache: &AnalysisCache, inputs: &[PathBuf]) -> usize {
        self.import_into(cache, inputs, None).queued
    }

    /// Imports `.flac` files and directories recursively into library folder `folder` (`None`:
    /// the top level). A directory comes in as a folder of its name, its subdirectories as
    /// folders inside it. Cached tracks become `Ready` immediately; uncached tracks enter
    /// `Pending` for background analysis.
    ///
    /// The library holds each song once, by fingerprint: a file it already has at another path
    /// is skipped, unless that path no longer exists, in which case the song moves to the new
    /// one. Songs already in the library keep their folder.
    pub fn import_into(&mut self, cache: &AnalysisCache, inputs: &[PathBuf], folder: Option<&str>) -> ImportReport {
        let scan = ImportScan::read(cache, inputs, &self.imported_paths());
        self.merge_import(scan, folder)
    }

    /// The paths an import can skip: songs already in the library that did not fail.
    pub fn imported_paths(&self) -> HashSet<String> {
        self.entries.iter().filter(|(_, e)| e.status != LibraryTrackStatus::Failed).map(|(k, _)| k.clone()).collect()
    }

    /// Filesystem folders that have been added to the library.
    pub fn watched_folders(&self) -> Vec<WatchedFolder> {
        self.org.watched_folders.clone()
    }

    /// Adds the songs an [`ImportScan`] found; see [`Self::import_into`]. Only reads memory and
    /// writes the index, so it is quick enough to run under the library's lock.
    pub fn merge_import(&mut self, scan: ImportScan, folder: Option<&str>) -> ImportReport {
        let mut report = ImportReport::default();
        let base_ts = now_ms();
        let folder = folder.filter(|f| self.org.folder(f).is_some()).map(str::to_string);
        let prev_folders = self.org.folders.len();
        let mut watched_changed = false;
        for root in &scan.roots {
            if self.org.watch_folder(root.to_string_lossy().into_owned(), folder.clone()) {
                watched_changed = true;
            }
        }
        for chain in &scan.dirs {
            let mut target = folder.clone();
            for d in chain {
                target = Some(self.org.ensure_folder(d, target.as_deref()));
            }
        }
        let mut by_hash: HashMap<String, String> =
            self.entries.values().filter_map(|e| Some((e.content_hash.clone()?, e.path.clone()))).collect();

        for (idx, found) in scan.files.into_iter().enumerate() {
            let ScannedFile { path, root, hash, title, artist, duration_sec, cached } = found;
            let key = path.to_string_lossy().into_owned();
            // Imported meanwhile (another import, while this one scanned).
            if self.entries.get(&key).is_some_and(|e| e.status != LibraryTrackStatus::Failed) {
                continue;
            }

            // The same song at another path: keep one.
            if let Some(other) = hash.as_ref().and_then(|h| by_hash.get(h)).filter(|o| **o != key).cloned() {
                if Path::new(&other).exists() {
                    report.duplicates.push(format!("{key} is already in the library as {other}"));
                    continue;
                }
                if let Some(mut moved) = self.entries.remove(&other) {
                    moved.path = key.clone();
                    if moved.status == LibraryTrackStatus::Failed {
                        moved.status = LibraryTrackStatus::Pending;
                        moved.error = None;
                        match &cached {
                            Some(cached) => entry_from_meta(&mut moved, cached),
                            None => report.queued += 1,
                        }
                    }
                    self.entries.insert(key.clone(), moved);
                    if let Some(h) = &hash {
                        by_hash.insert(h.clone(), key.clone());
                    }
                    report.relocated += 1;
                    continue;
                }
            }

            let mut entry = LibraryEntry {
                path: key.clone(),
                title,
                artist,
                duration_sec,
                bpm: None,
                first_downbeat_sec: None,
                key: None,
                integrated_lufs: None,
                status: LibraryTrackStatus::Pending,
                error: None,
                added_at_ms: base_ts.saturating_add(idx as u64 + 1),
                content_hash: hash.clone(),
                stem_status: StemStatus::NotSplit,
                stem_progress: None,
                stem_stage: None,
                stem_provider: None,
                stem_error: None,
                stem_files: None,
            };
            match &cached {
                Some(cached) => entry_from_meta(&mut entry, cached),
                None => report.queued += 1,
            }
            let was_known = self.entries.insert(key.clone(), entry).is_some();
            if !was_known {
                report.added += 1;
            }

            // Its folder: the target, or the folder mirroring its directory.
            if let Some(h) = &hash {
                by_hash.insert(h.clone(), key.clone());
                if !self.org.song_folders.contains_key(h) {
                    let mut target = folder.clone();
                    if let Some(root) = &root {
                        let mut dirs: Vec<String> = Vec::new();
                        if let Some(name) = root.file_name() {
                            dirs.push(name.to_string_lossy().into_owned());
                        }
                        if let Some(rel) = path.parent().and_then(|p| p.strip_prefix(root).ok()) {
                            dirs.extend(rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()));
                        }
                        for d in dirs {
                            target = Some(self.org.ensure_folder(&d, target.as_deref()));
                        }
                    }
                    if let Some(t) = target {
                        self.org.song_folders.insert(h.clone(), t);
                    }
                }
            }
        }
        let index_changed = report.added > 0 || report.relocated > 0 || report.queued > 0;
        let org_changed = index_changed || watched_changed || self.org.folders.len() != prev_folders;
        if index_changed {
            self.persist();
        }
        if org_changed {
            self.persist_org();
        }
        report
    }

    /// Marks any entry missing from `cache` as `Pending` so background workers re-analyze it.
    pub fn refresh_cache_status(&mut self, cache: &AnalysisCache) -> usize {
        let mut queued = 0usize;
        for entry in self.entries.values_mut() {
            let p = Path::new(&entry.path);
            if !p.exists() {
                continue;
            }
            match cache.try_load_cached_meta(entry.title.clone(), p) {
                Ok(Some(cached)) => entry_from_meta(entry, &cached),
                _ => {
                    entry.status = LibraryTrackStatus::Pending;
                    entry.error = None;
                    queued += 1;
                }
            }
        }
        self.persist();
        queued
    }

    /// Claims the next `Pending` track for background analysis.
    pub fn next_pending(&mut self) -> Option<String> {
        let next_key = self
            .entries
            .values()
            .filter(|e| e.status == LibraryTrackStatus::Pending)
            .min_by(|a, b| a.added_at_ms.cmp(&b.added_at_ms).then(a.path.cmp(&b.path)))
            .map(|e| e.path.clone())?;
        if let Some(entry) = self.entries.get_mut(&next_key) {
            entry.status = LibraryTrackStatus::Analyzing;
            entry.error = None;
        }
        Some(next_key)
    }

    pub fn mark_ready(&mut self, path: &str, analyzed: &AnalyzedTrack) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry_from_analysis(entry, analyzed);
            self.persist();
        }
    }

    pub fn mark_failed(&mut self, path: &str, err: String) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.status = LibraryTrackStatus::Failed;
            entry.error = Some(err);
            self.persist();
        }
    }

    /// Removes a song from the library (the file stays on disk), and so from its folder and
    /// every crate.
    pub fn remove_track(&mut self, path: &str) -> bool {
        let Some(removed) = self.entries.remove(path) else { return false };
        if let Some(hash) = removed.content_hash
            && !self.entries.values().any(|e| e.content_hash.as_ref() == Some(&hash))
        {
            self.org.forget_song(&hash);
            self.persist_org();
        }
        self.persist();
        true
    }

    pub fn snapshot(&self) -> LibrarySnapshot {
        let mut tracks: Vec<LibraryEntry> = self.entries.values().cloned().collect();
        tracks.sort_by_cached_key(|e| (e.title.to_ascii_lowercase(), e.path.clone()));

        let mut pending = 0usize;
        let mut ready = 0usize;
        let mut failed = 0usize;
        let mut analyzing = None;
        let mut stem_splitting = None;
        let mut stem_queued = 0usize;
        for t in &tracks {
            match t.status {
                LibraryTrackStatus::Pending => pending += 1,
                LibraryTrackStatus::Analyzing => {
                    pending += 1;
                    analyzing = Some(t.title.clone());
                }
                LibraryTrackStatus::Ready => ready += 1,
                LibraryTrackStatus::Failed => failed += 1,
            }
            match t.stem_status {
                StemStatus::Queued => stem_queued += 1,
                StemStatus::Splitting => {
                    stem_queued += 1;
                    stem_splitting = Some(t.title.clone());
                }
                _ => {}
            }
        }
        let total = tracks.len();
        LibrarySnapshot {
            tracks,
            total,
            pending,
            analyzing,
            ready,
            failed,
            stem_splitting,
            stem_queued,
            folders: self.org.folders.clone(),
            crates: self.org.crates.clone(),
            song_folders: self.org.song_folders.clone(),
            error: self.last_persist_error.clone(),
        }
    }

    /// Queues a track by filesystem path for background stem splitting (importing it if missing).
    /// Returns `true` if a new split job was queued.
    pub fn request_stem_split(
        &mut self,
        path: &Path,
        cache: &AnalysisCache,
        stem_cache: &StemCache,
    ) -> Result<LibraryEntry, String> {
        let norm = normalize_path(path);
        let key = norm.to_string_lossy().into_owned();
        if !self.entries.contains_key(&key) {
            if !is_supported_audio_file(&norm) {
                return Err(format!("Unsupported audio file: {}", norm.display()));
            }
            self.import_paths(cache, std::slice::from_ref(&norm));
        }
        let Some(entry) = self.entries.get_mut(&key) else {
            return Err(format!("Track not found: {}", norm.display()));
        };
        populate_stem_cache_state(entry, Some(stem_cache));
        if entry.stem_status == StemStatus::Ready {
            let out = entry.clone();
            self.persist();
            return Ok(out);
        }
        if entry.stem_status != StemStatus::Splitting {
            entry.stem_status = StemStatus::Queued;
            entry.stem_progress = Some(0.0);
            entry.stem_stage = Some("Queued".into());
            entry.stem_error = None;
        }
        let out = entry.clone();
        self.persist();
        Ok(out)
    }

    pub fn next_stem_pending(&mut self) -> Option<(String, String)> {
        let next_key = self
            .entries
            .values()
            .filter(|e| e.stem_status == StemStatus::Queued)
            .min_by(|a, b| a.added_at_ms.cmp(&b.added_at_ms).then(a.path.cmp(&b.path)))
            .map(|e| e.path.clone())?;
        let entry = self.entries.get_mut(&next_key)?;
        if entry.content_hash.is_none() {
            entry.content_hash = fingerprint_file(Path::new(&entry.path)).ok();
        }
        let hash = entry.content_hash.clone()?;
        entry.stem_status = StemStatus::Splitting;
        entry.stem_progress = Some(0.0);
        entry.stem_stage = Some("Starting…".into());
        entry.stem_error = None;
        Some((next_key, hash))
    }

    pub fn update_stem_progress(
        &mut self,
        path: &str,
        progress: Option<f32>,
        stage: String,
        provider: Option<ExecutionProviderKind>,
    ) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.stem_status = StemStatus::Splitting;
            if let Some(p) = progress {
                entry.stem_progress = Some(p.clamp(0.0, 1.0));
            }
            entry.stem_stage = Some(stage);
            if let Some(prov) = provider {
                entry.stem_provider = Some(prov.label().to_string());
            }
        }
    }

    pub fn mark_stem_ready(&mut self, path: &str, cached: &mix_stems::CachedStems) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.content_hash = Some(cached.metadata.content_hash.clone());
            entry.stem_status = StemStatus::Ready;
            entry.stem_progress = Some(1.0);
            entry.stem_stage = None;
            entry.stem_provider = Some(cached.metadata.provider.label().to_string());
            entry.stem_error = None;
            entry.stem_files = Some(cached.files.iter().map(|(k, p)| (*k, p.to_string_lossy().into_owned())).collect());
            self.persist();
        }
    }

    pub fn mark_stem_failed(&mut self, path: &str, err: String) {
        if let Some(entry) = self.entries.get_mut(path) {
            entry.stem_status = StemStatus::Failed;
            entry.stem_progress = None;
            entry.stem_stage = None;
            entry.stem_error = Some(err);
            self.persist();
        }
    }

    /// Re-checks `stem_cache` for every entry so stems restored from outside the worker
    /// (for example a setlist transfer bundle) appear ready without restarting.
    pub fn sync_stem_cache(&mut self, stem_cache: &StemCache) {
        let mut changed = false;
        for entry in self.entries.values_mut() {
            let before = entry.stem_status;
            populate_stem_cache_state(entry, Some(stem_cache));
            if entry.stem_status != before {
                changed = true;
            }
        }
        if changed {
            self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use mix_analysis::encode_flac_24bit;

    use super::*;

    fn write_test_kick_flac(path: &Path, bpm: f64, beats: usize) {
        let sr = 44_100_u32;
        let total = ((beats as f64 * 60.0 / bpm + 0.5) * sr as f64).ceil() as usize;
        let mut buf = vec![0.0_f64; total];
        for b in 0..beats {
            let s0 = ((b as f64 * 60.0 / bpm) * sr as f64).round() as usize;
            for k in 0..2200 {
                if s0 + k < total {
                    let t = k as f64 / sr as f64;
                    let freq = 130.0 * (-t * 24.0).exp() + 48.0;
                    buf[s0 + k] += 0.65 * (-t * 16.0).exp() * (2.0 * PI * freq * t).sin();
                }
            }
        }
        encode_flac_24bit(path, sr, &buf, &buf).unwrap();
    }

    #[test]
    fn folders_mirror_imports_and_each_song_is_in_the_library_once() {
        let tmp = tempfile::Builder::new().prefix("djmix-lib-org-").tempdir().unwrap();
        let base = tmp.path();
        let house = base.join("music").join("House");
        let deep = house.join("Deep");
        let elsewhere = base.join("downloads");
        for d in [&deep, &elsewhere] {
            std::fs::create_dir_all(d).unwrap();
        }
        let index_path = base.join("cache").join("library").join("index.json");
        let a = house.join("A.flac");
        let b = deep.join("B.flac");
        write_test_kick_flac(&a, 128.0, 8);
        write_test_kick_flac(&b, 124.0, 8);
        let cache = AnalysisCache::new(base.join("cache")).unwrap();
        let mut lib = LibraryIndex::load_or_new(index_path.clone(), &cache);

        // A folder comes in as House/Deep in the library, including empty subfolders.
        let empty_sub = house.join("EmptySub");
        std::fs::create_dir_all(&empty_sub).unwrap();
        let report = lib.import_into(&cache, std::slice::from_ref(&house), None);
        assert_eq!((report.added, report.duplicates.len()), (2, 0));
        let snap = lib.snapshot();
        let name = |id: &str| snap.folders.iter().find(|f| f.id == id).unwrap().name.clone();
        let hash_of = |p: &Path| fingerprint_file(p).unwrap();
        let (ha, hb) = (hash_of(&a), hash_of(&b));
        assert_eq!(name(&snap.song_folders[&ha]), "House");
        let deep_id = snap.song_folders[&hb].clone();
        assert_eq!(name(&deep_id), "Deep");
        assert_eq!(snap.folders.iter().find(|f| f.id == deep_id).unwrap().parent, Some(snap.song_folders[&ha].clone()));
        assert!(snap.folders.iter().any(|f| f.name == "EmptySub" && f.parent == Some(snap.song_folders[&ha].clone())));

        // The same song copied elsewhere is not added again.
        let copy = elsewhere.join("A copy.flac");
        std::fs::copy(&a, &copy).unwrap();
        let report = lib.import_into(&cache, std::slice::from_ref(&copy), None);
        assert_eq!((report.added, report.duplicates.len()), (0, 1));
        assert_eq!(lib.snapshot().total, 2);

        // Once the original is gone, importing the copy moves the song there, folder and all.
        let crate_id = lib.organize(OrganizeAction::CreateCrate { name: "Peak".into() }).unwrap().unwrap();
        lib.organize(OrganizeAction::AddToCrate { id: crate_id, hashes: vec![ha.clone()] }).unwrap();
        std::fs::remove_file(&a).unwrap();
        let report = lib.import_into(&cache, std::slice::from_ref(&copy), None);
        assert_eq!((report.added, report.relocated), (0, 1));
        let snap = lib.snapshot();
        assert_eq!(snap.total, 2);
        assert!(snap.tracks.iter().any(|t| t.path == normalize_path(&copy).to_string_lossy()));
        assert!(snap.song_folders.contains_key(&ha) && snap.crates[0].songs == vec![ha.clone()]);

        // Folders and crates come back on reload; removing a song takes it out of both.
        let mut lib = LibraryIndex::load_or_new(index_path.clone(), &cache);
        assert_eq!(lib.snapshot().crates[0].songs, vec![ha.clone()]);
        lib.remove_track(&normalize_path(&copy).to_string_lossy());
        let snap = lib.snapshot();
        assert!(snap.crates[0].songs.is_empty() && !snap.song_folders.contains_key(&ha));

        // A library from before folders gets one folder per folder on disk.
        std::fs::remove_file(index_path.with_file_name("organization.json")).unwrap();
        let lib = LibraryIndex::load_or_new(index_path, &cache);
        let snap = lib.snapshot();
        assert_eq!(snap.folders.len(), 1);
        assert_eq!((snap.folders[0].name.as_str(), snap.song_folders.get(&hb)), ("Deep", Some(&snap.folders[0].id)));
    }

    #[test]
    fn collects_folders_recursively_analyzes_and_caches_in_library() {
        let tmp = tempfile::Builder::new().prefix("djmix-lib-test-").tempdir().unwrap();
        let base = tmp.path();
        let music = base.join("music");
        let sub = music.join("nested");
        let cache_dir = base.join("cache");
        let index_path = cache_dir.join("library").join("index.json");
        std::fs::create_dir_all(&sub).unwrap();

        let flac_a = music.join("Alpha Artist - First Groove.flac");
        let flac_b = sub.join("Second Track.flac");
        let non_flac = sub.join("notes.txt");
        write_test_kick_flac(&flac_a, 128.0, 24);
        write_test_kick_flac(&flac_b, 132.0, 24);
        std::fs::write(&non_flac, b"ignore").unwrap();

        let found = collect_flac_files(&[music.clone(), flac_a.clone()]);
        assert_eq!(found.len(), 2, "expected deduplicated 2 flacs, got {found:?}");

        let cache = AnalysisCache::new(cache_dir.clone()).unwrap();
        let mut lib = LibraryIndex::load_or_new(index_path.clone(), &cache);
        let queued = lib.import_paths(&cache, std::slice::from_ref(&music));
        assert_eq!(queued, 2);
        let snap1 = lib.snapshot();
        assert_eq!(snap1.total, 2);
        assert_eq!(snap1.pending, 2);
        assert_eq!(snap1.ready, 0);

        let a_entry = snap1.tracks.iter().find(|t| t.title == "First Groove").expect("parsed title from filename");
        assert_eq!(a_entry.artist.as_deref(), Some("Alpha Artist"));
        assert!(a_entry.duration_sec.unwrap_or(0.0) > 5.0);

        while let Some(next_path) = lib.next_pending() {
            let analyzed = cache.load_or_analyze("tmp".into(), Path::new(&next_path)).unwrap();
            lib.mark_ready(&next_path, &analyzed);
        }

        let snap2 = lib.snapshot();
        assert_eq!(snap2.ready, 2);
        assert_eq!(snap2.pending, 0);
        assert!(snap2.tracks.iter().all(|t| t.bpm.is_some()));

        // Re-loading from disk preserves ready entries cleanly, and cache clear does not delete index.json
        let cleared = cache.clear().unwrap();
        assert!(cleared >= 2);
        assert!(index_path.exists(), "library index must survive cache clear");

        let mut reloaded = LibraryIndex::load_or_new(index_path.clone(), &cache);
        assert_eq!(reloaded.snapshot().total, 2);
        let requeued = reloaded.refresh_cache_status(&cache);
        assert_eq!(requeued, 2);

        let key = reloaded.snapshot().tracks[0].path.clone();
        assert!(reloaded.remove_track(&key));
        assert_eq!(reloaded.snapshot().total, 1);

        // Quitting mid-analysis: a claimed track can be saved as Analyzing (another worker's save
        // writes every entry); the next launch queues it again.
        let claimed = reloaded.next_pending().expect("a requeued track to claim");
        reloaded.persist();
        let relaunched = LibraryIndex::load_or_new(index_path.clone(), &cache);
        let entry = relaunched.entries.get(&claimed).expect("claimed track kept");
        assert_eq!(entry.status, LibraryTrackStatus::Pending);

        // An unreadable index is set aside, not overwritten by the next save.
        std::fs::write(&index_path, b"[{\"path\": \"truncated").unwrap();
        let mut fresh = LibraryIndex::load_or_new(index_path.clone(), &cache);
        assert_eq!(fresh.snapshot().total, 0);
        let aside = index_path.with_extension("json.unreadable");
        assert_eq!(std::fs::read(&aside).unwrap(), b"[{\"path\": \"truncated");
        fresh.import_paths(&cache, std::slice::from_ref(&music));
        assert_eq!(fresh.snapshot().total, 2, "re-importing restores the library from the cache");
        assert!(aside.exists());
    }

    #[test]
    fn records_added_folders_for_rescan_without_recording_single_files() {
        let tmp = tempfile::Builder::new().prefix("djmix-lib-watch-").tempdir().unwrap();
        let base = tmp.path();
        let house = base.join("House");
        let downloads = base.join("Downloads");
        std::fs::create_dir_all(&house).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        let a = house.join("A.flac");
        let b = downloads.join("Single.flac");
        write_test_kick_flac(&a, 128.0, 8);
        write_test_kick_flac(&b, 125.0, 8);

        let cache = AnalysisCache::new(base.join("cache")).unwrap();
        let index_path = base.join("cache").join("library").join("index.json");
        let mut lib = LibraryIndex::load_or_new(index_path.clone(), &cache);

        let parent_id = lib.organize(OrganizeAction::CreateFolder { name: "Sets".into(), parent: None }).unwrap();
        lib.import_into(&cache, std::slice::from_ref(&house), parent_id.as_deref());
        lib.import_into(&cache, std::slice::from_ref(&b), None);

        let watched = lib.watched_folders();
        assert_eq!(watched.len(), 1);
        assert_eq!(watched[0].path, normalize_path(&house).to_string_lossy());
        assert_eq!(watched[0].folder, parent_id);

        // Reloading from disk preserves watched folders.
        let reloaded = LibraryIndex::load_or_new(index_path, &cache);
        assert_eq!(reloaded.watched_folders(), watched);
    }
}
