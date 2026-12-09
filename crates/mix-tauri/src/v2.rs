//! Thin Tauri command wrappers delegating setlist, transition-editor, and bundle workflows to
//! `mix_app`.

use std::path::{Path, PathBuf};

pub use mix_app::setlist::{SetlistEdit, SetlistView, V2State};
use mix_app::{
    BundleExported, BundleImported, export_bundle_impl, import_bundle_impl,
    setlist::{
        AppAccess, ChainEdit, Playing, RendersFolded, SetlistExported, SetlistImported, TransitionSaved,
        chain_edit_impl, chain_new_impl, setlist_current_impl, setlist_edit_impl, setlist_export_impl,
        setlist_fold_renders_impl, setlist_import_impl, setlist_new_impl, setlist_open_impl, setlist_preview_impl,
        setlist_redo_impl, setlist_undo_impl, track_edit_impl, track_save_impl, transition_cancel_impl,
        transition_delete_impl, transition_edit_impl, transition_rename_impl, transition_resize_impl,
        transition_save_impl, transition_set_default_impl,
    },
};
use mix_library::LibraryEntry;
use mix_types::Relock;
use tauri::State;

use crate::AppState;

impl AppAccess for AppState {
    fn entries(&self) -> Result<Vec<LibraryEntry>, String> {
        Ok(self.library.snapshot()?.tracks)
    }
    fn cache_dir(&self) -> PathBuf {
        self.library.cache_dir().clone()
    }
    fn playing(&self) -> Option<Playing> {
        let sec = {
            let handle = self.transport_handle.relock().clone();
            let h = handle.filter(|h| h.is_playing() || h.is_paused())?;
            let offset = *self.playback_offset_sec.relock();
            offset + h.cursor_sample() as f64 / h.sample_rate().max(1) as f64
        };
        let eng = self.engine.relock();
        let script = eng.script_path()?.to_path_buf();
        let generation = eng.generation();
        let tempo = &eng.compiled().ok()?.tempo_map;
        let beat = tempo.seconds_to_beat(sec);
        Some(Playing { script, generation, beat, bpm: tempo.bpm_at_beat(beat) })
    }
    fn publish(&self, expected: &Playing, script: &str) -> Result<(), String> {
        let snap = {
            let mut eng = self.engine.relock();
            eng.commit_script_if(&expected.script, expected.generation, script).map_err(|e| e.to_string())?
        };
        self.emit_project(&snap);
        Ok(())
    }
    fn import_songs(&self, paths: &[PathBuf], folder: Option<&str>) -> Result<(), String> {
        self.library.import_paths(paths, folder).map(|_| ())
    }
}

/// Runs a command's blocking work (reading and writing files, analysing songs, rendering) without
/// stalling the async runtime: the worker hands its other tasks to other threads first.
fn blocking<R>(work: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    let started = std::time::Instant::now();
    let res = tokio::task::block_in_place(|| crate::catch_command(work));
    let elapsed_ms = started.elapsed().as_millis();
    if elapsed_ms >= 300 {
        crate::diag::perf("backend.slow", elapsed_ms, &format!("ok={}", res.is_ok()));
    }
    res
}

#[tauri::command]
pub fn setlist_new(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    path: String,
    name: String,
) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_new_impl(&v2, &*app, path, name))
}

/// Imports a v1 mix as a new setlist at `setlist_path`, saving its transitions to the library.
#[tauri::command]
pub async fn setlist_import(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    mix_path: String,
    setlist_path: String,
) -> Result<SetlistImported, String> {
    blocking(|| setlist_import_impl(&v2, &*app, mix_path, setlist_path))
}

#[tauri::command]
pub fn setlist_open(v2: State<'_, V2State>, app: State<'_, AppState>, path: String) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_open_impl(&v2, &*app, path))
}

