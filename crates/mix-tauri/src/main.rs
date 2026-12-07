#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use std::time::Instant;

use mix_analysis::{PeakBucket, fingerprint_file};
use mix_dsl::song_edit::{self, SongPart};
use mix_dsl::{AstPatch, DslError};
use mix_engine::{
    EngineService, ImportReport, LibraryIndex, LibrarySnapshot, OrganizeAction, PreviewTransport, ProjectSnapshot,
    RenderOptions, TransportHandle,
};
use mix_stems::{StemCache, StemEngine, StemSplitProgress};
use mix_types::{AstOrigin, CompiledMix, Relock, StemKind, TrackPlacement};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, State};

mod v2;

fn panic_message(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(s) = payload.downcast_ref::<&str>() {
        s
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.as_str()
    } else {
        "unexpected panic"
    }
}

/// Runs a Tauri command body inside `catch_unwind` so a panic surfaces as an error instead of
/// poisoning locks or aborting the process at an FFI boundary.
pub(crate) fn catch_command<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)) {
        Ok(res) => res,
        Err(payload) => Err(format!("internal error: {}", panic_message(&*payload))),
    }
}

async fn spawn_command<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || catch_command(work)).await.map_err(|e| e.to_string())?
}

struct LibraryWorker {
    cache_dir: PathBuf,
    index: Mutex<LibraryIndex>,
    persist_gen: Mutex<u64>,
    wake: Condvar,
    stem_wake: Condvar,
    app: Mutex<Option<tauri::AppHandle>>,
    engine: Mutex<Option<Arc<Mutex<EngineService>>>>,
}

impl LibraryWorker {
    fn new(cache_dir: PathBuf, index_path: PathBuf) -> Result<Arc<Self>, String> {
        let cache = mix_analysis::AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
        let stem_cache = StemCache::new(cache_dir.clone()).ok();
        let index =
            LibraryIndex::load_or_new_with_stems(index_path, &cache, stem_cache.as_ref()).with_deferred_writes();
        Ok(Arc::new(Self {
            cache_dir,
            index: Mutex::new(index),
            persist_gen: Mutex::new(0),
            wake: Condvar::new(),
            stem_wake: Condvar::new(),
            app: Mutex::new(None),
            engine: Mutex::new(None),
        }))
    }

