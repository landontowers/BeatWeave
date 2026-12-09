//! Background library analyzer, stem-splitting worker, and persistence coordinator.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use mix_analysis::AnalysisCache;
use mix_library::{
    ImportReport, ImportScan, LibraryIndex, LibrarySnapshot, OrganizeAction, PendingLibraryWrite, StemStatus,
};
use mix_stems::{StemCache, StemEngine, StemSplitProgress};
use mix_types::Relock;
use serde::Serialize;

/// Lightweight per-track progress delta emitted during stem separation (`PERF-12`).
#[derive(Debug, Clone, Serialize)]
pub struct LibraryProgress {
    pub path: String,
    pub stem_progress: Option<f32>,
    pub stem_stage: Option<String>,
    pub stem_provider: Option<String>,
}

/// UI / host event sink for [`LibraryService`] updates.
pub trait LibraryEvents: Send + Sync {
    fn library_updated(&self, snapshot: &LibrarySnapshot);
    fn library_progress(&self, _progress: &LibraryProgress) {}
    fn stems_ready(&self);
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryImported {
    pub snapshot: LibrarySnapshot,
    pub report: ImportReport,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryOrganized {
    pub snapshot: LibrarySnapshot,
    pub id: Option<String>,
}

/// Manages library index state, background analysis threads, and HTDemucs stem separation.
pub struct LibraryService {
    cache_dir: PathBuf,
    index: Mutex<LibraryIndex>,
    persist_gen: Mutex<u64>,
    wake: Condvar,
    stem_wake: Condvar,
    events: Mutex<Option<Arc<dyn LibraryEvents>>>,
}

impl LibraryService {
    pub fn new(cache_dir: PathBuf, index_path: PathBuf) -> Result<Arc<Self>, String> {
        let cache = AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
        let stem_cache = StemCache::new(cache_dir.clone()).ok();
        let index =
            LibraryIndex::load_or_new_with_stems(index_path, &cache, stem_cache.as_ref()).with_deferred_writes();
        Ok(Arc::new(Self {
            cache_dir,
            index: Mutex::new(index),
            persist_gen: Mutex::new(0),
            wake: Condvar::new(),
            stem_wake: Condvar::new(),
            events: Mutex::new(None),
        }))
    }

    pub fn cache_dir(&self) -> &PathBuf {
        &self.cache_dir
    }

    /// Marks a song's stems failed when playback finds its stem cache unreadable (`AUD-20`).
    pub fn stem_failure_hook(self: &Arc<Self>) -> mix_engine::StemFailureHook {
        let svc = Arc::downgrade(self);
        Arc::new(move |path: &Path, err: &str| {
            let Some(svc) = svc.upgrade() else { return };
            let (snap, pending) = {
                let mut guard = svc.index.relock();
                guard.mark_stem_failed(&path.to_string_lossy(), format!("stem cache unreadable: {err}"));
                (guard.snapshot(), guard.take_pending_writes())
            };
            svc.flush_writes(pending);
            svc.emit_snapshot(&snap);
        })
    }

    /// Writes serialized `index.json` / `organization.json` bytes outside `self.index` so
    /// readers never block on disk I/O, while serializing writers by generation.
    pub fn flush_writes(&self, pending: PendingLibraryWrite) {
        if pending.is_empty() {
            return;
        }
        let mut last_gen = self.persist_gen.relock();
        if pending.generation <= *last_gen {
            return;
        }
        *last_gen = pending.generation;
        let err = pending.flush().err();
        let snap_after = if let Some(ref msg) = err {
            eprintln!("library persistence error: {msg}");
            let mut guard = self.index.relock();
            guard.set_persist_error(err);
            Some(guard.snapshot())
        } else {
            self.index.relock().set_persist_error(None);
            None
        };
        if let Some(snap) = snap_after {
            self.emit_snapshot(&snap);
        }
    }

    fn emit_snapshot(&self, snap: &LibrarySnapshot) {
        if let Some(events) = self.events.relock().as_ref().cloned() {
            events.library_updated(snap);
        }
    }

    fn emit_progress(&self, progress: &LibraryProgress) {
        if let Some(events) = self.events.relock().as_ref().cloned() {
            events.library_progress(progress);
        }
    }

    fn emit_stems_ready(&self) {
        if let Some(events) = self.events.relock().as_ref().cloned() {
            events.stems_ready();
        }
    }

    /// Attaches `events` and starts background analysis + stem-splitting worker threads.
    pub fn start(self: &Arc<Self>, events: Arc<dyn LibraryEvents>) -> Result<(), String> {
        *self.events.relock() = Some(events);
        let analyzers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
        for n in 0..analyzers {
            let worker = Arc::clone(self);
            std::thread::Builder::new()
                .name(format!("mix-library-analyzer-{n}"))
                .spawn(move || {
                    let Ok(cache) = AnalysisCache::new(worker.cache_dir.clone()) else {
                        return;
                    };
                    loop {
                        let (path, active_snap) = {
                            let mut guard = worker.index.relock();
                            let next = loop {
                                if let Some(p) = guard.next_pending() {
                                    break p;
                                }
                                guard = worker.wake.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
                            };
                            (next, guard.snapshot())
                        };
                        worker.emit_snapshot(&active_snap);

                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            cache.load_or_analyze("library".into(), Path::new(&path))
                        }));
                        let (done_snap, pending) = {
                            let mut guard = worker.index.relock();
                            match result {
                                Ok(Ok(analyzed)) => guard.mark_ready(&path, &analyzed),
                                Ok(Err(e)) => guard.mark_failed(&path, e.to_string()),
                                Err(_) => guard.mark_failed(&path, "Track analysis panicked".into()),
                            }
                            (guard.snapshot(), guard.take_pending_writes())
                        };
                        worker.flush_writes(pending);
                        worker.emit_snapshot(&done_snap);
                    }
                })
                .map_err(|e| format!("failed to spawn library analyzer thread {n}: {e}"))?;
        }

