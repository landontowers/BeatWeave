use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use mix_types::{MixError, TrackId};

use crate::analyzer::{ANALYSIS_VERSION, AnalyzedTrack, analyze_flac_track};

/// Writes `bytes` to `path` in one step: into a temporary file beside it, flushed to disk, then
/// renamed over `path`. Anyone reading `path` (including the app's next launch after it was quit
/// or killed mid-write) sees the old contents or the new, never part of a file, and two writers
/// racing on the same path cannot interleave.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    mix_types::write_replace(path, bytes)
}

/// Content-addressed JSON cache for `AnalyzedTrack` results using BLAKE3.
pub struct AnalysisCache {
    dir: PathBuf,
}

impl AnalysisCache {
    pub fn new(dir: PathBuf) -> Result<Self, MixError> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// Returns the cached analysis if already present and current, without running analysis.
    pub fn try_load_cached(&self, id: TrackId, path: &Path) -> Result<Option<AnalyzedTrack>, MixError> {
        let key = fingerprint_file(path)?;
        Ok(self.cached(&key).map(|cached| Self::for_file(&cached, id, path)))
    }

    pub fn load_or_analyze(&self, id: TrackId, path: &Path) -> Result<AnalyzedTrack, MixError> {
        let key = fingerprint_file(path)?;
        if let Some(cached) = self.cached(&key) {
            return Ok(Self::for_file(&cached, id, path));
        }

        let analyzed = analyze_flac_track(id, path)?;
        let file = self.dir.join(format!("{key}.json"));
        if let Ok(json) = serde_json::to_vec(&analyzed) {
            if write_atomic(&file, &json).is_ok() {
                if let Some(stamp) = stamp(&file) {
                    memory().put(self.dir.clone(), key, stamp, Arc::new(analyzed.clone()));
                }
            }
        }
        Ok(analyzed)
    }

    /// The current analysis with fingerprint `key`: from memory, or else read from its file (a
    /// few MB of JSON, which takes milliseconds to parse) and kept in memory for next time.
    fn cached(&self, key: &str) -> Option<Arc<AnalyzedTrack>> {
        let file = self.dir.join(format!("{key}.json"));
        // The file's size and time: a hit only counts while the file is the one it was read from.
        let stamp = stamp(&file)?;
        if let Some(hit) = memory().get(&self.dir, key, stamp) {
            return Some(hit);
        }
        let bytes = std::fs::read(&file).ok()?;
        let cached = serde_json::from_slice::<AnalyzedTrack>(&bytes).ok()?;
        if cached.analysis_version != ANALYSIS_VERSION {
            return None;
        }
        let cached = Arc::new(cached);
        memory().put(self.dir.clone(), key.to_string(), stamp, Arc::clone(&cached));
        Some(cached)
    }

    /// A cached analysis as the analysis of the file at `path`, called `id`.
    fn for_file(cached: &AnalyzedTrack, id: TrackId, path: &Path) -> AnalyzedTrack {
        let mut track = cached.clone();
        track.asset.id = id;
        track.asset.path = path.to_path_buf();
        crate::analyzer::populate_display_metadata(&mut track.asset, path);
        track
    }

    /// Removes all cached `.json` track analysis entries from disk, returning the count removed.
    pub fn clear(&self) -> Result<usize, MixError> {
        let mut removed = 0usize;
        if !self.dir.exists() {
            return Ok(0);
        }
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("json") {
                std::fs::remove_file(&path)?;
                removed += 1;
            }
        }
        memory().forget_dir(&self.dir);
        Ok(removed)
    }
}

/// Analyses read recently, shared by every `AnalysisCache` in the process (commands make their
/// own), so an edit's compile does not re-read and re-parse each song's JSON. Keeps the most
/// recently used [`MemoryCache::CAPACITY`].
#[derive(Default)]
struct MemoryCache {
    entries: Mutex<HashMap<(PathBuf, String), (u64, Stamp, Arc<AnalyzedTrack>)>>,
    clock: std::sync::atomic::AtomicU64,
}

/// A file's length and modification time.
type Stamp = (u64, Option<std::time::SystemTime>);

fn stamp(file: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(file).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

fn memory() -> &'static MemoryCache {
    static MEMORY: OnceLock<MemoryCache> = OnceLock::new();
    MEMORY.get_or_init(MemoryCache::default)
}

