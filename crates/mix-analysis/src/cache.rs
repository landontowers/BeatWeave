use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use mix_types::{MixError, TrackId};

use crate::analyzer::{ANALYSIS_VERSION, AnalyzedTrack, CachedAnalysisMeta, analyze_flac_track};
use crate::peaks::WaveformPeaks;

/// Writes `bytes` to `path` in one step: into a temporary file beside it, flushed to disk, then
/// renamed over `path`. Anyone reading `path` (including the app's next launch after it was quit
/// or killed mid-write) sees the old contents or the new, never part of a file, and two writers
/// racing on the same path cannot interleave.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    mix_types::write_replace(path, bytes)
}

/// Content-addressed cache for `AnalyzedTrack` results using BLAKE3: compact metadata in
/// `<hash>.json` and binary waveform peaks in `<hash>.peaks`.
pub struct AnalysisCache {
    dir: PathBuf,
}

impl AnalysisCache {
    pub fn new(dir: PathBuf) -> Result<Self, MixError> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// Returns cached analysis metadata if already present and current, without reading peaks or
    /// running analysis.
    pub fn try_load_cached_meta(&self, id: TrackId, path: &Path) -> Result<Option<CachedAnalysisMeta>, MixError> {
        let key = fingerprint_file(path)?;
        Ok(self.cached_meta(&key).map(|cached| Self::meta_for_file(&cached, id, path)))
    }

    /// Returns cached analysis metadata, running analysis on a miss (writing both `<hash>.json`
    /// and `<hash>.peaks`).
    pub fn load_or_analyze_meta(&self, id: TrackId, path: &Path) -> Result<CachedAnalysisMeta, MixError> {
        let key = fingerprint_file(path)?;
        if let Some(cached) = self.cached_meta(&key) {
            return Ok(Self::meta_for_file(&cached, id, path));
        }
        let analyzed = analyze_flac_track(id, path)?;
        self.write_entry(&key, &analyzed);
        Ok(analyzed.meta())
    }

    /// Loads cached waveform peaks for `path` from `<hash>.peaks` (or legacy inline `<hash>.json`).
    pub fn load_peaks(&self, path: &Path) -> Result<Option<WaveformPeaks>, MixError> {
        let key = fingerprint_file(path)?;
        Ok(self.cached_peaks(&key))
    }

    /// Returns the cached analysis if already present and current, without running analysis.
    pub fn try_load_cached(&self, id: TrackId, path: &Path) -> Result<Option<AnalyzedTrack>, MixError> {
        let key = fingerprint_file(path)?;
        let Some(meta) = self.cached_meta(&key) else {
            return Ok(None);
        };
        let Some(peaks) = self.cached_peaks(&key) else {
            return Ok(None);
        };
        Ok(Some(Self::for_file(&meta, peaks, id, path)))
    }

    pub fn load_or_analyze(&self, id: TrackId, path: &Path) -> Result<AnalyzedTrack, MixError> {
        let key = fingerprint_file(path)?;
        if let Some(meta) = self.cached_meta(&key)
            && let Some(peaks) = self.cached_peaks(&key)
        {
            return Ok(Self::for_file(&meta, peaks, id, path));
        }

        let analyzed = analyze_flac_track(id, path)?;
        self.write_entry(&key, &analyzed);
        Ok(analyzed)
    }

    fn write_entry(&self, key: &str, analyzed: &AnalyzedTrack) {
        let meta = analyzed.meta();
        let meta_file = self.dir.join(format!("{key}.json"));
        let peaks_file = self.dir.join(format!("{key}.peaks"));
        let _ = write_atomic(&peaks_file, &analyzed.peaks.to_bytes());
        if let Ok(json) = serde_json::to_vec(&meta)
            && write_atomic(&meta_file, &json).is_ok()
            && let Some(stamp) = stamp(&meta_file)
        {
            memory().put(self.dir.clone(), key.to_string(), stamp, Arc::new(meta));
        }
    }