/// The open setlist, else the last one opened (if it still exists).
#[tauri::command]
pub fn setlist_current(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<Option<SetlistView>, String> {
    crate::catch_command(|| setlist_current_impl(&v2, &*app))
}

#[tauri::command]
pub async fn setlist_edit(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    edit: SetlistEdit,
) -> Result<SetlistView, String> {
    blocking(|| setlist_edit_impl(&v2, &*app, edit))
}

#[tauri::command]
pub async fn chain_new(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    path: String,
    name: String,
    set_paths: Vec<String>,
) -> Result<SetlistView, String> {
    blocking(|| chain_new_impl(&v2, &*app, path, name, set_paths))
}

#[tauri::command]
pub async fn chain_edit(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    edit: ChainEdit,
) -> Result<SetlistView, String> {
    blocking(|| chain_edit_impl(&v2, &*app, edit))
}

/// Turns the setlist's rendered songs (files made with Combine into file, which an imported
/// mix lists as songs) into clips of the transition around them: the songs either side are
/// joined by a new saved transition that plays the renders, and everything else stays as it
/// sounds now. One undo step.
#[tauri::command]
pub async fn setlist_fold_renders(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<RendersFolded, String> {
    blocking(|| setlist_fold_renders_impl(&v2, &*app))
}

/// Renders the open setlist, as it plays now, to `<setlist folder>/exports/<name>/<name>.flac`
/// (24-bit), with a CUE sheet and a tracklist when `cue_sheet` is set. Rendering uses an engine
/// of its own, so playback carries on meanwhile. Progress goes to the `setlist-export-progress`
/// event (0 to 1). `first_song` and `last_song` (setlist indexes, inclusive) export only those
/// songs, as a set of their own.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn setlist_export(
    handle: tauri::AppHandle,
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    name: String,
    cue_sheet: bool,
    format: Option<String>,
    first_song: Option<usize>,
    last_song: Option<usize>,
) -> Result<SetlistExported, String> {
    use tauri::Emitter;
    let export_fmt =
        mix_analysis::ExportFormat::parse(format.as_deref().unwrap_or("flac")).map_err(|e| e.to_string())?;
    let mut last = -1.0;
    let mut progress = |f: f64| {
        if f - last >= 0.002 || f >= 1.0 {
            last = f;
            let _ = handle.emit("setlist-export-progress", f);
        }
    };
    app.export_cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    let started = std::time::Instant::now();
    let songs = first_song.zip(last_song);
    let res = blocking(|| {
        setlist_export_impl(&v2, &*app, name, export_fmt, cue_sheet, songs, &mut progress, &app.export_cancel)
    });
    crate::diag::perf(
        "setlist.export",
        started.elapsed().as_millis(),
        &format!("format={} cue={cue_sheet} ok={}", export_fmt.extension(), res.is_ok()),
    );
    res
}

/// Packages the open setlist and everything it needs (saved transitions & variants, extra clips,
/// beat-grid overrides, and optionally song FLACs and cached stems) into a portable archive.
#[tauri::command]
pub async fn setlist_export_bundle(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    dest_path: String,
    include_songs: bool,
    include_stems: bool,
) -> Result<BundleExported, String> {
    let started = std::time::Instant::now();
    let res = blocking(|| export_bundle_impl(&v2, &*app, dest_path, include_songs, include_stems));
    crate::diag::perf(
        "bundle.export",
        started.elapsed().as_millis(),
        &format!("include_songs={include_songs} include_stems={include_stems} ok={}", res.is_ok()),
    );
    res
}

/// Unpacks a portable `.djmix.zip` setlist bundle into `dest_dir`, restores transitions, extra
/// clips, grid overrides, and optional stems, adds songs to the library, and opens the setlist.
#[tauri::command]
pub async fn setlist_import_bundle(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    bundle_path: String,
    dest_dir: String,
) -> Result<BundleImported, String> {
    let started = std::time::Instant::now();
    let res = blocking(|| import_bundle_impl(&v2, &*app, bundle_path, dest_dir));
    crate::diag::perf("bundle.import", started.elapsed().as_millis(), &format!("ok={}", res.is_ok()));
    res
}

/// Shows a file or folder in the system's file manager, reaping the spawned helper so no zombie stays.
#[tauri::command]
pub fn reveal_path(path: String) -> Result<(), String> {
    crate::catch_command(|| {
        let p = Path::new(&path);
        if !p.exists() {
            return Err(format!("{path} no longer exists"));
        }
        #[cfg(target_os = "macos")]
        {
            let mut child = std::process::Command::new("open")
                .arg("-R")
                .arg(p)
                .spawn()
                .map_err(|e| format!("couldn't open Finder: {e}"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            // Needed: the Linux block follows, compiled out here.
            #[allow(clippy::needless_return)]
            return Ok(());
        }
        #[cfg(not(target_os = "macos"))]
        {
            let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) }.to_path_buf();
            let abs = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
            let file_uri = format!("file://{}", abs.to_string_lossy().replace('%', "%25").replace(' ', "%20"));
            if let Ok(mut child) = std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--dest=org.freedesktop.FileManager1",
                    "--type=method_call",
                    "--print-reply=literal",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{file_uri}"),
                    "string:",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                std::thread::spawn(move || {
                    let ok = child.wait().map(|s| s.success()).unwrap_or(false);
                    if !ok && let Ok(mut x) = std::process::Command::new("xdg-open").arg(&dir).spawn() {
                        let _ = x.wait();
                    }
                });
                return Ok(());
            }
            let mut child = std::process::Command::new("xdg-open")
                .arg(&dir)
                .spawn()
                .map_err(|e| format!("couldn't open the file manager: {e}"))?;
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }
    })
}