    /// Writes serialized `index.json` / `organization.json` bytes outside `self.index` so
    /// readers never block on disk I/O, while serialising writers by generation.
    fn flush_writes(&self, pending: mix_engine::PendingLibraryWrite) {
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

    fn attach_engine(&self, engine: Arc<Mutex<EngineService>>) {
        *self.engine.relock() = Some(engine);
    }

    /// Lets the engine pick up stems that just became ready.
    fn refresh_engine_stems(&self) {
        let engine = self.engine.relock().clone();
        if let Some(engine) = engine
            && let Err(e) = engine.relock().refresh_stems()
        {
            eprintln!("warning: refreshing stems failed: {e}");
        }
    }

    fn emit_snapshot(&self, snap: &LibrarySnapshot) {
        if let Some(app) = self.app.relock().as_ref() {
            let _ = app.emit("library-updated", snap);
        }
    }

    /// Tells the UI the engine's project changed without it asking (a playing setlist edited).
    fn emit_project(&self, snap: &ProjectSnapshot) {
        if let Some(app) = self.app.relock().as_ref() {
            let _ = app.emit("project-updated", snap);
        }
    }

    fn start(self: &Arc<Self>, app_handle: tauri::AppHandle) -> Result<(), String> {
        *self.app.relock() = Some(app_handle);
        // Each analysis is single-threaded, so several run side by side. Half the cores, at most
        // four: an analysis peaks near 2 GB of memory, and playback needs CPU headroom.
        let analyzers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4);
        for n in 0..analyzers {
            let worker = Arc::clone(self);
            std::thread::Builder::new()
                .name(format!("mix-library-analyzer-{n}"))
                .spawn(move || {
                    let Ok(cache) = mix_analysis::AnalysisCache::new(worker.cache_dir.clone()) else {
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
                                let mut guard = stem_worker.index.relock();
                                guard.update_stem_progress(&path, frac, stage, prov);
                                if should_emit {
                                    last_emit = Instant::now();
                                    let snap = guard.snapshot();
                                    drop(guard);
                                    stem_worker.emit_snapshot(&snap);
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
                        stem_worker.refresh_engine_stems();
                    }
                    stem_worker.emit_snapshot(&done_snap);
                }
            })
            .map_err(|e| format!("failed to spawn stem splitter thread: {e}"))?;
        Ok(())
    }

    fn snapshot(&self) -> Result<LibrarySnapshot, String> {
        let guard = self.index.relock();
        Ok(guard.snapshot())
    }

    fn import_paths(&self, inputs: &[PathBuf], folder: Option<&str>) -> Result<LibraryImported, String> {
        let cache = mix_analysis::AnalysisCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        // Walk, fingerprint and read the files without the lock: a big folder takes a while, and
        // the library, the analysers and the setlist commands all wait on the lock.
        let skip = self.index.relock().imported_paths();
        let scan = mix_engine::ImportScan::read(&cache, inputs, &skip);
        let (report, snap, pending) = {
            let mut guard = self.index.relock();
            let report = guard.merge_import(scan, folder);
            (report, guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        if report.queued > 0 {
            self.wake.notify_all();
        }
        self.emit_snapshot(&snap);
        Ok(LibraryImported { snapshot: snap, report })
    }

    fn organize(&self, action: OrganizeAction) -> Result<LibraryOrganized, String> {
        let (id, snap, pending) = {
            let mut guard = self.index.relock();
            let id = guard.organize(action)?;
            (id, guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        self.emit_snapshot(&snap);
        Ok(LibraryOrganized { snapshot: snap, id })
    }

    fn remove_track(&self, path: &str) -> Result<LibrarySnapshot, String> {
        let (snap, pending) = {
            let mut guard = self.index.relock();
            guard.remove_track(path);
            (guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        self.emit_snapshot(&snap);
        Ok(snap)
    }

    fn refresh_after_cache_clear(&self) {
        if let Ok(cache) = mix_analysis::AnalysisCache::new(self.cache_dir.clone()) {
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

    fn request_stem_split(&self, path: &str) -> Result<LibrarySnapshot, String> {
        let cache = mix_analysis::AnalysisCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        let stem_cache = StemCache::new(self.cache_dir.clone()).map_err(|e| e.to_string())?;
        let (entry, snap, pending) = {
            let mut guard = self.index.relock();
            let entry = guard.request_stem_split(Path::new(path), &cache, &stem_cache)?;
            (entry, guard.snapshot(), guard.take_pending_writes())
        };
        self.flush_writes(pending);
        if entry.stem_status == mix_engine::StemStatus::Ready {
            self.refresh_engine_stems();
        } else {
            self.stem_wake.notify_all();
        }
        self.emit_snapshot(&snap);
        Ok(snap)
    }
}

struct AppState {
    engine: Arc<Mutex<EngineService>>,
    live_mix: Arc<std::sync::RwLock<(u64, CompiledMix)>>,
    transport: Arc<Mutex<Option<PreviewTransport>>>,
    transport_handle: Arc<Mutex<Option<TransportHandle>>>,
    transport_lifecycle: Arc<Mutex<()>>,
    playback_offset_sec: Arc<Mutex<f64>>,
    library: Arc<LibraryWorker>,
    /// Set by `cancel_export` to stop the export that is rendering.
    export_cancel: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Deserialize)]
struct RenderOptionsDto {
    block_size: usize,
    click_track: bool,
    solo_deck: Option<String>,
    #[serde(default)]
    muted_decks: Vec<String>,
}

impl From<RenderOptionsDto> for RenderOptions {
    fn from(d: RenderOptionsDto) -> Self {
        Self {
            block_size: d.block_size,
            click_track: d.click_track,
            solo_deck: d.solo_deck,
            muted_decks: d.muted_decks,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind")]
enum AstPatchDto {
    ReplaceSpan { byte_start: usize, byte_end: usize, replacement: String },
    UpdateKeyframe { origin: AstOrigin, replacement: String },
    DeleteKeyframe { origin: AstOrigin },
    InsertRampPoint { stmt_id: u64, after_node_id: u64, replacement: String },
    ConnectKeyframes { left: AstOrigin, right: AstOrigin },
    SetSegmentCurve { left: AstOrigin, right: AstOrigin, curve: Option<String> },
    ExtendFromPoint { anchor: AstOrigin, replacement: String, beat_is_after: bool },
    DeleteStatements { ids: Vec<u64> },
    UnrollTemplate { call_id: u64 },
}

impl From<AstPatchDto> for AstPatch {
    fn from(d: AstPatchDto) -> Self {
        match d {
            AstPatchDto::ReplaceSpan { byte_start, byte_end, replacement } => {
                AstPatch::ReplaceSpan { byte_start, byte_end, replacement }
            }
            AstPatchDto::UpdateKeyframe { origin, replacement } => AstPatch::UpdateKeyframe { origin, replacement },
            AstPatchDto::DeleteKeyframe { origin } => AstPatch::DeleteKeyframe { origin },
            AstPatchDto::InsertRampPoint { stmt_id, after_node_id, replacement } => {
                AstPatch::InsertRampPoint { stmt_id, after_node_id, replacement }
            }
            AstPatchDto::ConnectKeyframes { left, right } => AstPatch::ConnectKeyframes { left, right },
            AstPatchDto::SetSegmentCurve { left, right, curve } => AstPatch::SetSegmentCurve { left, right, curve },
            AstPatchDto::ExtendFromPoint { anchor, replacement, beat_is_after } => {
                AstPatch::ExtendFromPoint { anchor, replacement, beat_is_after }
            }
            AstPatchDto::DeleteStatements { ids } => AstPatch::DeleteStatements { ids },
            AstPatchDto::UnrollTemplate { call_id } => AstPatch::UnrollTemplate { call_id },
        }
    }
}

#[derive(Debug, Serialize)]
struct PlaybackCursorDto {
    sample: usize,
    sec: f64,
    beat: f64,
    bpm: f64,
    is_playing: bool,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct BeatPositionDto {
    sec: f64,
    bpm: f64,
}

fn last_project_file(cache_dir: &Path) -> PathBuf {
    cache_dir.join("last_project.txt")
}

fn save_last_project(cache_dir: &Path, path: &Path) {
    let file = last_project_file(cache_dir);
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = mix_types::write_replace(&file, path.to_string_lossy().as_bytes());
}

#[tauri::command]
async fn open_project(state: State<'_, AppState>, path: String) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let p = PathBuf::from(&path);
        let text = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
        mix_engine::warm_analysis(&cache_dir, Some(&p), &text);
        let mut eng = engine.relock();
        let snap = eng.load_script(&p).map_err(|e| e.to_string())?;
        save_last_project(&cache_dir, &p);
        Ok(snap)
    })
    .await
}

#[tauri::command]
async fn new_project(state: State<'_, AppState>, path: String) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let starter = r#"set {
  sample_rate = 44100
  target_lufs = -14.0
  default_pitch_mode = key_lock
  initial_bpm = 128.0
  deck_count = 2
}

timeline {
}
"#;
        let p = PathBuf::from(&path);
        mix_types::write_replace(&p, starter).map_err(|e| e.to_string())?;
        let mut eng = engine.relock();
        let snap = eng.load_script(&p).map_err(|e| e.to_string())?;
        save_last_project(&cache_dir, &p);
        Ok(snap)
    })
    .await
}

#[tauri::command]
async fn open_last_project(state: State<'_, AppState>) -> Result<Option<ProjectSnapshot>, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let Ok(raw) = std::fs::read_to_string(last_project_file(&cache_dir)) else {
            return Ok(None);
        };
        let path_str = raw.trim();
        if path_str.is_empty() {
            return Ok(None);
        }
        let path = Path::new(path_str);
        if !path.is_file() {
            return Ok(None);
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            return Ok(None);
        };
        mix_engine::warm_analysis(&cache_dir, Some(path), &text);
        let mut eng = engine.relock();
        eng.load_script(path).map(Some).map_err(|e| format!("Couldn't reopen {}: {e}", path.display()))
    })
    .await
}

#[tauri::command]
fn set_echo_time(state: State<'_, AppState>, beats: f64) -> Result<ProjectSnapshot, String> {
    catch_command(|| {
        let beats = beats.clamp(0.0625, 4.0);
        let mut eng = state.engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;
        let text = snap.script_text;

        let ast = mix_dsl::parse_script(&text).map_err(|e| e.to_string())?;
        let mut patched = None;
        for item in &ast.items {
            if let mix_dsl::ast::TopItem::Set(assigns) = &item.node {
                if let Some(et) = assigns.iter().find(|a| a.key == "echo_time") {
                    patched = Some(AstPatch::ReplaceSpan {
                        byte_start: et.value.span.start,
                        byte_end: et.value.span.end,
                        replacement: format!("{beats:.4}b"),
                    });
                } else {
                    patched = Some(AstPatch::ReplaceSpan {
                        byte_start: item.span.end - 1,
                        byte_end: item.span.end - 1,
                        replacement: format!("  echo_time = {beats:.4}b\n"),
                    });
                }
                break;
            }
        }

        let patch = patched.unwrap_or_else(|| AstPatch::ReplaceSpan {
            byte_start: 0,
            byte_end: 0,
            replacement: format!("set {{\n  echo_time = {beats:.4}b\n}}\n\n"),
        });
        eng.apply_ast_patch(patch).map_err(|e| e.to_string())
    })
}

#[tauri::command]
fn set_fx_default(state: State<'_, AppState>, key: String, value: f64) -> Result<ProjectSnapshot, String> {
    catch_command(|| {
        // (key, min, max, DSL suffix)
        const KEYS: &[(&str, f64, f64, &str)] = &[
            ("echo_time", 0.0625, 4.0, "b"),
            ("echo_feedback", 0.0, 0.95, ""),
            ("echo_damping", 0.0, 0.95, ""),
            ("reverb_size", 0.1, 0.96, ""),
            ("reverb_damping", 0.0, 0.95, ""),
            ("gate_rate", 0.0625, 4.0, ""),
            ("gate_duty", 0.1, 0.9, ""),
            ("roll_beats", 0.0625, 4.0, ""),
            ("crush_bits", 2.0, 24.0, ""),
            ("crush_downsample", 1.0, 32.0, ""),
            ("drive_amount", 1.0, 10.0, ""),
            ("flanger_rate", 0.05, 5.0, ""),
            ("flanger_feedback", -0.85, 0.85, ""),
            ("phaser_rate", 0.05, 5.0, ""),
            ("phaser_feedback", -0.85, 0.85, ""),
            ("chorus_rate", 0.05, 5.0, ""),
            ("chorus_depth", 0.5, 12.0, ""),
            ("duck_rate", 0.25, 4.0, ""),
            ("duck_release", 0.15, 0.95, ""),
            ("autopan_rate", 0.25, 8.0, ""),
            ("tremolo_rate", 0.125, 4.0, ""),
            ("shimmer_beats", 0.0625, 4.0, ""),
            ("shimmer_feedback", 0.0, 0.95, ""),
            ("riser_res", 0.5, 8.0, ""),
            ("riser_style", 0.0, 5.0, ""),
            ("riser_pitch", -24.0, 24.0, ""),
            ("riser_range", 0.0, 48.0, ""),
            ("lpf_res", 0.5, 8.0, ""),
            ("hpf_res", 0.5, 8.0, ""),
        ];
        let &(_, lo, hi, suffix) =
            KEYS.iter().find(|(k, ..)| *k == key.as_str()).ok_or_else(|| format!("unknown effect setting '{key}'"))?;
        let v = value.clamp(lo, hi);

        let mut eng = state.engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;
        let text = snap.script_text;
        let ast = mix_dsl::parse_script(&text).map_err(|e| e.to_string())?;

        let rendered = format!("{v:.4}{suffix}");
        let mut patched = None;
        for item in &ast.items {
            if let mix_dsl::ast::TopItem::Set(assigns) = &item.node {
                if let Some(a) = assigns.iter().find(|a| a.key == key) {
                    patched = Some(AstPatch::ReplaceSpan {
                        byte_start: a.value.span.start,
                        byte_end: a.value.span.end,
                        replacement: rendered.clone(),
                    });
                } else {
                    patched = Some(AstPatch::ReplaceSpan {
                        byte_start: item.span.end - 1,
                        byte_end: item.span.end - 1,
                        replacement: format!("  {key} = {rendered}\n"),
                    });
                }
                break;
            }
        }
        let patch = patched.unwrap_or_else(|| AstPatch::ReplaceSpan {
            byte_start: 0,
            byte_end: 0,
            replacement: format!("set {{\n  {key} = {rendered}\n}}\n\n"),
        });
        eng.apply_ast_patch(patch).map_err(|e| e.to_string())
    })
}

fn patch_deck_count_in_text(text: &str, min_count: usize, exact: bool) -> Result<String, String> {
    let target = min_count.clamp(1, 4);
    let ast = mix_dsl::parse_script(text).map_err(|e| e.to_string())?;
    let mut current_count = 2usize;
    let mut patch = None;
    for item in &ast.items {
        if let mix_dsl::ast::TopItem::Set(assigns) = &item.node {
            if let Some(dc) = assigns.iter().find(|a| a.key == "deck_count") {
                if let mix_dsl::ast::Expr::Number(n, _) = dc.value.node {
                    current_count = n.round().clamp(1.0, 4.0) as usize;
                }
                if exact || current_count < target {
                    patch = Some(AstPatch::ReplaceSpan {
                        byte_start: dc.value.span.start,
                        byte_end: dc.value.span.end,
                        replacement: target.to_string(),
                    });
                }
            } else if exact || current_count < target {
                patch = Some(AstPatch::ReplaceSpan {
                    byte_start: item.span.end - 1,
                    byte_end: item.span.end - 1,
                    replacement: format!("  deck_count = {target}\n"),
                });
            }
            break;
        }
    }
    let Some(p) = patch.or_else(|| {
        (exact || current_count < target).then(|| AstPatch::ReplaceSpan {
            byte_start: 0,
            byte_end: 0,
            replacement: format!("set {{\n  deck_count = {target}\n}}\n\n"),
        })
    }) else {
        return Ok(text.to_string());
    };
    mix_dsl::apply_patch(text, &p).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_deck_count(state: State<'_, AppState>, count: usize) -> Result<ProjectSnapshot, String> {
    catch_command(|| {
        let mut eng = state.engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;
        let updated = patch_deck_count_in_text(&snap.script_text, count, true)?;
        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
}

#[allow(clippy::too_many_arguments)]
fn build_add_song_script(
    text: &str,
    snap: &CompiledMix,
    track_id: &str,
    script_path_text: &str,
    deck: &str,
    start_beat: Option<f64>,
    bpm: f64,
    downbeat: f64,
    dur_samples: u64,
    sample_rate: u32,
    content_hash: Option<&str>,
) -> Result<String, String> {
    let dur_sec = dur_samples as f64 / sample_rate.max(1) as f64;
    let downbeat_beats = (downbeat * bpm / 60.0).max(0.0);
    let dur_beats = ((dur_sec * bpm / 60.0).max(4.0)).round();

    let decks_empty = snap.placements.is_empty();
    let place_beat = match start_beat {
        Some(b) => (b - downbeat_beats).max(0.0),
        None => {
            // Place the song's first downbeat on the earliest measure boundary (>= min_start)
            // that leaves room before it for the track's pre-downbeat intro (`downbeat_beats`).
            let min_start = snap
                .placements
                .iter()
                .filter(|p| p.deck == deck)
                .map(|p| p.set_start_beat + p.duration_beats)
                .fold(0.0_f64, f64::max);
            let bars = if min_start <= 1e-4 && downbeat_beats <= 1e-4 {
                0.0
            } else {
                ((min_start + downbeat_beats - 1e-4) / 4.0).ceil()
            };
            let first_bar_beat = (bars * 4.0).max(0.0);
            (first_bar_beat - downbeat_beats).max(0.0)
        }
    };
    let cue_in_str = mix_dsl::song_edit::fmt_signed_beats(-downbeat_beats);
    let start_str = mix_dsl::song_edit::fmt_beats(place_beat);

    let escaped_path = mix_dsl::lexer::escape_str(script_path_text);
    // The fingerprint lets the library find the file on a machine where it lives elsewhere.
    let hash_line = content_hash.map(|h| format!("  hash = \"{h}\"\n")).unwrap_or_default();
    let track_decl = format!(
        "track {track_id} \"{escaped_path}\" {{\n  bpm = {bpm:.2}\n  downbeat = {downbeat:.3}s\n{hash_line}}}\n\n"
    );
    let play_decl = format!(
        "  play {track_id} on deck {deck} at {start_str} {{\n    cue_in = {cue_in_str}\n    duration = {dur_beats:.1}b\n    pitch_mode = key_lock\n  }}\n"
    );

    let ast = mix_dsl::parse_script(text).map_err(|e| e.to_string())?;
    let timeline_item = ast
        .items
        .iter()
        .find(|i| matches!(i.node, mix_dsl::ast::TopItem::Timeline(_)))
        .ok_or_else(|| "script has no timeline { } block".to_string())?;

    let t_start = timeline_item.span.start;
    let t_end_inner = timeline_item.span.end - 1;

    let mut edits: Vec<(usize, usize, String)> =
        vec![(t_start, t_start, track_decl), (t_end_inner, t_end_inner, play_decl)];

    // If no tracks are currently placed on any deck, default master initial_bpm to this first song's BPM.
    if decks_empty {
        let mut found_set = false;
        for item in &ast.items {
            if let mix_dsl::ast::TopItem::Set(assigns) = &item.node {
                found_set = true;
                if let Some(ib) = assigns.iter().find(|a| a.key == "initial_bpm") {
                    edits.push((ib.value.span.start, ib.value.span.end, format!("{bpm:.2}")));
                } else {
                    edits.push((item.span.end - 1, item.span.end - 1, format!("  initial_bpm = {bpm:.2}\n")));
                }
                break;
            }
        }
        if !found_set {
            edits.push((0, 0, format!("set {{\n  initial_bpm = {bpm:.2}\n}}\n\n")));
        }
    }

    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut updated = text.to_string();
    let mut limit = usize::MAX;
    for (s, e, rep) in edits {
        if s <= e && e <= limit && e <= updated.len() {
            updated.replace_range(s..e, &rep);
            limit = s;
        }
    }
    Ok(updated)
}

#[tauri::command]
async fn add_song_to_deck(
    state: State<'_, AppState>,
    flac_path: String,
    deck: String,
    start_beat: Option<f64>,
    bpm_override: Option<f64>,
    downbeat_override: Option<f64>,
) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let cache = mix_analysis::AnalysisCache::new(cache_dir).map_err(|e| e.to_string())?;
        let analyzed = cache.load_or_analyze_meta("tmp".into(), Path::new(&flac_path)).map_err(|e| e.to_string())?;
        let mut eng = engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;

        let raw_stem = Path::new(&flac_path).file_stem().and_then(|s| s.to_str()).unwrap_or("song");
        let track_id = unique_track_id(&snap.compiled.tracks, raw_stem);

        // Relative to the script where possible, so the project also opens on the other machine.
        let script_path_text = match snap.script_path.as_deref().and_then(Path::parent) {
            Some(dir) => mix_engine::path_for_script(dir, Path::new(&flac_path)).to_string_lossy().into_owned(),
            None => flac_path.clone(),
        };

        let bpm = bpm_override.unwrap_or(analyzed.asset.beatgrid.bpm);
        let downbeat = downbeat_override.unwrap_or(analyzed.asset.beatgrid.first_downbeat_sec);

        let updated = build_add_song_script(
            &snap.script_text,
            &snap.compiled,
            &track_id,
            &script_path_text,
            &deck,
            start_beat,
            bpm,
            downbeat,
            analyzed.asset.duration_samples,
            analyzed.asset.sample_rate,
            fingerprint_file(Path::new(&flac_path)).ok().as_deref(),
        )?;

        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
    .await
}

/// Analyzes a library file (outside the engine lock; cached after the first time) and works out
/// how the open script would declare it.
fn prepare_new_song<'a>(
    engine: &'a Arc<Mutex<EngineService>>,
    cache_dir: &Path,
    flac_path: &str,
    bpm_override: Option<f64>,
    downbeat_override: Option<f64>,
) -> Result<(PreparedSong, std::sync::MutexGuard<'a, EngineService>), String> {
    let cache = mix_analysis::AnalysisCache::new(cache_dir.to_path_buf()).map_err(|e| e.to_string())?;
    let analyzed = cache.load_or_analyze_meta("tmp".into(), Path::new(flac_path)).map_err(|e| e.to_string())?;
    let hash = fingerprint_file(Path::new(flac_path)).ok();
    let eng = engine.relock();
    let snap = eng.snapshot().map_err(|e| e.to_string())?;
    let raw_stem = Path::new(flac_path).file_stem().and_then(|s| s.to_str()).unwrap_or("song");
    let track_id = unique_track_id(&snap.compiled.tracks, raw_stem);
    let path_text = match snap.script_path.as_deref().and_then(Path::parent) {
        Some(dir) => mix_engine::path_for_script(dir, Path::new(flac_path)).to_string_lossy().into_owned(),
        None => flac_path.to_string(),
    };
    let bpm = bpm_override.unwrap_or(analyzed.asset.beatgrid.bpm);
    let downbeat = downbeat_override.unwrap_or(analyzed.asset.beatgrid.first_downbeat_sec);
    let seconds = analyzed.asset.duration_samples as f64 / analyzed.asset.sample_rate.max(1) as f64;
    let length_beats = ((seconds - downbeat) * bpm / 60.0).floor().max(1.0);
    Ok((PreparedSong { track_id, path_text, bpm, downbeat, hash, length_beats, snap }, eng))
}

struct PreparedSong {
    track_id: String,
    path_text: String,
    bpm: f64,
    downbeat: f64,
    hash: Option<String>,
    length_beats: f64,
    snap: ProjectSnapshot,
}

impl PreparedSong {
    fn new_song(&self) -> song_edit::NewSong<'_> {
        song_edit::NewSong {
            track_id: &self.track_id,
            path: &self.path_text,
            bpm: self.bpm,
            downbeat_sec: self.downbeat,
            hash: self.hash.as_deref(),
            length_beats: self.length_beats,
        }
    }
}

/// Inserts a library song right after a song, with no overlap: it starts where that song ends
/// and every later song moves back to make room (see `song_edit::plan_insert_after`).
#[tauri::command]
async fn insert_song_after(
    state: State<'_, AppState>,
    placement_id: u64,
    flac_path: String,
    bpm_override: Option<f64>,
    downbeat_override: Option<f64>,
) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let (song, mut eng) = prepare_new_song(&engine, &cache_dir, &flac_path, bpm_override, downbeat_override)?;
        let updated =
            song_edit::insert_song_after(&song.snap.script_text, &song.snap.compiled, placement_id, &song.new_song())
                .map_err(|e| e.to_string())?;
        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
    .await
}

/// Puts a library song in a song's place (same deck, start and end); the old song's effects go
/// with it.
#[tauri::command]
async fn replace_song(
    state: State<'_, AppState>,
    placement_id: u64,
    flac_path: String,
    bpm_override: Option<f64>,
    downbeat_override: Option<f64>,
) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let (song, mut eng) = prepare_new_song(&engine, &cache_dir, &flac_path, bpm_override, downbeat_override)?;
        let updated =
            song_edit::replace_song(&song.snap.script_text, &song.snap.compiled, placement_id, &song.new_song())
                .map_err(|e| e.to_string())?;
        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
    .await
}

fn unique_track_id(existing: &HashMap<String, mix_types::TrackAsset>, base: &str) -> String {
    let mut clean: String =
        base.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    let is_reserved = matches!(
        clean.as_str(),
        "set"
            | "track"
            | "play"
            | "deck"
            | "at"
            | "on"
            | "to"
            | "from"
            | "in"
            | "timeline"
            | "preset"
            | "template"
            | "bar"
            | "ramp"
            | "point"
            | "use"
            | "apply"
            | "curve"
            | "bus"
    );
    if clean.is_empty() || is_reserved || clean.chars().next().is_some_and(|c| !c.is_ascii_alphabetic()) {
        clean = format!("t_{clean}");
    }
    let mut candidate = clean.clone();
    let mut n = 2;
    while existing.contains_key(&candidate) {
        candidate = format!("{clean}_{n}");
        n += 1;
    }
    candidate
}

#[tauri::command]
fn split_track_stems(state: State<'_, AppState>, path: String) -> Result<LibrarySnapshot, String> {
    catch_command(|| state.library.request_stem_split(&path))
}

#[tauri::command]
fn split_placement_stems(state: State<'_, AppState>, placement_id: u64) -> Result<LibrarySnapshot, String> {
    catch_command(|| {
        let track_path = {
            let eng = state.engine.relock();
            let mix = eng.compiled().map_err(|e| e.to_string())?;
            let p = mix
                .placements
                .iter()
                .find(|p| p.id == placement_id)
                .ok_or_else(|| format!("placement {placement_id} not found"))?;
            let asset = mix.tracks.get(&p.track_id).ok_or_else(|| format!("track '{}' not found", p.track_id))?;
            asset.path.to_string_lossy().into_owned()
        };
        state.library.request_stem_split(&track_path)
    })
}

#[tauri::command]
async fn extract_stems_to_decks(state: State<'_, AppState>, placement_id: u64) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let snap = engine.relock().snapshot().map_err(|e| e.to_string())?;
        let p = snap
            .compiled
            .placements
            .iter()
            .find(|p| p.id == placement_id)
            .ok_or_else(|| format!("placement {placement_id} not found"))?
            .clone();
        let asset = snap
            .compiled
            .tracks
            .get(&p.track_id)
            .ok_or_else(|| format!("track '{}' not found", p.track_id))?
            .clone();
        let hash = fingerprint_file(&asset.path).map_err(|e| e.to_string())?;
        let stem_cache = StemCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
        let cached = stem_cache
            .get_cached(&hash)
            .ok_or_else(|| "Stems have not been split for this track yet".to_string())?;

        let pid = play_id(&snap.compiled, placement_id).map_err(|e| e.to_string())?;
        let mut updated = song_edit::delete_statements(&snap.script_text, &[pid])
            .map_err(|e| e.to_string())?;
        updated = patch_deck_count_in_text(&updated, 4, false)?;

        let ast = mix_dsl::parse_script(&updated).map_err(|e| e.to_string())?;
        let tl = ast
            .items
            .iter()
            .find(|i| matches!(i.node, mix_dsl::ast::TopItem::Timeline(_)))
            .ok_or_else(|| "script has no timeline { } block".to_string())?;
        let t_start = tl.span.start;
        let t_end_inner = tl.span.end - 1;

        let decks = ["A", "B", "C", "D"];
        let mut track_decls = String::new();
        let mut play_decls = String::new();
        let mut tracks_map = snap.compiled.tracks.clone();

        for (stem, deck) in StemKind::ALL.into_iter().zip(decks) {
            let stem_path = cached
                .file_for(stem)
                .ok_or_else(|| format!("missing cached {} stem", stem.as_str()))?;
            let id = unique_track_id(&tracks_map, &format!("{}_{}", p.track_id, stem.as_str()));
            tracks_map.insert(id.clone(), asset.clone());
            let script_path_text = match snap.script_path.as_deref().and_then(Path::parent) {
                Some(dir) => mix_engine::path_for_script(dir, stem_path)
                    .to_string_lossy()
                    .into_owned(),
                None => stem_path.to_string_lossy().into_owned(),
            };
            let escaped = mix_dsl::lexer::escape_str(&script_path_text);
            track_decls.push_str(&format!(
                "track {id} \"{escaped}\" {{\n  bpm = {:.2}\n  downbeat = {:.3}s\n}}\n\n",
                asset.beatgrid.bpm, asset.beatgrid.first_downbeat_sec
            ));

            let pitch_str = match p.pitch_mode {
                mix_types::PitchMode::KeyLock => "key_lock",
                mix_types::PitchMode::VinylWarp => "vinyl_warp",
            };
            let target_bpm_line = p
                .target_bpm
                .map(|b| format!("    bpm = {b:.2}\n"))
                .unwrap_or_default();
            play_decls.push_str(&format!(
                "  play {id} on deck {deck} at {} {{\n    cue_in = {}\n    duration = {}\n{target_bpm_line}    pitch_mode = {pitch_str}\n  }}\n",
                mix_dsl::song_edit::fmt_beats(p.set_start_beat),
                mix_dsl::song_edit::fmt_signed_beats(p.track_cue_in_beat),
                mix_dsl::song_edit::fmt_beats(p.duration_beats),
            ));
        }

        let mut edits = vec![
            (t_start, t_start, track_decls),
            (t_end_inner, t_end_inner, play_decls),
        ];
        edits.sort_by_key(|b| std::cmp::Reverse(b.0));
        for (s, e, rep) in edits {
            updated.replace_range(s..e, &rep);
        }
        mix_engine::warm_analysis(&cache_dir, snap.script_path.as_deref(), &updated);
        let mut eng = engine.relock();
        if eng.snapshot().map_err(|e| e.to_string())?.script_text != snap.script_text {
            return Err("The mix changed while extracting stems; try again".into());
        }
        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
    .await
}

/// Runs a script edit against the current script and compiled mix, then compiles and saves
/// the result.
fn edit_script(
    state: &State<'_, AppState>,
    edit: impl FnOnce(&str, &CompiledMix) -> Result<String, DslError>,
) -> Result<ProjectSnapshot, String> {
    catch_command(|| {
        let mut eng = state.engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;
        let updated = edit(&snap.script_text, &snap.compiled).map_err(|e| e.to_string())?;
        eng.commit_script_text(&updated).map_err(|e| e.to_string())
    })
}

fn find_placement(mix: &CompiledMix, placement_id: u64) -> Result<&TrackPlacement, DslError> {
    mix.placements
        .iter()
        .find(|p| p.id == placement_id)
        .ok_or_else(|| DslError::Patch(format!("placement {placement_id} not found")))
}

/// The id of the `play` statement behind a song placement.
fn play_id(mix: &CompiledMix, placement_id: u64) -> Result<u64, DslError> {
    match &find_placement(mix, placement_id)?.origin {
        Some(o) if o.template_call_id.is_none() => Ok(o.stmt_id),
        _ => Err(DslError::Patch("this song is played from a template: unroll the template first".into())),
    }
}

/// A song's effect statements that start in `[from, to)` (mix beats), in script order.
fn effects_starting_in(starts: &HashMap<u64, f64>, from: f64, to: f64) -> Vec<u64> {
    let mut ids: Vec<u64> = starts.iter().filter(|(_, b)| from <= **b && **b < to).map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlacementMoveInput {
    placement_id: u64,
    new_deck: String,
    new_start_beat: f64,
}

#[tauri::command]
fn move_song_placement(
    state: State<'_, AppState>,
    placement_id: u64,
    new_deck: String,
    new_start_beat: f64,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| song_edit::move_song(src, mix, placement_id, &new_deck, new_start_beat.max(0.0)))
}

#[tauri::command]
fn move_song_placements(state: State<'_, AppState>, moves: Vec<PlacementMoveInput>) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let mapped: Vec<song_edit::SongMove> = moves
            .iter()
            .map(|m| song_edit::SongMove {
                placement_id: m.placement_id,
                new_deck: m.new_deck.clone(),
                new_start: m.new_start_beat.max(0.0),
            })
            .collect();
        song_edit::move_songs(src, mix, &mapped)
    })
}

