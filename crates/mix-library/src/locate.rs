//! Finding a script's audio files wherever they are on this machine.
//!
//! A `.mix` script names each track's file by path, and that path is only right on the machine
//! that wrote it (a song library under `~/Music` on one computer and in another folder on the
//! next). When the file is not at its path, the library decides where it is: the file with the
//! track's content fingerprint (`hash = "..."` on the track), or else the library file with the
//! same name. Separated stems live in the stem cache under their song's fingerprint, so they are
//! found there whatever the cache's location.

use std::path::{Path, PathBuf};

use mix_analysis::fingerprint_file;
use serde::Deserialize;

/// Thread-safe callback resolving a missing track path and optional content hash.
pub type ResolverFn = std::sync::Arc<dyn Fn(&Path, Option<&str>) -> Option<PathBuf> + Send + Sync>;

/// The files the app's library knows, read from its saved index.
#[derive(Debug, Default)]
pub struct TrackLocator {
    /// `(path, content fingerprint)` for every library file.
    files: Vec<(PathBuf, Option<String>)>,
    stems_root: Option<PathBuf>,
}

#[derive(Deserialize)]
struct IndexEntry {
    path: String,
    #[serde(default)]
    content_hash: Option<String>,
}

impl TrackLocator {
    /// Reads the library index at `cache_dir/library/index.json` and uses `cache_dir/stems` for
    /// stems. A missing or unreadable index means an empty library.
    pub fn from_cache_dir(cache_dir: &Path) -> Self {
        Self::from_index_and_stems(&cache_dir.join("library").join("index.json"), cache_dir.join("stems"))
    }

    /// Reads the library index at `index_path` and uses `stems_root` for stems.
    pub fn from_index_and_stems(index_path: &Path, stems_root: PathBuf) -> Self {
        let files = std::fs::read(index_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<IndexEntry>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|e| (PathBuf::from(e.path), e.content_hash))
            .collect();
        Self { files, stems_root: Some(stems_root) }
    }

    /// Turns this locator into a closure suitable for `mix_engine::EngineService::set_locator`.
    pub fn into_resolver(self) -> ResolverFn {
        let loc = std::sync::Arc::new(self);
        std::sync::Arc::new(move |wanted, hash| loc.locate(wanted, hash))
    }

    pub fn new(files: Vec<(PathBuf, Option<String>)>, stems_root: Option<PathBuf>) -> Self {
        Self { files, stems_root }
    }

    /// Where the file a script expects at `wanted` is on this machine, when it is not there.
    ///
    /// In order: a stem in this machine's stem cache; the library file with fingerprint `hash`;
    /// the library file with the same name, preferring the one whose folders match `wanted`'s
    /// most closely from the file upwards (and, when `hash` is given, only one with that
    /// fingerprint). `None` if the library does not have it.
    pub fn locate(&self, wanted: &Path, hash: Option<&str>) -> Option<PathBuf> {
        if let Some(found) = self.locate_stem(wanted) {
            return Some(found);
        }
        if let Some(hash) = hash
            && let Some((path, _)) = self.files.iter().find(|(path, h)| h.as_deref() == Some(hash) && path.is_file())
        {
            return Some(path.clone());
        }

        let name = wanted.file_name()?.to_string_lossy().to_lowercase();
        let wanted_parts = lowercase_components(wanted);
        let mut best: Option<(usize, &PathBuf)> = None;
        for (path, file_hash) in &self.files {
            if path.file_name().map(|n| n.to_string_lossy().to_lowercase()) != Some(name.clone()) {
                continue;
            }
            if let (Some(want), Some(have)) = (hash, file_hash.as_deref())
                && want != have
            {
                continue;
            }
            if !path.is_file() {
                continue;
            }
            let parts = lowercase_components(path);
            let shared = wanted_parts.iter().rev().zip(parts.iter().rev()).take_while(|(a, b)| a == b).count();
            if best.is_none_or(|(n, _)| shared > n) {
                best = Some((shared, path));
            }
        }
        let found = best?.1.clone();
        // A fingerprint the library has not recorded is still checked against the file itself.
        if let Some(hash) = hash
            && self.files.iter().any(|(p, h)| p == &found && h.is_none())
            && fingerprint_file(&found).ok().as_deref() != Some(hash)
        {
            return None;
        }
        Some(found)
    }

    /// `.../stems/<fingerprint>/<stem>.flac` from any machine's cache, in this machine's cache.
    fn locate_stem(&self, wanted: &Path) -> Option<PathBuf> {
        let root = self.stems_root.as_ref()?;
        let parts: Vec<_> = wanted.components().collect();
        let n = parts.len();
        if n < 3 || parts[n - 3].as_os_str() != "stems" {
            return None;
        }
        let hash = parts[n - 2].as_os_str().to_str()?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let candidate = root.join(hash).join(parts[n - 1].as_os_str());
        candidate.is_file().then_some(candidate)
    }
}

fn lowercase_components(path: &Path) -> Vec<String> {
    path.components().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn finds_moved_songs_and_stems_through_the_library() {
        let tmp = tempfile::Builder::new().prefix("djmix-locate-").tempdir().unwrap();
        let base = tmp.path();
        let here = base.join("Music/YALL BEST BE DANCIN/Kungs - Nasty.flac");
        let other = base.join("Old/Kungs - Nasty.flac");
        let renamed = base.join("Renamed/nasty (final).flac");
        let stem = base.join("cache/stems").join("a".repeat(64)).join("vocals.flac");
        touch(&here, b"nasty");
        touch(&other, b"a different song with the same name");
        touch(&renamed, b"renamed");
        touch(&stem, b"vocals");
        let renamed_hash = fingerprint_file(&renamed).unwrap();
        let locator = TrackLocator::new(
            vec![
                (other.clone(), None),
                (here.clone(), Some(fingerprint_file(&here).unwrap())),
                (renamed.clone(), Some(renamed_hash.clone())),
                (base.join("Gone/missing.flac"), Some("f".repeat(64))),
            ],
            Some(base.join("cache/stems")),
        );

        // Another machine's path: same name, and the folder above it decides between the two.
        let wanted = Path::new("../../../../Music/Server/YALL BEST BE DANCIN/Kungs - Nasty.flac");
        assert_eq!(locator.locate(wanted, None), Some(here.clone()));
        // A fingerprint finds the file under any name, and rules out a namesake.
        assert_eq!(locator.locate(Path::new("/x/whatever.flac"), Some(&renamed_hash)), Some(renamed));
        let other_hash = fingerprint_file(&other).unwrap();
        assert_eq!(locator.locate(Path::new("/x/Kungs - Nasty.flac"), Some(&other_hash)), Some(other));
        // Stems from another machine's cache, in this one's.
        let far_stem = PathBuf::from("../../../../.cache/djmixscripter/stems").join("a".repeat(64)).join("vocals.flac");
        assert_eq!(locator.locate(&far_stem, None), Some(stem));
        // Not in the library (or no longer on disk): not found.
        assert_eq!(locator.locate(Path::new("/x/Unknown.flac"), None), None);
        assert_eq!(locator.locate(Path::new("/x/missing.flac"), None), None);
    }
}