/// Opens an `https://` URL in the system's default browser.
#[tauri::command]
pub fn open_external_url(url: String) -> Result<(), String> {
    crate::catch_command(|| {
        if !url.starts_with("https://") {
            return Err("only https:// URLs can be opened externally".into());
        }
        #[cfg(target_os = "macos")]
        let cmd = "open";
        #[cfg(not(target_os = "macos"))]
        let cmd = "xdg-open";

        let mut child =
            std::process::Command::new(cmd).arg(&url).spawn().map_err(|e| format!("couldn't open browser: {e}"))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    })
}

#[tauri::command]
pub fn setlist_undo(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_undo_impl(&v2, &*app))
}

#[tauri::command]
pub fn setlist_redo(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_redo_impl(&v2, &*app))
}

/// Writes the setlist's generated mix and returns its path, for the timeline to open and play.
#[tauri::command]
pub fn setlist_preview(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<String, String> {
    crate::catch_command(|| setlist_preview_impl(&v2, &*app))
}

struct ArtGate {
    state: std::sync::Mutex<usize>,
    cv: std::sync::Condvar,
}

impl ArtGate {
    const fn new() -> Self {
        Self { state: std::sync::Mutex::new(2), cv: std::sync::Condvar::new() }
    }

    fn acquire(&self) -> ArtPermit<'_> {
        let mut avail = self.state.relock();
        while *avail == 0 {
            avail = match self.cv.wait(avail) {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
        }
        *avail -= 1;
        ArtPermit(self)
    }
}

struct ArtPermit<'a>(&'a ArtGate);

impl Drop for ArtPermit<'_> {
    fn drop(&mut self) {
        let mut avail = self.0.state.relock();
        *avail += 1;
        self.0.cv.notify_one();
    }
}

static ART_GATE: ArtGate = ArtGate::new();