#[tauri::command]
fn set_track_bpm(state: State<'_, AppState>, track_id: String, bpm: f64) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| song_edit::set_track_bpm(src, mix, &track_id, bpm))
}

#[tauri::command]
fn reset_track_bpm(state: State<'_, AppState>, track_id: String) -> Result<ProjectSnapshot, String> {
    let detected = {
        let eng = state.engine.relock();
        eng.detected_track_bpm(&track_id).map_err(|e| e.to_string())?
    };
    edit_script(&state, |src, mix| song_edit::set_track_bpm(src, mix, &track_id, detected))
}

fn update_set_tempo(
    state: &State<'_, AppState>,
    mode_str: Option<&str>,
    bpm_val: Option<f64>,
) -> Result<ProjectSnapshot, String> {
    let mut eng = state.engine.relock();
    let snap = eng.snapshot().map_err(|e| e.to_string())?;
    let text = snap.script_text;
    let ast = mix_dsl::parse_script(&text).map_err(|e| e.to_string())?;

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut found_set = false;

    for item in &ast.items {
        if let mix_dsl::ast::TopItem::Set(assigns) = &item.node {
            found_set = true;
            if let Some(m) = mode_str {
                if let Some(tm) = assigns.iter().find(|a| a.key == "tempo_mode") {
                    edits.push((tm.value.span.start, tm.value.span.end, m.to_string()));
                } else {
                    edits.push((item.span.end - 1, item.span.end - 1, format!("  tempo_mode = {m}\n")));
                }
            }
            if let Some(bpm) = bpm_val {
                let clamped = bpm.clamp(40.0, 240.0);
                if let Some(ib) = assigns.iter().find(|a| a.key == "initial_bpm") {
                    edits.push((ib.value.span.start, ib.value.span.end, format!("{clamped:.2}")));
                } else {
                    edits.push((item.span.end - 1, item.span.end - 1, format!("  initial_bpm = {clamped:.2}\n")));
                }
            }
            break;
        }
    }

    // Choosing a tempo mode hands the tempo to it: scripted `ramp tempo` / `set tempo` lines
    // would override either mode while the panel showed another tempo, so they go.
    if mode_str.is_some() {
        edits.extend(scripted_tempo_lines(&text, &ast).into_iter().map(|(s, e)| (s, e, String::new())));
    }

    let mut updated = text.clone();
    if !found_set {
        let mut lines = String::new();
        if let Some(m) = mode_str {
            lines.push_str(&format!("  tempo_mode = {m}\n"));
        }
        if let Some(bpm) = bpm_val {
            lines.push_str(&format!("  initial_bpm = {:.2}\n", bpm.clamp(40.0, 240.0)));
        }
        apply_edits(&mut updated, edits);
        if !lines.is_empty() {
            updated.insert_str(0, &format!("set {{\n{lines}}}\n\n"));
        }
    } else {
        apply_edits(&mut updated, edits);
    }

    if let Some(p) = &snap.script_path {
        mix_types::write_replace(p, &updated).map_err(|e| e.to_string())?;
    }
    eng.update_script_text(&updated).map_err(|e| e.to_string())
}