    /// The current analysis metadata with fingerprint `key`: from memory, or else read from its
    /// compact `.json` file and kept in memory for next time.
    fn cached_meta(&self, key: &str) -> Option<Arc<CachedAnalysisMeta>> {
        let file = self.dir.join(format!("{key}.json"));
        // The file's size and time: a hit only counts while the file is the one it was read from.
        let stamp = stamp(&file)?;
        if let Some(hit) = memory().get(&self.dir, key, stamp) {
            return Some(hit);
        }
        let bytes = std::fs::read(&file).ok()?;
        let cached = serde_json::from_slice::<CachedAnalysisMeta>(&bytes).ok()?;
        if cached.analysis_version != ANALYSIS_VERSION {
            return None;
        }
        let cached = Arc::new(cached);
        memory().put(self.dir.clone(), key.to_string(), stamp, Arc::clone(&cached));
        Some(cached)
    }

    fn cached_peaks(&self, key: &str) -> Option<WaveformPeaks> {
        let peaks_file = self.dir.join(format!("{key}.peaks"));
        if let Ok(bytes) = std::fs::read(&peaks_file)
            && let Some(peaks) = WaveformPeaks::from_bytes(&bytes)
        {
            return Some(peaks);
        }
        // Fallback for legacy single-JSON cache files that still hold `"peaks"`.
        let json_file = self.dir.join(format!("{key}.json"));
        let bytes = std::fs::read(&json_file).ok()?;
        let cached = serde_json::from_slice::<AnalyzedTrack>(&bytes).ok()?;
        (cached.analysis_version == ANALYSIS_VERSION).then_some(cached.peaks)
    }

    fn meta_for_file(cached: &CachedAnalysisMeta, id: TrackId, path: &Path) -> CachedAnalysisMeta {
        let mut meta = cached.clone();
        meta.asset.id = id;
        meta.asset.path = path.to_path_buf();
        crate::analyzer::populate_display_metadata(&mut meta.asset, path);
        meta
    }

    /// A cached analysis as the analysis of the file at `path`, called `id`.
    fn for_file(cached: &CachedAnalysisMeta, peaks: WaveformPeaks, id: TrackId, path: &Path) -> AnalyzedTrack {
        let meta = Self::meta_for_file(cached, id, path);
        AnalyzedTrack { analysis_version: meta.analysis_version, asset: meta.asset, peaks }
    }

    /// Removes all cached `.json` and `.peaks` analysis entries from disk, returning the count of
    /// `.json` entries removed.
    pub fn clear(&self) -> Result<usize, MixError> {
        let mut removed = 0usize;
        if !self.dir.exists() {
            return Ok(0);
        }
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_file() {
                match path.extension().and_then(|s| s.to_str()) {
                    Some("json") => {
                        std::fs::remove_file(&path)?;
                        removed += 1;
                    }
                    Some("peaks") => {
                        std::fs::remove_file(&path)?;
                    }
                    _ => {}
                }
            }
        }
        memory().forget_dir(&self.dir);
        Ok(removed)
    }
}

/// Analysis metadata read recently, shared by every `AnalysisCache` in the process (commands make
/// their own), so an edit's compile does not re-read each song's JSON. Keeps the most recently
/// used [`MemoryCache::CAPACITY`].
type CacheKey = (PathBuf, String);
type CacheEntry = (u64, Stamp, Arc<CachedAnalysisMeta>);

#[derive(Default)]
struct MemoryCache {
    entries: Mutex<HashMap<CacheKey, CacheEntry>>,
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
    /// Metadata entries are only a few hundred bytes each.
    const CAPACITY: usize = 512;