/// A song's album art as a small JPEG `data:` URL, or `None` when it has none. `hash` is the
/// song's fingerprint and `path` its file. Made once, then read from the analysis cache.
#[tauri::command]
pub async fn song_art(app: State<'_, AppState>, hash: String, path: String) -> Result<Option<String>, String> {
    let cache = app.cache_dir();
    crate::spawn_command(move || {
        let _permit = ART_GATE.acquire();
        mix_library::song_thumbnail_url(&cache, &hash, Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
}

/// The song's art at cover size (the Now Playing card), as a `data:` URL; `None` when it has none.
#[tauri::command]
pub async fn song_cover(app: State<'_, AppState>, hash: String, path: String) -> Result<Option<String>, String> {
    let cache = app.cache_dir();
    crate::spawn_command(move || {
        let _permit = ART_GATE.acquire();
        mix_library::song_cover_url(&cache, &hash, Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
}

/// Opens transition `joint` (0 = first song into the second) in a working mix and returns its
/// path, for the timeline to open.
#[tauri::command]
pub async fn transition_edit(v2: State<'_, V2State>, app: State<'_, AppState>, joint: usize) -> Result<String, String> {
    blocking(|| transition_edit_impl(&v2, &*app, joint))
}

/// Saves the transition open in the editor. `variant_name` saves it as a new variant of its
/// pair instead of over the one it was opened from, and picks the new variant at the joint.
#[tauri::command]
pub async fn transition_save(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    variant_name: Option<String>,
) -> Result<TransitionSaved, String> {
    blocking(|| transition_save_impl(&v2, &*app, variant_name))
}

/// Opens the track of song `uid`, with the transitions either side of it, in a working mix and
/// returns its path, for the timeline to open.
#[tauri::command]
pub async fn track_edit(v2: State<'_, V2State>, app: State<'_, AppState>, uid: u64) -> Result<String, String> {
    blocking(|| track_edit_impl(&v2, &*app, uid))
}

/// Saves the track open in the editor into its setlist (and the transitions either side, when
/// they changed).
#[tauri::command]
pub async fn track_save(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<TransitionSaved, String> {
    blocking(|| track_save_impl(&v2, &*app))
}

/// The transition editor's working mix `script` with the transition made `length` beats long:
/// its end moves (`keep_end` false) or its start (`keep_end` true), and its effects stretch to
/// fit. Returns the new script for the timeline to load, so the change can be undone there.
#[tauri::command]
pub async fn transition_resize(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    script: String,
    length: f64,
    keep_end: bool,
) -> Result<String, String> {
    blocking(|| transition_resize_impl(&v2, &*app, &script, length, keep_end))
}

/// Returns current diagnostic log counts, log file path, and recent timestamped lines.
#[tauri::command]
pub fn diag_summary() -> Result<crate::diag::DiagSummary, String> {
    crate::catch_command(|| Ok(crate::diag::summary()))
}

/// Writes the single timestamped diagnostic `.log` file to `dest_path` for sending to developers.
#[tauri::command]
pub async fn diag_export_log(app: State<'_, AppState>, dest_path: String) -> Result<String, String> {
    let stats = app.library.snapshot().ok().map(|s| (s.total, s.ready, s.failed));
    blocking(|| crate::diag::export_log(&dest_path, stats))
}

/// Appends a UI error or performance metric to the single timestamped diagnostic log.
#[tauri::command]
pub fn diag_log_event(level: String, category: String, message: String) -> Result<(), String> {
    crate::diag::record(&level, &category, &message);
    Ok(())
}

/// Writes a standalone tester feedback file (separate from diagnostic logs) to `dest_path`.
#[tauri::command]
pub async fn feedback_save(
    dest_path: String,
    category: String,
    title: String,
    details: String,
    context: String,
) -> Result<String, String> {
    blocking(|| crate::diag::save_feedback(&dest_path, &category, &title, &details, &context))
}

#[tauri::command]
pub fn transition_cancel(v2: State<'_, V2State>) -> Result<(), String> {
    crate::catch_command(|| transition_cancel_impl(&v2))
}

#[tauri::command]
pub fn transition_set_default(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    id: String,
) -> Result<SetlistView, String> {
    crate::catch_command(|| transition_set_default_impl(&v2, &*app, id))
}

#[tauri::command]
pub fn transition_rename(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<SetlistView, String> {
    crate::catch_command(|| transition_rename_impl(&v2, &*app, id, name))
}

/// Deletes a saved transition from the library (every setlist that used it falls back).
#[tauri::command]
pub fn transition_delete(v2: State<'_, V2State>, app: State<'_, AppState>, id: String) -> Result<SetlistView, String> {
    crate::catch_command(|| transition_delete_impl(&v2, &*app, id))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct FakeLibrary {
        entries: Vec<LibraryEntry>,
        cache: PathBuf,
    }

    impl AppAccess for FakeLibrary {
        fn entries(&self) -> Result<Vec<LibraryEntry>, String> {
            Ok(self.entries.clone())
        }
        fn cache_dir(&self) -> PathBuf {
            self.cache.clone()
        }
    }

    pub(crate) fn sample_setlist_view_with_editing() -> serde_json::Value {
        let tmp = tempfile::Builder::new().prefix("djmix-v2-contract-view-").tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("music")).unwrap();
        let entries = ["aa", "bb", "cc"]
            .iter()
            .map(|h| {
                let path = dir.join("music").join(format!("{h}.flac"));
                std::fs::write(&path, h).unwrap();
                serde_json::from_value(serde_json::json!({
                    "path": path.to_string_lossy(), "title": format!("Song {h}"), "artist": null,
                    "duration_sec": 128.0, "bpm": 120.0, "first_downbeat_sec": 0.0, "key": null,
                    "integrated_lufs": -14.0, "status": "Ready", "error": null, "added_at_ms": 0,
                    "content_hash": h,
                }))
                .unwrap()
            })
            .collect();
        let set = "setlist \"t\" { }\nsong \"aa.flac\" { uid = 1 hash = \"aa\" }\nsong \"bb.flac\" { uid = 2 hash = \"bb\" }\nsong \"cc.flac\" { uid = 3 hash = \"cc\" }\n";
        let path = dir.join("t.set");
        std::fs::write(&path, set).unwrap();
        let v2 = V2State::with_dir(dir.join("data"));
        let lib = FakeLibrary { entries, cache: dir.join("cache") };
        let path_str = path.to_string_lossy().into_owned();
        setlist_open_impl(&v2, &lib, path_str.clone()).unwrap();
        transition_edit_impl(&v2, &lib, 0).unwrap();
        transition_save_impl(&v2, &lib, Some("Alt".into())).unwrap();
        transition_edit_impl(&v2, &lib, 0).unwrap();
        let view = setlist_open_impl(&v2, &lib, path_str).unwrap();
        serde_json::to_value(view).unwrap()
    }
}