/// Byte-range replacements, applied from the end so earlier ranges stay valid; one overlapping
/// a range already applied is skipped.
fn apply_edits(text: &mut String, mut edits: Vec<(usize, usize, String)>) {
    edits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut last_start = usize::MAX;
    for (s, e, rep) in edits {
        if e <= last_start && s <= e && e <= text.len() {
            text.replace_range(s..e, &rep);
            last_start = s;
        }
    }
}

/// The whole lines of the timeline's `ramp tempo` and `set tempo` statements (in `at` blocks
/// too), indentation and line break included.
fn scripted_tempo_lines(text: &str, ast: &mix_dsl::ast::MixScript) -> Vec<(usize, usize)> {
    use mix_dsl::ast::{Spanned, TargetExpr, TimelineStmt, TopItem};
    fn walk(stmts: &[Spanned<TimelineStmt>], out: &mut Vec<(usize, usize)>) {
        for st in stmts {
            match &st.node {
                TimelineStmt::Ramp(r) if matches!(r.target, TargetExpr::Tempo) => {
                    out.push((st.span.start, st.span.end))
                }
                TimelineStmt::SetParam(sp) if matches!(sp.target, TargetExpr::Tempo) => {
                    out.push((st.span.start, st.span.end))
                }
                TimelineStmt::At(at) => walk(&at.body, out),
                _ => {}
            }
        }
    }
    let mut spans = Vec::new();
    for item in &ast.items {
        if let TopItem::Timeline(stmts) = &item.node {
            walk(stmts, &mut spans);
        }
    }
    let bytes = text.as_bytes();
    spans
        .into_iter()
        .map(|(mut s, mut e)| {
            while s > 0 && matches!(bytes[s - 1], b' ' | b'\t') {
                s -= 1;
            }
            while e < bytes.len() && matches!(bytes[e], b' ' | b'\t' | b'\r') {
                e += 1;
            }
            if e < bytes.len() && bytes[e] == b'\n' {
                e += 1;
            }
            (s, e)
        })
        .collect()
}

#[tauri::command]
fn set_tempo_mode(state: State<'_, AppState>, manual_bpm: Option<f64>) -> Result<ProjectSnapshot, String> {
    let mode_str = if manual_bpm.is_some() { "manual" } else { "auto_crossfade" };
    update_set_tempo(&state, Some(mode_str), manual_bpm)
}