        let stem_worker = Arc::clone(self);
        std::thread::Builder::new()
            .name("mix-stem-splitter".into())
            .spawn(move || {
                let Ok(stem_cache) = StemCache::new(stem_worker.cache_dir.clone()) else {
                    return;
                };
                let stem_engine = StemEngine::new(stem_worker.cache_dir.clone());
                loop {
                    let (path, hash, start_snap) = {
                        let mut guard = stem_worker.index.relock();
                        let next = loop {
                            if let Some(pair) = guard.next_stem_pending() {
                                break pair;
                            }
                            guard =
                                stem_worker.stem_wake.wait(guard).unwrap_or_else(std::sync::PoisonError::into_inner);
                        };
                        (next.0, next.1, guard.snapshot())
                    };
                    stem_worker.emit_snapshot(&start_snap);

                    let mut last_emit = Instant::now();
                    // A panic in the GPU stack must fail this one job, not stop the splitter.
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        stem_cache.split_and_cache(&stem_engine, Path::new(&path), &hash, |prog| {
                            let (frac, stage, prov) = match prog {
                                StemSplitProgress::DownloadingModel { downloaded_bytes, total_bytes } => {
                                    let p = total_bytes
                                        .filter(|&t| t > 0)
                                        .map(|t| (downloaded_bytes as f32 / t as f32) * 0.2);
                                    let mb = downloaded_bytes as f64 / (1024.0 * 1024.0);
                                    (p, format!("Downloading HTDemucs ({mb:.0} MB)…"), None)
                                }
                                StemSplitProgress::LoadingModel { provider } => {
                                    (Some(0.05), format!("Loading {}…", provider.label()), Some(provider))
                                }
                                StemSplitProgress::WarmingShaders { provider } => (
                                    Some(0.1),
                                    format!("Compiling {} shaders (first run)…", provider.label()),
                                    Some(provider),
                                ),
                                StemSplitProgress::Separating { completed_chunks, total_chunks, provider } => {
                                    let p = 0.1 + 0.8 * (completed_chunks as f32 / total_chunks.max(1) as f32);
                                    (
                                        Some(p),
                                        format!(
                                            "Separating {}/{} ({})",
                                            completed_chunks,
                                            total_chunks,
                                            provider.label()
                                        ),
                                        Some(provider),
                                    )
                                }
                                StemSplitProgress::EncodingStems => {
                                    (Some(0.95), "Encoding 24-bit stem FLACs…".into(), None)
                                }
                            };
                            let should_emit = frac.is_some_and(|v| v >= 0.94) || last_emit.elapsed().as_millis() >= 200;
                            {
                                let progress_payload = should_emit.then(|| LibraryProgress {
                                    path: path.clone(),
                                    stem_progress: frac,
                                    stem_stage: Some(stage.clone()),
                                    stem_provider: prov.map(|p| p.label().to_string()),
                                });
                                let mut guard = stem_worker.index.relock();
                                guard.update_stem_progress(&path, frac, stage, prov);
                                drop(guard);
                                if let Some(progress_payload) = progress_payload {
                                    last_emit = Instant::now();
                                    stem_worker.emit_progress(&progress_payload);
                                }
                            }
                        })
                    }));
                    let result = match result {
                        Ok(r) => r.map_err(|e| e.to_string()),
                        Err(_) => Err("Stem split panicked".to_string()),
                    };