impl MemoryCache {
    /// A song's analysis is about a megabyte in memory, mostly peaks; a set has a few dozen.
    const CAPACITY: usize = 96;

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<(PathBuf, String), (u64, Stamp, Arc<AnalyzedTrack>)>> {
        self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(&self, dir: &Path, key: &str, stamp: Stamp) -> Option<Arc<AnalyzedTrack>> {
        let now = self.tick();
        let mut entries = self.lock();
        let entry = entries.get_mut(&(dir.to_path_buf(), key.to_string()))?;
        if entry.1 != stamp {
            return None;
        }
        entry.0 = now;
        Some(Arc::clone(&entry.2))
    }

    fn put(&self, dir: PathBuf, key: String, stamp: Stamp, track: Arc<AnalyzedTrack>) {
        let now = self.tick();
        let mut entries = self.lock();
        entries.insert((dir, key), (now, stamp, track));
        while entries.len() > Self::CAPACITY {
            let Some(oldest) = entries.iter().min_by_key(|(_, (used, _, _))| *used).map(|(k, _)| k.clone()) else {
                break;
            };
            entries.remove(&oldest);
        }
    }

    fn forget_dir(&self, dir: &Path) {
        self.lock().retain(|(d, _), _| d != dir);
    }
}

pub fn fingerprint_file(path: &Path) -> Result<String, MixError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut hasher = blake3::Hasher::new();
    hasher.update(&len.to_le_bytes());

    const CHUNK: usize = 65_536;
    let mut buf = vec![0_u8; CHUNK];
    let n_head = file.read(&mut buf)?;
    hasher.update(&buf[..n_head]);

    if len > CHUNK as u64 {
        let tail_start = len.saturating_sub(CHUNK as u64);
        file.seek(SeekFrom::Start(tail_start))?;
        let n_tail = file.read(&mut buf)?;
        hasher.update(&buf[..n_tail]);
    }

    Ok(hasher.finalize().to_hex().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_atomic_replaces_whole_files_and_leaves_no_temporaries() {
        let dir = std::env::temp_dir().join(format!("djms_atomic_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("index.json");
        write_atomic(&path, b"[1,2,3]").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"[1,2,3]");
        write_atomic(&path, b"[]").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"[]");

        // Many writers racing on one file: it always ends up as one writer's whole contents.
        let writers: Vec<_> = (0..8)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let body = format!("{{\"writer\":{i},\"pad\":\"{}\"}}", "x".repeat(64 * 1024));
                    for _ in 0..20 {
                        write_atomic(&path, body.as_bytes()).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let last: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(last["writer"].is_u64());
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["index.json".to_string()], "temporary files left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_clear_removes_only_json_files_and_counts_them() {
        let dir = std::env::temp_dir().join(format!("djms_cache_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = AnalysisCache::new(dir.clone()).expect("cache dir");
        assert_eq!(cache.clear().unwrap(), 0);

        std::fs::write(dir.join("a.json"), b"{}").unwrap();
        std::fs::write(dir.join("b.json"), b"{}").unwrap();
        std::fs::write(dir.join("keep.txt"), b"stay").unwrap();

        assert_eq!(cache.clear().unwrap(), 2);
        assert!(!dir.join("a.json").exists());
        assert!(dir.join("keep.txt").exists());
        assert_eq!(cache.clear().unwrap(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cached_v2_entry_hydrates_missing_title_and_artist_from_filename() {
        let dir = std::env::temp_dir().join(format!("djms_cache_meta_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = AnalysisCache::new(dir.clone()).expect("cache dir");
        let audio = dir.join("Daft Punk - One More Time.flac");
        let samples: Vec<f64> = (0..44_100)
            .map(|i| 0.25 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin())
            .collect();
        crate::encode_flac_24bit(&audio, 44_100, &samples, &samples).unwrap();

        let analyzed = crate::analyze_flac_track("daft_punk___one_more_time".into(), &audio).unwrap();
        assert_eq!(analyzed.asset.title.as_deref(), Some("One More Time"));
        assert_eq!(analyzed.asset.artist.as_deref(), Some("Daft Punk"));

        // Simulate a legacy v2 cache JSON saved before title/artist fields existed.
        let mut legacy = analyzed;
        legacy.asset.title = None;
        legacy.asset.artist = None;
        let key = fingerprint_file(&audio).unwrap();
        std::fs::write(
            dir.join(format!("{key}.json")),
            serde_json::to_vec(&legacy).unwrap(),
        )
        .unwrap();

        let loaded = cache
            .try_load_cached("daft_punk___one_more_time".into(), &audio)
            .unwrap()
            .expect("legacy v2 cache hit");
        assert_eq!(loaded.asset.title.as_deref(), Some("One More Time"));
        assert_eq!(loaded.asset.artist.as_deref(), Some("Daft Punk"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