#[tauri::command]
fn set_master_bpm(state: State<'_, AppState>, bpm: f64) -> Result<ProjectSnapshot, String> {
    update_set_tempo(&state, None, Some(bpm))
}

#[tauri::command]
fn set_placement_target_bpm(
    state: State<'_, AppState>,
    placement_id: u64,
    target_bpm: Option<f64>,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| song_edit::set_song_target_bpm(src, play_id(mix, placement_id)?, target_bpm))
}

#[tauri::command]
fn remove_song_placement(state: State<'_, AppState>, placement_id: u64) -> Result<ProjectSnapshot, String> {
    // The song's own effects go with it.
    edit_script(&state, |src, mix| song_edit::delete_statements(src, &[play_id(mix, placement_id)?]))
}

#[tauri::command]
fn remove_song_placements(state: State<'_, AppState>, placement_ids: Vec<u64>) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let mut ids = Vec::with_capacity(placement_ids.len());
        for pid in &placement_ids {
            let id = play_id(mix, *pid)?;
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        song_edit::delete_statements(src, &ids)
    })
}

/// Copies songs, with their effects, for `paste_songs`. Track files come back absolute, so the
/// songs paste into any script.
#[tauri::command]
fn copy_songs(state: State<'_, AppState>, placement_ids: Vec<u64>) -> Result<Vec<song_edit::CopiedSong>, String> {
    catch_command(|| {
        let eng = state.engine.relock();
        let snap = eng.snapshot().map_err(|e| e.to_string())?;
        let mut copied =
            song_edit::copy_songs(&snap.script_text, &snap.compiled, &placement_ids).map_err(|e| e.to_string())?;
        let script_dir = snap.script_path.as_deref().and_then(Path::parent);
        for song in &mut copied {
            let file = Path::new(&song.file);
            if file.is_relative()
                && let Some(dir) = script_dir
            {
                song.file = dir.join(file).to_string_lossy().into_owned();
            }
        }
        Ok(copied)
    })
}

/// Pastes copied songs with the earliest at `at_beat` (see `song_edit::paste_songs`): on
/// `deck` when given, else on their own decks or the first free arrangement of them.
#[tauri::command]
fn paste_songs(
    state: State<'_, AppState>,
    songs: Vec<song_edit::CopiedSong>,
    at_beat: f64,
    deck: Option<String>,
) -> Result<ProjectSnapshot, String> {
    let mut eng = state.engine.relock();
    let snap = eng.snapshot().map_err(|e| e.to_string())?;
    let script_dir = snap.script_path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let script_path = |file: &str| match &script_dir {
        Some(dir) => mix_engine::path_for_script(dir, Path::new(file)).to_string_lossy().into_owned(),
        None => file.to_string(),
    };
    let updated =
        song_edit::paste_songs(&snap.script_text, &snap.compiled, &songs, at_beat, deck.as_deref(), &script_path)
            .map_err(|e| e.to_string())?;
    eng.commit_script_text(&updated).map_err(|e| e.to_string())
}

#[tauri::command]
fn trim_song_placement(
    state: State<'_, AppState>,
    placement_id: u64,
    new_start_beat: f64,
    new_cue_in_beat: f64,
    new_duration_beats: f64,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let p = find_placement(mix, placement_id)?;
        let min_cue_in = mix
            .tracks
            .get(&p.track_id)
            .map(|a| -(a.beatgrid.first_downbeat_sec * a.beatgrid.bpm / 60.0).max(0.0))
            .unwrap_or(0.0);
        song_edit::set_song_bounds(
            src,
            play_id(mix, placement_id)?,
            new_start_beat.max(0.0),
            new_cue_in_beat.max(min_cue_in),
            new_duration_beats,
        )
    })
}

#[tauri::command]
fn split_song_placement(
    state: State<'_, AppState>,
    placement_id: u64,
    split_beat: f64,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let p = find_placement(mix, placement_id)?;
        let left_dur = split_beat - p.set_start_beat;
        let right_dur = (p.set_start_beat + p.duration_beats) - split_beat;
        if left_dur < 0.0625 || right_dur < 0.0625 {
            return Err(DslError::Patch("split point must be at least 0.0625 beats from both edges".into()));
        }
        // Effects starting after the cut go with the right half.
        let starts = song_edit::song_effect_starts(src, mix, placement_id)?;
        let parts = [
            SongPart { start: p.set_start_beat, cue_in: p.track_cue_in_beat, duration: left_dur, effects: Vec::new() },
            SongPart {
                start: split_beat,
                cue_in: p.track_cue_in_beat + left_dur,
                duration: right_dur,
                effects: effects_starting_in(&starts, split_beat, f64::INFINITY),
            },
        ];
        song_edit::split_song(src, play_id(mix, placement_id)?, &parts)
    })
}

#[tauri::command]
fn combine_split_placements(
    state: State<'_, AppState>,
    left_id: u64,
    right_id: u64,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let left = find_placement(mix, left_id)?;
        let right = find_placement(mix, right_id)?;
        if left.deck != right.deck || left.track_id != right.track_id {
            return Err(DslError::Patch(
                "only contiguous split clips of the same song on the same deck can combine".into(),
            ));
        }
        if left.pitch_mode != right.pitch_mode || left.sync_mode != right.sync_mode {
            return Err(DslError::Patch("clips must share stretch and sync settings to combine".into()));
        }
        let target_bpm_matches = match (left.target_bpm, right.target_bpm) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 1e-3,
            _ => false,
        };
        if !target_bpm_matches || (left.gain_trim_db - right.gain_trim_db).abs() >= 1e-4 {
            return Err(DslError::Patch("clips must share BPM and gain trim to combine".into()));
        }
        let seam_gap = ((left.set_start_beat + left.duration_beats) - right.set_start_beat).abs();
        let cue_gap = ((left.track_cue_in_beat + left.duration_beats) - right.track_cue_in_beat).abs();
        if seam_gap >= 0.02 || cue_gap >= 0.02 {
            return Err(DslError::Patch("clips are not aligned at a continuous split seam".into()));
        }
        let combined_dur = (right.set_start_beat + right.duration_beats) - left.set_start_beat;
        song_edit::combine_split_songs(src, play_id(mix, left_id)?, play_id(mix, right_id)?, combined_dur)
    })
}

/// Beats rendered past the songs' end to catch effect tails (echo, reverb); the clip keeps
/// only the part still sounding.
const BOUNCE_TAIL_BEATS: f64 = 16.0;

/// Combines songs that need not touch or share a deck (a mashup): renders them, exactly as they
/// sound in the mix with their effects baked in, into one new FLAC in `combined/` beside the
/// script, and puts a single song of that file in their place. The render starts on the bar
/// line at or before the first song, so the file's bars line up with the mix; the clip starts
/// where the first song did and ends where the last one does, or later while an effect tail is
/// still sounding. Undo restores the songs; the file stays on disk.
#[tauri::command]
async fn bounce_placements(state: State<'_, AppState>, placement_ids: Vec<u64>) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        // Rendering takes a while: work from a snapshot so playback and the UI are not held up.
        let snap = engine.relock().snapshot().map_err(|e| e.to_string())?;
        let mix = &snap.compiled;
        if placement_ids.len() < 2 {
            return Err("select at least two songs to combine".into());
        }
        let mut chosen: Vec<TrackPlacement> = Vec::new();
        let mut play_ids = Vec::new();
        for id in &placement_ids {
            chosen.push(find_placement(mix, *id).map_err(|e| e.to_string())?.clone());
            play_ids.push(play_id(mix, *id).map_err(|e| e.to_string())?);
        }
        chosen.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat));
        let start = chosen[0].set_start_beat;
        let end = chosen.iter().map(|p| p.set_start_beat + p.duration_beats).fold(f64::MIN, f64::max);
        let bar_start = (start / 4.0).floor() * 4.0;
        let render_end = end + BOUNCE_TAIL_BEATS;

        // The file gets one constant BPM, so the tempo must hold steady across it.
        let bpm = mix.tempo_map.bpm_at_beat(start);
        let mut beat = bar_start;
        while beat <= render_end {
            let here = mix.tempo_map.bpm_at_beat(beat);
            if (here - bpm).abs() > 0.01 {
                return Err(format!(
                    "The tempo changes inside the selection ({bpm:.2} BPM at beat {start:.2}, \
                     {here:.2} BPM at beat {beat:.2}). Combining into a file needs one steady \
                     tempo: give the songs the same BPM first."
                ));
            }
            beat += 0.25;
        }

        let sr = mix.sample_rate;
        let stem_cache = StemCache::new(default_cache_dir()).ok();
        let mut audio = mix_engine::render_placements_aligned(
            mix,
            &placement_ids,
            mix.tempo_map.beat_to_seconds(bar_start),
            mix.tempo_map.beat_to_seconds(render_end),
            stem_cache.as_ref(),
        )
        .map_err(|e| e.to_string())?;
        let samples_per_beat = 60.0 / bpm * sr as f64;
        let last_audible =
            audio.left.iter().zip(&audio.right).rposition(|(l, r)| l.abs().max(r.abs()) > 1e-4).unwrap_or(0);
        let tail_end = bar_start + (last_audible as f64 / samples_per_beat * 4.0).ceil() / 4.0;
        let clip_end = end.max(tail_end).min(render_end);
        let keep = ((clip_end - bar_start) * samples_per_beat).round() as usize;
        audio.left.truncate(keep);
        audio.right.truncate(keep);

        // A new file every time: an undone combine may still be referenced by the redo history.
        let script_dir =
            snap.script_path.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(default_cache_dir);
        let out_dir = mix_types::fsx::create_dir_within(&script_dir, &["combined"])
            .map_err(|e| format!("cannot create the combined folder: {e}"))?;
        let mut names: Vec<&str> = Vec::new();
        for p in &chosen {
            if !names.contains(&p.track_id.as_str()) {
                names.push(&p.track_id);
            }
        }
        let mut base = format!("combined_{}", names.iter().take(2).copied().collect::<Vec<_>>().join("_"));
        if names.len() > 2 {
            base.push_str("_etc");
        }
        let (track_id, file) = (1..)
            .map(|n| {
                let id = unique_track_id(&mix.tracks, &if n == 1 { base.clone() } else { format!("{base}_{n}") });
                let file = out_dir.join(format!("{id}.flac"));
                (id, file)
            })
            .find(|(_, file)| !file.exists())
            .expect("an unused file name");
        mix_analysis::encode_flac_24bit(&file, sr, &audio.left, &audio.right).map_err(|e| e.to_string())?;
        let discard = |msg: String| {
            let _ = std::fs::remove_file(&file);
            msg
        };

        // Analysed now, outside the lock, so compiling the edit below finds it cached.
        mix_analysis::AnalysisCache::new(cache_dir)
            .and_then(|cache| cache.load_or_analyze_meta("tmp".into(), &file))
            .map_err(|e| discard(e.to_string()))?;

        // The first song's deck if nothing else plays there meanwhile, else the first free deck.
        let is_free = |deck: &str| {
            !mix.placements.iter().any(|p| {
                p.deck == deck
                    && !placement_ids.contains(&p.id)
                    && p.set_start_beat < clip_end
                    && p.set_start_beat + p.duration_beats > start
            })
        };
        let deck = std::iter::once(chosen[0].deck.as_str())
            .chain(mix.decks.iter().map(String::as_str))
            .find(|d| is_free(d))
            .unwrap_or(chosen[0].deck.as_str())
            .to_string();

        let path_text = match snap.script_path.as_deref().and_then(Path::parent) {
            Some(dir) => mix_engine::path_for_script(dir, &file).to_string_lossy().into_owned(),
            None => file.to_string_lossy().into_owned(),
        };
        let updated = song_edit::replace_songs_with_track(
            &snap.script_text,
            &play_ids,
            &song_edit::BouncedTrack {
                track_id: &track_id,
                path: &path_text,
                bpm,
                downbeat_sec: 0.0,
                lufs: mix.target_lufs,
                deck: &deck,
                start,
                cue_in: start - bar_start,
                duration: clip_end - start,
            },
        )
        .map_err(|e| discard(e.to_string()))?;

        let mut eng = engine.relock();
        let current = eng.snapshot().map_err(|e| discard(e.to_string()))?;
        if current.script_text != snap.script_text {
            return Err(discard("The mix changed while the songs were rendering; try combining again".into()));
        }
        eng.commit_script_text(&updated).map_err(|e| discard(e.to_string()))
    })
    .await
}