                    let (done_snap, pending) = {
                        let mut guard = stem_worker.index.relock();
                        match &result {
                            Ok(cached) => guard.mark_stem_ready(&path, cached),
                            Err(e) => guard.mark_stem_failed(&path, e.clone()),
                        }
                        (guard.snapshot(), guard.take_pending_writes())
                    };
                    stem_worker.flush_writes(pending);
                    if result.is_ok() {
                        stem_worker.emit_stems_ready();
                    }
                    stem_worker.emit_snapshot(&done_snap);
                }
            })
            .map_err(|e| format!("failed to spawn stem splitter thread: {e}"))?;

        if !self.index.relock().watched_folders().is_empty() {
            let rescan_worker = Arc::clone(self);
            std::thread::Builder::new()
                .name("mix-library-rescan".into())
                .spawn(move || {
                    rescan_worker.rescan_watched_folders();
                })
                .map_err(|e| format!("failed to spawn library rescan thread: {e}"))?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Result<LibrarySnapshot, String> {
        let guard = self.index.relock();
        Ok(guard.snapshot())
    }

    pub fn import_paths(&self, inputs: &[PathBuf], folder: Option<&str>) -> Result<LibraryImported, String> {
        self.import_paths_inner(inputs, folder, true)
    }

    /// Rescans filesystem folders previously added to the library for any new tracks.
    pub fn rescan_watched_folders(&self) {
        let watched = self.index.relock().watched_folders();
        for w in watched {
            let path = PathBuf::from(&w.path);
            if path.is_dir() {
                let _ = self.import_paths_inner(&[path], w.folder.as_deref(), false);
            }
        }
    }

    fn import_paths_inner(
        &self,
        inputs: &[PathBuf],
        folder: Option<&str>,
        emit_if_unchanged: bool,
    ) -> Result<LibraryImported, String> {
        let cache = AnalysisCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        let skip = self.index.relock().imported_paths();
        let scan = ImportScan::read(&cache, inputs, &skip);
        let stem_cache = StemCache::new(self.cache_dir.clone()).ok();
        let (report, snap, pending) = {
            let mut guard = self.index.relock();
            let report = guard.merge_import(scan, folder);
            if let Some(sc) = &stem_cache {
                guard.sync_stem_cache(sc);
            }
            (report, guard.snapshot(), guard.take_pending_writes())
        };
        let changed = !pending.is_empty();
        self.flush_writes(pending);
        if report.queued > 0 {
            self.wake.notify_all();
        }
        if emit_if_unchanged || changed {
            self.emit_snapshot(&snap);
        }
        Ok(LibraryImported { snapshot: snap, report })
    }

    pub fn organize(&self, action: OrganizeAction) -> Result<LibraryOrganized, String> {
        let (id, snap, pending) = {
            let mut guard = self.index.relock();
            let id = guard.organize(action)?;
            (id, guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        self.emit_snapshot(&snap);
        Ok(LibraryOrganized { snapshot: snap, id })
    }

    pub fn remove_track(&self, path: &str) -> Result<LibrarySnapshot, String> {
        let (snap, pending) = {
            let mut guard = self.index.relock();
            guard.remove_track(path);
            (guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    pub fn refresh_after_cache_clear(&self) {
        if let Ok(cache) = AnalysisCache::new(self.cache_dir.clone()) {
            let (queued, snap, pending) = {
                let mut guard = self.index.relock();
                let queued = guard.refresh_cache_status(&cache);
                (queued, guard.snapshot(), guard.take_pending_writes())
            };
            self.flush_writes(pending);
            if queued > 0 {
                self.wake.notify_all();
            }
            self.emit_snapshot(&snap);
        }
    }

    pub fn request_stem_split(&self, path: &str) -> Result<LibrarySnapshot, String> {
        let cache = AnalysisCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        let stem_cache = StemCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        let (entry, snap, pending) = {
            let mut guard = self.index.relock();
            let entry = guard.request_stem_split(Path::new(path), &cache, &stem_cache)?;
            (entry, guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        if entry.stem_status == StemStatus::Ready {
            self.emit_stems_ready();
        } else {
            self.stem_wake.notify_all();
        }
        self.emit_snapshot(&snap);
        Ok(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    struct ChanEvents(mpsc::Sender<LibrarySnapshot>);

    impl LibraryEvents for ChanEvents {
        fn library_updated(&self, snapshot: &LibrarySnapshot) {
            let _ = self.0.send(snapshot.clone());
        }
        fn stems_ready(&self) {}
    }

    #[test]
    fn rescan_on_start_adds_new_tracks_in_previously_added_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_dir = tmp.path().join("cache");
        let index_path = cache_dir.join("library").join("index.json");
        let music = tmp.path().join("TechHouse");
        std::fs::create_dir_all(&music).unwrap();
        std::fs::write(music.join("existing.flac"), b"fLaC-existing").unwrap();

        // First session: user adds the `TechHouse` folder to the library.
        {
            let svc = LibraryService::new(cache_dir.clone(), index_path.clone()).unwrap();
            let res = svc.import_paths(std::slice::from_ref(&music), None).unwrap();
            assert_eq!(res.report.added, 1);
        }

        // Between launches: a new track is added inside a new subfolder of `TechHouse`.
        let sub = music.join("Fresh");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("new_track.flac"), b"fLaC-new-track").unwrap();

        // Next app launch: `LibraryService::start` rescans `TechHouse` and picks up `new_track.flac`.
        let svc = LibraryService::new(cache_dir, index_path).unwrap();
        let (tx, rx) = mpsc::channel();
        svc.start(Arc::new(ChanEvents(tx))).unwrap();

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = false;
        while Instant::now() < deadline {
            if svc.snapshot().unwrap().tracks.iter().any(|t| t.title == "new_track") {
                found = true;
                break;
            }
            let _ = rx.recv_timeout(Duration::from_millis(50));
        }
        assert!(found, "expected startup rescan to add new_track.flac");
        let snap = svc.snapshot().unwrap();
        assert_eq!(snap.total, 2);
        assert!(snap.folders.iter().any(|f| f.name == "Fresh"));
    }
}