    fn tick(&self) -> u64 {
        self.clock.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<CacheKey, CacheEntry>> {
        self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get(&self, dir: &Path, key: &str, stamp: Stamp) -> Option<Arc<CachedAnalysisMeta>> {
        let now = self.tick();
        let mut entries = self.lock();
        let entry = entries.get_mut(&(dir.to_path_buf(), key.to_string()))?;
        if entry.1 != stamp {
            return None;
        }
        entry.0 = now;
        Some(Arc::clone(&entry.2))
    }

    fn put(&self, dir: PathBuf, key: String, stamp: Stamp, track: Arc<CachedAnalysisMeta>) {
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
        let tmp = tempfile::Builder::new().prefix("djmix-atomic-").tempdir().unwrap();
        let dir = tmp.path();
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
        let names: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["index.json".to_string()], "temporary files left behind");
    }

    #[test]
    fn cache_clear_removes_only_json_files_and_counts_them() {
        let tmp = tempfile::Builder::new().prefix("djmix-cache-").tempdir().unwrap();
        let dir = tmp.path();
        let cache = AnalysisCache::new(dir.to_path_buf()).expect("cache dir");
        assert_eq!(cache.clear().unwrap(), 0);

        std::fs::write(dir.join("a.json"), b"{}").unwrap();
        std::fs::write(dir.join("b.json"), b"{}").unwrap();
        std::fs::write(dir.join("keep.txt"), b"stay").unwrap();

        assert_eq!(cache.clear().unwrap(), 2);
        assert!(!dir.join("a.json").exists());
        assert!(dir.join("keep.txt").exists());
        assert_eq!(cache.clear().unwrap(), 0);
    }

    #[test]
    fn cached_v2_entry_hydrates_missing_title_and_artist_from_filename() {
        let tmp = tempfile::Builder::new().prefix("djmix-cache-meta-").tempdir().unwrap();
        let dir = tmp.path();
        let cache = AnalysisCache::new(dir.to_path_buf()).expect("cache dir");
        let audio = dir.join("Daft Punk - One More Time.flac");
        let samples: Vec<f64> =
            (0..44_100).map(|i| 0.25 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin()).collect();
        crate::encode_flac_24bit(&audio, 44_100, &samples, &samples).unwrap();

        let analyzed = crate::analyze_flac_track("daft_punk___one_more_time".into(), &audio).unwrap();
        assert_eq!(analyzed.asset.title.as_deref(), Some("One More Time"));
        assert_eq!(analyzed.asset.artist.as_deref(), Some("Daft Punk"));

        // Simulate a legacy v2 cache JSON saved before title/artist fields existed.
        let mut legacy = analyzed;
        legacy.asset.title = None;
        legacy.asset.artist = None;
        let key = fingerprint_file(&audio).unwrap();
        std::fs::write(dir.join(format!("{key}.json")), serde_json::to_vec(&legacy).unwrap()).unwrap();

        let loaded =
            cache.try_load_cached("daft_punk___one_more_time".into(), &audio).unwrap().expect("legacy v2 cache hit");
        assert_eq!(loaded.asset.title.as_deref(), Some("One More Time"));
        assert_eq!(loaded.asset.artist.as_deref(), Some("Daft Punk"));
    }

    #[test]
    fn analysis_writes_peaks_separately_and_loads_meta_without_peaks() {
        let tmp = tempfile::Builder::new().prefix("djmix-cache-split-").tempdir().unwrap();
        let dir = tmp.path();
        let cache = AnalysisCache::new(dir.to_path_buf()).expect("cache dir");
        let audio = dir.join("Split Test.flac");
        let samples: Vec<f64> =
            (0..44_100).map(|i| 0.25 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / 44_100.0).sin()).collect();
        crate::encode_flac_24bit(&audio, 44_100, &samples, &samples).unwrap();

        let meta = cache.load_or_analyze_meta("split".into(), &audio).unwrap();
        let key = fingerprint_file(&audio).unwrap();
        let json_str = std::fs::read_to_string(dir.join(format!("{key}.json"))).unwrap();
        assert!(!json_str.contains("buckets"), "peaks should not be serialized in json: {json_str}");
        assert!(dir.join(format!("{key}.peaks")).is_file());

        let peaks = cache.load_peaks(&audio).unwrap().expect("peaks file exists");
        assert!(!peaks.buckets.is_empty());
        assert_eq!(meta.asset.id, "split");

        assert_eq!(cache.clear().unwrap(), 1);
        assert!(!dir.join(format!("{key}.peaks")).exists());
    }
}