#[tauri::command]
fn loop_song_region(
    state: State<'_, AppState>,
    placement_id: u64,
    loop_start_beat: f64,
    loop_end_beat: f64,
    loop_count: usize,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        let p = find_placement(mix, placement_id)?;
        let p_start = p.set_start_beat;
        let p_end = p.set_start_beat + p.duration_beats;
        let a = loop_start_beat.max(p_start);
        let b = loop_end_beat.min(p_end);
        let loop_dur = b - a;
        if loop_dur < 0.0625 {
            return Err(DslError::Patch("loop region must be at least 0.0625 beats".into()));
        }
        let count = loop_count.clamp(2, 64);
        let starts = song_edit::song_effect_starts(src, mix, placement_id)?;

        let mut parts = Vec::new();
        let before_dur = a - p_start;
        if before_dur >= 0.0625 {
            parts.push(SongPart {
                start: p_start,
                cue_in: p.track_cue_in_beat,
                duration: before_dur,
                effects: Vec::new(),
            });
        }
        let first_pass = parts.len();
        let loop_cue = p.track_cue_in_beat + before_dur;
        for k in 0..count {
            parts.push(SongPart {
                start: a + (k as f64) * loop_dur,
                cue_in: loop_cue,
                duration: loop_dur,
                effects: Vec::new(),
            });
        }
        // Effects inside the looped region play once, on its first pass (the first part keeps
        // whatever no part lists). Effects after it move later with the rest of the song.
        if first_pass > 0 {
            parts[first_pass].effects = effects_starting_in(&starts, a, b);
        }
        let later = effects_starting_in(&starts, b, f64::INFINITY);
        let after_dur = p_end - b;
        if after_dur >= 0.0625 {
            parts.push(SongPart {
                start: a + (count as f64) * loop_dur,
                cue_in: p.track_cue_in_beat + (b - p_start),
                duration: after_dur,
                effects: later,
            });
        } else if let Some(last) = parts.last_mut() {
            last.effects.extend(later);
        }
        song_edit::split_song(src, play_id(mix, placement_id)?, &parts)
    })
}

#[tauri::command]
fn set_placement_pitch_mode(
    state: State<'_, AppState>,
    placement_id: u64,
    pitch_mode: String,
) -> Result<ProjectSnapshot, String> {
    let pitch_str = if pitch_mode == "VinylWarp" || pitch_mode == "vinyl_warp" { "vinyl_warp" } else { "key_lock" };
    edit_script(&state, |src, mix| {
        song_edit::set_song_props(src, play_id(mix, placement_id)?, &[("pitch_mode", pitch_str.to_string())])
    })
}

/// Adds an effect keyframe at `beat` on `deck`, into the song there (see
/// `song_edit::add_effect_keyframe`). `path` is a deck parameter (`eq.low`) or `tempo`.
#[tauri::command]
fn add_effect_keyframe(
    state: State<'_, AppState>,
    deck: String,
    beat: f64,
    path: String,
    value: String,
    connected: Option<bool>,
) -> Result<ProjectSnapshot, String> {
    edit_script(&state, |src, mix| {
        song_edit::add_effect_keyframe_with_mode(
            src,
            mix,
            &deck,
            beat.max(0.0),
            &path,
            &value,
            connected.unwrap_or(true),
        )
    })
}

#[tauri::command]
fn clear_analysis_cache(state: State<'_, AppState>) -> Result<usize, String> {
    catch_command(|| {
        let cleared = {
            let eng = state.engine.relock();
            eng.clear_analysis_cache().map_err(|e| e.to_string())?
        };
        state.library.refresh_after_cache_clear();
        Ok(cleared)
    })
}

#[tauri::command]
fn get_library(state: State<'_, AppState>) -> Result<LibrarySnapshot, String> {
    catch_command(|| state.library.snapshot())
}

#[derive(Debug, Serialize)]
struct LibraryImported {
    snapshot: LibrarySnapshot,
    report: ImportReport,
}

#[derive(Debug, Serialize)]
struct LibraryOrganized {
    snapshot: LibrarySnapshot,
    /// The folder or crate made, if the change made one.
    id: Option<String>,
}

/// Imports files and folders into library folder `folder` (the top level when `None`).
#[tauri::command]
async fn import_library_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
    folder: Option<String>,
) -> Result<LibraryImported, String> {
    let lib = Arc::clone(&state.library);
    spawn_command(move || {
        let inputs: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        lib.import_paths(&inputs, folder.as_deref())
    })
    .await
}

/// Creates, renames, moves or deletes a library folder or crate, or files songs in them.
#[tauri::command]
fn library_organize(state: State<'_, AppState>, action: OrganizeAction) -> Result<LibraryOrganized, String> {
    catch_command(|| state.library.organize(action))
}

#[tauri::command]
fn remove_library_track(state: State<'_, AppState>, path: String) -> Result<LibrarySnapshot, String> {
    catch_command(|| state.library.remove_track(&path))
}

#[tauri::command]
async fn update_script_text(state: State<'_, AppState>, text: String, save: bool) -> Result<ProjectSnapshot, String> {
    let engine = Arc::clone(&state.engine);
    let cache_dir = state.library.cache_dir.clone();
    spawn_command(move || {
        let script_path = engine.relock().script_path().map(Path::to_path_buf);
        mix_engine::warm_analysis(&cache_dir, script_path.as_deref(), &text);
        let mut eng = engine.relock();
        let snap = eng.update_script_text(&text).map_err(|e| e.to_string())?;
        if save && let Some(p) = &snap.script_path {
            mix_types::write_replace(p, &text).map_err(|e| e.to_string())?;
        }
        Ok(snap)
    })
    .await
}

#[tauri::command]
fn apply_ast_patch(state: State<'_, AppState>, patch: AstPatchDto) -> Result<ProjectSnapshot, String> {
    catch_command(|| {
        let mut eng = state.engine.relock();
        eng.apply_ast_patch(patch.into()).map_err(|e| e.to_string())
    })
}

#[tauri::command]
fn get_waveform_peaks(
    state: State<'_, AppState>,
    track_id: String,
    start_sample: u64,
    end_sample: u64,
    buckets: usize,
) -> Result<Vec<PeakBucket>, String> {
    catch_command(|| {
        let eng = state.engine.relock();
        eng.get_waveform_peaks(&track_id, start_sample, end_sample, buckets).map_err(|e| e.to_string())
    })
}

#[tauri::command]
async fn play_range(
    state: State<'_, AppState>,
    start_sec: f64,
    end_sec: Option<f64>,
    loop_range: bool,
    loop_start_sec: Option<f64>,
    options: RenderOptionsDto,
) -> Result<(), String> {
    let engine = Arc::clone(&state.engine);
    let transport = Arc::clone(&state.transport);
    let transport_handle = Arc::clone(&state.transport_handle);
    let lifecycle = Arc::clone(&state.transport_lifecycle);
    let offset_lock = Arc::clone(&state.playback_offset_sec);

    spawn_command(move || {
        let live_engine = {
            let mut eng = engine.relock();
            eng.create_live_engine(start_sec, end_sec, loop_start_sec.filter(|_| loop_range), options.into())
                .map_err(|e| e.to_string())?
        };

        let _life = lifecycle.relock();
        let prev = {
            if let Some(h) = transport_handle.relock().take() {
                h.stop();
            }
            transport.relock().take()
        };
        if let Some(prev) = prev {
            std::thread::sleep(std::time::Duration::from_millis(6));
            drop(prev);
        }

        let tp = PreviewTransport::start_live(live_engine, loop_range).map_err(|e| e.to_string())?;
        let handle = tp.handle();
        // The transport's cursor counts from the loop start.
        let origin = loop_start_sec.filter(|_| loop_range).map_or(start_sec, |l| l.min(start_sec));
        *offset_lock.relock() = origin;
        *transport_handle.relock() = Some(handle);
        *transport.relock() = Some(tp);
        Ok(())
    })
    .await
}

#[tauri::command]
fn pause_playback(state: State<'_, AppState>, paused: bool) -> Result<(), String> {
    catch_command(|| {
        let handle = state.transport_handle.relock().clone();
        if let Some(h) = handle {
            h.set_paused(paused);
        }
        Ok(())
    })
}

/// Async so the UI thread never waits on the audio thread winding down.
#[tauri::command]
async fn stop_playback(state: State<'_, AppState>) -> Result<(), String> {
    let transport = Arc::clone(&state.transport);
    let transport_handle = Arc::clone(&state.transport_handle);
    let lifecycle = Arc::clone(&state.transport_lifecycle);
    let engine = Arc::clone(&state.engine);

    spawn_command(move || {
        let _life = lifecycle.relock();
        if let Some(h) = transport_handle.relock().take() {
            h.stop();
        }
        let prev = transport.relock().take();
        engine.relock().clear_playback_caches();
        if let Some(prev) = prev {
            std::thread::sleep(std::time::Duration::from_millis(7));
            drop(prev);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
fn beat_to_seconds(state: State<'_, AppState>, beat: f64) -> Result<BeatPositionDto, String> {
    catch_command(|| {
        let eng = state.engine.relock();
        let mix = eng.compiled().map_err(|e| e.to_string())?;
        Ok(BeatPositionDto { sec: mix.tempo_map.beat_to_seconds(beat), bpm: mix.tempo_map.bpm_at_beat(beat) })
    })
}

#[tauri::command]
fn get_cursor(state: State<'_, AppState>) -> Result<PlaybackCursorDto, String> {
    catch_command(|| {
        let handle = state.transport_handle.relock().clone();
        let offset = *state.playback_offset_sec.relock();
        let (sec, sample, is_playing, error) = if let Some(h) = handle.as_ref() {
            let smp = h.cursor_sample();
            let err = h
                .take_error()
                .or_else(|| (h.nan_samples() > 0).then(|| "DSP produced non-finite audio samples".to_string()));
            (offset + (smp as f64 / h.sample_rate().max(1) as f64), smp, h.is_playing(), err)
        } else {
            (offset, 0, false, None)
        };

        let (beat, bpm) = state
            .live_mix
            .read()
            .ok()
            .map(|g| {
                let b = g.1.tempo_map.seconds_to_beat(sec);
                (b, g.1.tempo_map.bpm_at_beat(b))
            })
            .unwrap_or((0.0, 124.0));

        Ok(PlaybackCursorDto { sample, sec, beat, bpm, is_playing, error })
    })
}

fn sanitize_export_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            _ => c,
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." { "mix_export".to_string() } else { cleaned }
}

fn resolve_export_base(
    setlist_dir: Option<&Path>,
    workspace_dir: &Path,
    script_path: Option<&Path>,
    safe_name: &str,
) -> Result<Option<PathBuf>, String> {
    if let Some(script_parent) =
        script_path.and_then(Path::parent).filter(|p| !p.as_os_str().is_empty() && !p.starts_with(workspace_dir))
    {
        return Ok(Some(
            mix_types::fsx::create_dir_within(script_parent, &["exports", safe_name]).map_err(|e| e.to_string())?,
        ));
    }
    if let Some(set_dir) = setlist_dir.filter(|p| !p.as_os_str().is_empty()) {
        return Ok(Some(
            mix_types::fsx::create_dir_within(set_dir, &["exports", safe_name]).map_err(|e| e.to_string())?,
        ));
    }
    Ok(None)
}

fn resolve_export_dir(
    app: &tauri::AppHandle,
    v2: &v2::V2State,
    script_path: Option<&Path>,
    safe_name: &str,
) -> Result<PathBuf, String> {
    if let Some(dir) =
        resolve_export_base(v2.current_setlist_dir().as_deref(), &v2.workspace_dir(), script_path, safe_name)?
    {
        return Ok(dir);
    }
    let user_base = app
        .path()
        .audio_dir()
        .or_else(|_| app.path().download_dir())
        .or_else(|_| app.path().home_dir())
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("DjMixScripter")
        .join("exports")
        .join(safe_name);
    std::fs::create_dir_all(&user_base).map_err(|e| e.to_string())?;
    Ok(user_base)
}

/// Renders the mix (or `[from_sec, to_sec)` of it) to a FLAC, plus a CUE sheet with `export_cue`.
///
/// Works from a copy of the mix taken under the engine lock, then renders on a blocking thread:
/// the window, playback and edits carry on meanwhile. Sends `render-progress` (0 to 1);
/// `cancel_export` stops it.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
async fn render_bundle(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    v2: State<'_, v2::V2State>,
    name: String,
    from_sec: Option<f64>,
    to_sec: Option<f64>,
    options: RenderOptionsDto,
    export_cue: bool,
) -> Result<String, String> {
    let (mix, stem_cache, script_path) = {
        let eng = state.engine.relock();
        let mix = eng.compiled().map_err(|e| e.to_string())?.clone();
        (mix, eng.stem_cache().clone(), eng.snapshot().ok().and_then(|s| s.script_path))
    };
    let safe_name = sanitize_export_name(&name);
    let dir = resolve_export_dir(&app, &v2, script_path.as_deref(), &safe_name)?;
    let opts: RenderOptions = options.into();
    let cancel = Arc::clone(&state.export_cancel);
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    spawn_command(move || {
        let flac_name = format!("{safe_name}.flac");
        let (start, end) = match (from_sec, to_sec) {
            (Some(s), Some(e)) => (s, Some(e)),
            _ => (0.0, None),
        };
        let mut last = -1.0;
        let mut progress = |f: f64| {
            if f - last >= 0.002 || f >= 1.0 {
                last = f;
                let _ = app.emit("render-progress", f);
            }
        };
        mix_engine::render_mix_to_flac(
            &mix,
            start,
            end,
            &opts,
            Some(&stem_cache),
            &dir.join(&flac_name),
            Some(&mut progress),
            Some(&cancel),
        )
        .map_err(|e| e.to_string())?;
        if export_cue {
            // The CUE sheet and the tracklists the export dialog offers.
            let cue_path = dir.join(format!("{safe_name}.cue"));
            let json_path = dir.join(format!("{safe_name} tracklist.json"));
            let txt_path = dir.join(format!("{safe_name} tracklist.txt"));
            mix_engine::metadata::export_metadata(&mix, &flac_name, Some(&cue_path), Some(&json_path), Some(&txt_path))
                .map_err(|e| e.to_string())?;
        }
        Ok(dir.display().to_string())
    })
    .await
}

/// Stops the export that is rendering, if any; it fails with "the export was cancelled".
#[tauri::command]
fn cancel_export(state: State<'_, AppState>) {
    state.export_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
}

use mix_engine::default_cache_dir;

/// Opens the engine and library in the usual folders. If they cannot be opened (a full disk, a
/// folder without permission), falls back to a temporary folder so the app still starts, and
/// returns a warning to show once the window is up.
fn open_engine_and_library() -> (EngineService, Arc<LibraryWorker>, Option<String>) {
    let cache_dir = default_cache_dir();
    let index_path = mix_engine::library_index_path(&mix_set::default_data_dir(), &cache_dir);
    let opened = EngineService::new(cache_dir.clone())
        .map_err(|e| e.to_string())
        .and_then(|engine| Ok((engine, LibraryWorker::new(cache_dir.clone(), index_path)?)));
    match opened {
        Ok((engine, library)) => (engine, library, None),
        Err(e) => {
            let temp = std::env::temp_dir().join("djmixscripter-fallback");
            let warning = format!(
                "DjMixScripter could not open its cache in {}: {e}\n\nIt is using a temporary \
                 folder instead, so analyses, stems and the library made in this session will \
                 not be kept.",
                cache_dir.display()
            );
            eprintln!("{warning}");
            let engine = EngineService::new(temp.clone()).unwrap_or_else(|e| {
                eprintln!("cannot start: the temporary cache in {} failed too: {e}", temp.display());
                std::process::exit(1)
            });
            let library =
                LibraryWorker::new(temp.clone(), temp.join("library").join("index.json")).unwrap_or_else(|e| {
                    eprintln!("cannot start: the temporary library in {} failed too: {e}", temp.display());
                    std::process::exit(1)
                });
            (engine, library, Some(warning))
        }
    }
}

fn main() {
    let (engine, library, startup_warning) = open_engine_and_library();
    let live_mix = engine.live_mix_handle();
    let engine_arc = Arc::new(Mutex::new(engine));
    library.attach_engine(Arc::clone(&engine_arc));
    let lib_for_setup = Arc::clone(&library);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            lib_for_setup
                .start(app.handle().clone())
                .map_err(|e| Box::new(std::io::Error::other(e)) as Box<dyn std::error::Error>)?;
            if let Some(warning) = startup_warning {
                use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
                app.dialog().message(warning).title("Cache unavailable").kind(MessageDialogKind::Warning).show(|_| {});
            }
            Ok(())
        })
        .manage(AppState {
            engine: engine_arc,
            live_mix,
            transport: Arc::new(Mutex::new(None)),
            transport_handle: Arc::new(Mutex::new(None)),
            transport_lifecycle: Arc::new(Mutex::new(())),
            playback_offset_sec: Arc::new(Mutex::new(0.0)),
            library,
            export_cancel: Arc::default(),
        })
        .manage(v2::V2State::new())
        .invoke_handler(tauri::generate_handler![
            cancel_export,
            v2::setlist_new,
            v2::song_art,
            v2::song_cover,
            v2::setlist_open,
            v2::setlist_import,
            v2::setlist_current,
            v2::setlist_edit,
            v2::setlist_undo,
            v2::setlist_redo,
            v2::setlist_preview,
            v2::transition_edit,
            v2::transition_save,
            v2::transition_cancel,
            v2::reveal_path,
            v2::setlist_export,
            v2::setlist_fold_renders,
            v2::transition_resize,
            v2::transition_set_default,
            v2::transition_rename,
            v2::transition_delete,
            open_project,
            new_project,
            open_last_project,
            set_deck_count,
            set_echo_time,
            set_fx_default,
            add_song_to_deck,
            get_library,
            import_library_paths,
            library_organize,
            remove_library_track,
            split_track_stems,
            split_placement_stems,
            extract_stems_to_decks,
            move_song_placement,
            move_song_placements,
            remove_song_placement,
            remove_song_placements,
            trim_song_placement,
            split_song_placement,
            combine_split_placements,
            bounce_placements,
            insert_song_after,
            copy_songs,
            paste_songs,
            replace_song,
            loop_song_region,
            set_placement_pitch_mode,
            add_effect_keyframe,
            set_track_bpm,
            reset_track_bpm,
            set_master_bpm,
            set_placement_target_bpm,
            set_tempo_mode,
            clear_analysis_cache,
            update_script_text,
            apply_ast_patch,
            get_waveform_peaks,
            play_range,
            pause_playback,
            stop_playback,
            beat_to_seconds,
            get_cursor,
            render_bundle,
        ])
        .run(tauri::generate_context!())
        .expect("error while running DjMixScripter GUI");
}

#[cfg(test)]
mod tests {
    use super::*;
    use mix_types::{AstOrigin, PitchMode, SyncMode};

    #[test]
    fn choosing_a_tempo_mode_removes_the_scripted_tempo_lines() {
        let src = "set { initial_bpm = 145 }\ntimeline {\n  ramp tempo from 145 at 32b to 142.5 at 120b curve s_curve\n  at 200b {\n    set tempo = 150 at 200b\n    ramp deck[A].fader from 100% at 200b to 0% at 210b\n  }\n}\n";
        let ast = mix_dsl::parse_script(src).unwrap();
        let mut out = src.to_string();
        apply_edits(
            &mut out,
            scripted_tempo_lines(src, &ast).into_iter().map(|(s, e)| (s, e, String::new())).collect(),
        );
        assert_eq!(
            out,
            "set { initial_bpm = 145 }\ntimeline {\n  at 200b {\n    ramp deck[A].fader from 100% at 200b to 0% at 210b\n  }\n}\n"
        );
        mix_dsl::parse_script(&out).unwrap();
    }

    #[test]
    fn helpers_find_placements_and_filter_song_effects() {
        let mut mix = CompiledMix::default();
        mix.placements.push(TrackPlacement {
            id: 10,
            track_id: "t1".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 32.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: Some(AstOrigin {
                node_id: 1,
                byte_start: 0,
                byte_end: 10,
                template_call_id: None,
                stmt_id: 42,
                song: None,
            }),
        });
        mix.placements.push(TrackPlacement {
            id: 11,
            track_id: "t2".into(),
            deck: "B".into(),
            set_start_beat: 32.0,
            track_cue_in_beat: 0.0,
            duration_beats: 32.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: Some(AstOrigin {
                node_id: 2,
                byte_start: 11,
                byte_end: 20,
                template_call_id: Some(7),
                stmt_id: 99,
                song: None,
            }),
        });

        assert_eq!(play_id(&mix, 10).unwrap(), 42);
        assert!(play_id(&mix, 11).is_err(), "template placement must require unrolling");
        assert!(find_placement(&mix, 999).is_err());

        let mut starts = HashMap::new();
        starts.insert(30, 8.0);
        starts.insert(10, 12.0);
        starts.insert(20, 16.0);
        starts.insert(5, 4.0);
        assert_eq!(effects_starting_in(&starts, 8.0, 16.0), vec![10, 30]);
    }

    #[test]
    fn adding_first_song_on_empty_decks_sets_master_initial_bpm() {
        let empty_src = "set {\n  tempo_mode = manual\n  initial_bpm = 128.0\n}\n\ntimeline {\n}\n";
        let empty_mix = mix_dsl::compile_script(&mix_dsl::parse_script(empty_src).unwrap(), &HashMap::new()).unwrap();

        let updated = build_add_song_script(
            empty_src,
            &empty_mix,
            "first_song",
            "first.flac",
            "A",
            None,
            140.5,
            0.5,
            48_000 * 60 + 24_000,
            48_000,
            None,
        )
        .unwrap();
        let compiled1 = mix_dsl::compile_script(&mix_dsl::parse_script(&updated).unwrap(), &HashMap::new()).unwrap();
        assert!(
            (compiled1.tempo_map.bpm_at_beat(0.0) - 140.5).abs() < 1e-3,
            "first song should default master initial_bpm to 140.5, got {}",
            compiled1.tempo_map.bpm_at_beat(0.0)
        );
        // Full file kept (60.5s * 140.5 / 60 = 141.67 -> 142b), with 1.1708b pre-downbeat intro:
        // first measure with room before bar 1 is mix beat 4.0 (clip starts at 4.0 - 1.1708 = 2.8292b).
        let p0 = &compiled1.placements[0];
        let downbeat_beats = 0.5 * 140.5 / 60.0;
        assert!((p0.duration_beats - 142.0).abs() < 1e-6);
        assert!((p0.track_cue_in_beat + downbeat_beats).abs() < 1e-3, "cue_in={}", p0.track_cue_in_beat);
        assert!(
            ((p0.set_start_beat - p0.track_cue_in_beat) - 4.0).abs() < 1e-3,
            "first downbeat should land at measure 2 (4.0b), start={} cue={}",
            p0.set_start_beat,
            p0.track_cue_in_beat
        );

        // Adding a song with a >4b pre-downbeat intro on empty Deck B advances its first measure to 8.0b
        let updated_long_intro = build_add_song_script(
            &updated,
            &compiled1,
            "long_intro",
            "long.flac",
            "B",
            None,
            120.0,
            2.6, // 5.2 beats before first bar downbeat -> measure 3 (8.0b)
            48_000 * 30,
            48_000,
            None,
        )
        .unwrap();
        let compiled_long =
            mix_dsl::compile_script(&mix_dsl::parse_script(&updated_long_intro).unwrap(), &HashMap::new()).unwrap();
        let pb = &compiled_long.placements[1];
        assert!((pb.track_cue_in_beat + 5.2).abs() < 1e-3);
        assert!((pb.set_start_beat - 2.8).abs() < 1e-3);
        assert!(((pb.set_start_beat - pb.track_cue_in_beat) - 8.0).abs() < 1e-3);

        // Adding a second song when decks are NOT empty keeps the existing master initial_bpm
        let updated2 = build_add_song_script(
            &updated,
            &compiled1,
            "second_song",
            "second.flac",
            "B",
            Some(0.0),
            122.0,
            0.0,
            48_000 * 60,
            48_000,
            Some("0bc3073e"),
        )
        .unwrap();
        assert!(updated2.contains("  hash = \"0bc3073e\"\n"), "{updated2}");
        let compiled2 = mix_dsl::compile_script(&mix_dsl::parse_script(&updated2).unwrap(), &HashMap::new()).unwrap();
        assert!((compiled2.tempo_map.bpm_at_beat(0.0) - 140.5).abs() < 1e-3);
    }

    #[test]
    fn catch_command_turns_panics_into_errors() {
        let ok: Result<i32, String> = catch_command(|| Ok(7));
        assert_eq!(ok.unwrap(), 7);
        let err: Result<i32, String> = catch_command(|| panic!("boom"));
        assert!(err.unwrap_err().contains("boom"));
    }

    #[test]
    fn ipc_contract_fixtures_deserialize_into_rust_dtos() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../ui/tests/fixtures/ipc/contract.json"))
                .expect("valid contract JSON");

        let patches = fixture["astPatches"].as_array().expect("astPatches array");
        assert_eq!(patches.len(), 9);
        for raw in patches {
            let dto: AstPatchDto = serde_json::from_value(raw.clone()).expect("AstPatchDto deserializes");
            let _patch: AstPatch = dto.into();
        }

        let edits = fixture["setlistEdits"].as_array().expect("setlistEdits array");
        assert_eq!(edits.len(), 8);
        for raw in edits {
            let _edit: v2::SetlistEdit = serde_json::from_value(raw.clone()).expect("SetlistEdit deserializes");
        }

        let actions = fixture["organizeActions"].as_array().expect("organizeActions array");
        assert_eq!(actions.len(), 10);
        for raw in actions {
            let _action: mix_engine::OrganizeAction =
                serde_json::from_value(raw.clone()).expect("OrganizeAction deserializes");
        }

        let _opts: RenderOptionsDto =
            serde_json::from_value(fixture["renderOptions"].clone()).expect("RenderOptionsDto deserializes");

        fn sorted_keys(v: &serde_json::Value) -> Vec<String> {
            let mut keys: Vec<String> = v.as_object().expect("JSON object").keys().cloned().collect();
            keys.sort();
            keys
        }
        fn fixture_keys(fixture: &serde_json::Value, name: &str) -> Vec<String> {
            fixture["setlistViewKeys"][name]
                .as_array()
                .expect("key list")
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect()
        }

        let view = v2::tests::sample_setlist_view_with_editing();
        assert_eq!(sorted_keys(&view), fixture_keys(&fixture, "root"));
        assert_eq!(sorted_keys(&view["songs"][0]), fixture_keys(&fixture, "song"));
        assert_eq!(sorted_keys(&view["joints"][0]), fixture_keys(&fixture, "joint"));
        assert_eq!(sorted_keys(&view["joints"][0]["transition"]), fixture_keys(&fixture, "transition"));
        assert_eq!(sorted_keys(&view["joints"][0]["variants"][0]), fixture_keys(&fixture, "transition"));
        assert_eq!(sorted_keys(&view["editing"]), fixture_keys(&fixture, "editing"));
    }

    #[test]
    fn resolve_export_base_prefers_setlist_dir_for_workspace_scripts() {
        let tmp = tempfile::Builder::new().prefix("djmix-export-base-").tempdir().unwrap();
        let data_ws = tmp.path().join("data").join("workspace");
        let set_dir = tmp.path().join("sets");
        let standalone_dir = tmp.path().join("standalone");
        std::fs::create_dir_all(&data_ws).unwrap();
        std::fs::create_dir_all(&set_dir).unwrap();
        std::fs::create_dir_all(&standalone_dir).unwrap();

        // Workspace scripts export beside the open setlist, never into app-data workspace/.
        let ws_script = data_ws.join("transition.mix");
        let got = resolve_export_base(Some(&set_dir), &data_ws, Some(&ws_script), "friday").unwrap();
        assert_eq!(got, Some(set_dir.join("exports").join("friday")));

        // Standalone scripts export beside themselves.
        let standalone_script = standalone_dir.join("club.mix");
        let got = resolve_export_base(Some(&set_dir), &data_ws, Some(&standalone_script), "club").unwrap();
        assert_eq!(got, Some(standalone_dir.join("exports").join("club")));

        // Workspace script with no open setlist falls back to the OS user exports dir (`None`).
        let got = resolve_export_base(None, &data_ws, Some(&ws_script), "scratch").unwrap();
        assert_eq!(got, None);
    }
}
