//! v2 commands: setlists, saved transitions and the transition editor.
//!
//! A setlist is a `.set` file the user keeps anywhere; transitions and song grids live in the
//! library data folder. Playing a setlist loads its generated v1 mix into the engine. Editing a
//! transition opens a two-song working mix in the timeline (see `mix_set::transition_workspace`)
//! and reads it back on save.
//!
//! While a setlist's mix plays, every change that alters its audio is checked against the
//! playhead first (`mix_set::check_live_edit`: what has started, and the next song, stay put)
//! and then handed to the playing engine, which carries on with the new mix.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mix_types::Relock;

use mix_engine::LibrarySongs;
use mix_set::{
    ClipFiles, CompiledSet, FoundSong, GridOverrides, JointChoice, JointKind, Keep, ResizeRoom, SetError, Setlist,
    SongSource, Transition, TransitionStore, WithGrids, check_live_edit, compile_setlist, default_data_dir, import_mix,
    is_rendered, read_workspace, resize_workspace, transition_workspace_with,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;

/// A mix playing (or paused) in the engine.
#[derive(Debug, Clone)]
pub struct Playing {
    /// The script file the engine has loaded.
    pub script: PathBuf,
    /// The engine document revision observed when `Playing` was read (for CAS publish).
    pub generation: u64,
    /// The playhead, in mix beats, and the tempo there.
    pub beat: f64,
    pub bpm: f64,
}

/// What the v2 commands need from the app: the library's songs and the analysis cache folder,
/// and the engine for a setlist that plays while it is edited.
pub trait AppAccess {
    fn entries(&self) -> Result<Vec<mix_engine::LibraryEntry>, String>;
    fn cache_dir(&self) -> PathBuf;
    /// What is playing or paused, if anything.
    fn playing(&self) -> Option<Playing> {
        None
    }
    /// Gives the engine `script` only if the engine still holds `expected` (CAS publish).
    fn publish(&self, _expected: &Playing, _script: &str) -> Result<(), String> {
        Err("there is no engine".into())
    }
    /// Registers imported song files into the library (under `folder` if given).
    fn import_songs(&self, _paths: &[PathBuf], _folder: Option<&str>) -> Result<(), String> {
        Ok(())
    }
}

impl AppAccess for AppState {
    fn entries(&self) -> Result<Vec<mix_engine::LibraryEntry>, String> {
        Ok(self.library.snapshot()?.tracks)
    }
    fn cache_dir(&self) -> PathBuf {
        self.library.cache_dir.clone()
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
        self.library.emit_project(&snap);
        Ok(())
    }
    fn import_songs(&self, paths: &[PathBuf], folder: Option<&str>) -> Result<(), String> {
        self.library.import_paths(paths, folder).map(|_| ())
    }
}

/// The open setlist and what is being edited.
pub struct V2State {
    data_dir: PathBuf,
    session: Mutex<Session>,
    /// Held by every change to a setlist or the transitions, from reading the files to writing
    /// them back, so two changes at once can't read the same file and lose one of the edits.
    edits: Mutex<()>,
}

#[derive(Default)]
struct Session {
    path: Option<PathBuf>,
    /// Earlier and undone setlist texts.
    undo: Vec<String>,
    redo: Vec<String>,
    editing: Option<Editing>,
}

/// A transition open in the editor.
#[derive(Clone)]
struct Editing {
    setlist: PathBuf,
    from_uid: u64,
    to_uid: u64,
    kind: JointKind,
    original: Transition,
    workspace: PathBuf,
}

impl V2State {
    pub fn new() -> Self {
        Self::with_dir(default_data_dir())
    }

    pub fn with_dir(data_dir: PathBuf) -> Self {
        V2State { data_dir, session: Mutex::new(Session::default()), edits: Mutex::new(()) }
    }

    /// One change at a time (see `edits`). A panic in an earlier change leaves nothing half
    /// done here, so a poisoned lock is taken as it is.
    pub(crate) fn one_change(&self) -> std::sync::MutexGuard<'_, ()> {
        self.edits.relock()
    }

    fn last_setlist_file(&self) -> PathBuf {
        self.data_dir.join("last_setlist.txt")
    }

    pub(crate) fn transitions_dir(&self) -> PathBuf {
        self.data_dir.join("transitions")
    }

    pub(crate) fn store(&self) -> Result<TransitionStore, String> {
        TransitionStore::open(self.transitions_dir()).map_err(|e| e.to_string())
    }

    pub(crate) fn grids(&self) -> Result<GridOverrides, String> {
        GridOverrides::open(self.data_dir.join("song_grids.txt")).map_err(|e| e.to_string())
    }

    pub(crate) fn workspace_dir(&self) -> PathBuf {
        self.data_dir.join("workspace")
    }

    pub(crate) fn current_setlist_dir(&self) -> Option<PathBuf> {
        self.session.relock().path.as_deref().and_then(Path::parent).map(Path::to_path_buf)
    }

    /// Classifies `path` as a transition workspace, a setlist preview mix, or a standalone timeline.
    pub(crate) fn doc_kind_for(&self, path: &Path) -> mix_engine::DocKind {
        let session = self.session.relock();
        if session.editing.as_ref().is_some_and(|e| e.workspace == path) {
            return mix_engine::DocKind::TransitionWorkspace;
        }
        if session.path.as_deref().is_some_and(|s| preview_path(self, s) == path) {
            return mix_engine::DocKind::SetPreview;
        }
        mix_engine::DocKind::Timeline
    }
}

// ---------------------------------------------------------------------------------------------
// What the UI sees

#[derive(Debug, Serialize)]
pub struct SetlistView {
    path: String,
    name: String,
    master_bpm: Option<f64>,
    total_beats: f64,
    total_sec: f64,
    songs: Vec<SongView>,
    joints: Vec<JointView>,
    warnings: Vec<String>,
    /// Why the setlist cannot play (a song missing from the library, say).
    error: Option<String>,
    can_undo: bool,
    can_redo: bool,
    /// The transition open in the editor, if any.
    editing: Option<EditingView>,
    /// Live-edit lock/guard thresholds shared with the frontend timeline overlays.
    live_rules: LiveRulesView,
}

#[derive(Debug, Serialize)]
struct LiveRulesView {
    lock_min_beats: f64,
    lock_min_sec: f64,
    started_guard_beats: f64,
}

impl LiveRulesView {
    fn current() -> Self {
        Self {
            lock_min_beats: mix_set::LOCK_MIN_BEATS,
            lock_min_sec: mix_set::LOCK_MIN_SEC,
            started_guard_beats: mix_set::STARTED_GUARD_BEATS,
        }
    }
}

#[derive(Debug, Serialize)]
struct SongView {
    uid: u64,
    hash: String,
    file: String,
    /// Where the file is, when the library knows it.
    path: Option<String>,
    title: String,
    artist: Option<String>,
    found: bool,
    /// Made with Combine into file: belongs in a transition as a clip (see `setlist_fold_renders`).
    rendered: bool,
    /// The song's own tempo (its grid), and the tempo its body plays at.
    bpm: Option<f64>,
    body_bpm: Option<f64>,
    /// Set by the setlist (otherwise the master tempo or the song's own).
    bpm_override: Option<f64>,
    deck: String,
    start_beat: f64,
    start_sec: f64,
    duration_beats: f64,
    duration_sec: f64,
}

#[derive(Debug, Serialize)]
struct JointView {
    from_uid: u64,
    to_uid: u64,
    /// `saved`, `auto` or `fallback` (a saved one that does not fit, replaced by auto).
    kind: &'static str,
    /// What the setlist asks for: `resolve` (the pair's default), `auto`, or `pinned`.
    choice: &'static str,
    pinned_id: Option<String>,
    transition: TransitionSummary,
    at_beat: f64,
    at_sec: f64,
    variants: Vec<TransitionSummary>,
}

#[derive(Debug, Clone, Serialize)]
struct TransitionSummary {
    id: String,
    name: String,
    length: f64,
    exit: f64,
    entry: f64,
    is_default: bool,
    revision: u32,
    effects: usize,
    /// Extra audio clips.
    clips: usize,
}

impl TransitionSummary {
    fn of(t: &Transition) -> Self {
        TransitionSummary {
            id: t.id.clone(),
            name: t.name.clone(),
            length: t.length,
            exit: t.exit,
            entry: t.entry,
            is_default: t.is_default,
            revision: t.revision,
            effects: t.from_effects.len() + t.to_effects.len() + t.stems.iter().map(|l| l.effects.len()).sum::<usize>(),
            clips: t.clips.len(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct EditingView {
    setlist: String,
    from_uid: u64,
    to_uid: u64,
    /// `saved`, `auto` or `fallback`: what the joint held when opened.
    kind: &'static str,
    name: String,
    id: String,
    workspace: String,
}

fn kind_str(kind: JointKind) -> &'static str {
    match kind {
        JointKind::Saved => "saved",
        JointKind::Auto => "auto",
        JointKind::Fallback => "fallback",
    }
}

impl Editing {
    fn view(&self) -> EditingView {
        EditingView {
            setlist: self.setlist.to_string_lossy().into_owned(),
            from_uid: self.from_uid,
            to_uid: self.to_uid,
            kind: kind_str(self.kind),
            name: self.original.name.clone(),
            id: self.original.id.clone(),
            workspace: self.workspace.to_string_lossy().into_owned(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TransitionSaved {
    view: SetlistView,
    /// What could not be kept, in words.
    notes: Vec<String>,
}

// ---------------------------------------------------------------------------------------------
// Loading and compiling

pub(crate) struct Library {
    pub(crate) songs: LibrarySongs,
    /// Title and artist by fingerprint.
    names: HashMap<String, (String, Option<String>)>,
}

fn library(app: &dyn AppAccess) -> Result<Library, String> {
    let tracks = app.entries()?;
    let names =
        tracks.iter().filter_map(|e| Some((e.content_hash.clone()?, (e.title.clone(), e.artist.clone())))).collect();
    let songs = LibrarySongs::from_entries(tracks).with_cache_dir(&app.cache_dir());
    Ok(Library { songs, names })
}

fn read_setlist(path: &Path) -> Result<Setlist, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Setlist::parse(&src).map_err(|e| format!("{}: {e}", path.display()))
}

fn write_setlist(path: &Path, set: &Setlist) -> Result<(), String> {
    mix_types::write_replace(path, set.to_text()).map_err(|e| e.to_string())
}

/// Everything a view or an edit needs, loaded fresh.
pub(crate) struct Loaded {
    pub(crate) set: Setlist,
    pub(crate) store: TransitionStore,
    pub(crate) grids: GridOverrides,
    lib: Library,
}

impl Loaded {
    pub(crate) fn open(v2: &V2State, app: &dyn AppAccess, path: &Path) -> Result<Self, String> {
        Ok(Loaded { set: read_setlist(path)?, store: v2.store()?, grids: v2.grids()?, lib: library(app)? })
    }

    pub(crate) fn songs(&self) -> WithGrids<'_> {
        WithGrids { songs: &self.lib.songs, grids: &self.grids }
    }

    fn compile(&self) -> Result<CompiledSet, SetError> {
        compile_setlist(&self.set, &self.store, &self.songs())
    }
}

fn build_view(v2: &V2State, loaded: &Loaded, path: &Path) -> Result<SetlistView, String> {
    let session = v2.session.relock();
    let compiled = loaded.compile();
    let (compiled, error) = match compiled {
        Ok(c) => (Some(c), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let tempo = compiled.as_ref().map(|c| &c.mix.tempo_map);
    let secs = |beat: f64| tempo.map_or(0.0, |t| t.beat_to_seconds(beat.max(0.0)));
    let songs_src = loaded.songs();
    let songs =
        loaded
            .set
            .entries
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let info = songs_src.song(&e.hash);
                let pos = compiled.as_ref().and_then(|c| c.positions.get(i));
                let (title, artist) =
                    loaded.lib.names.get(&e.hash).cloned().unwrap_or_else(|| {
                        (e.file.rsplit_once('.').map_or(e.file.as_str(), |(s, _)| s).to_string(), None)
                    });
                let start = pos.map_or(0.0, |p| p.start_beat);
                let dur = pos.map_or(0.0, |p| p.duration_beats);
                SongView {
                    uid: e.uid,
                    hash: e.hash.clone(),
                    file: e.file.clone(),
                    path: info.as_ref().map(|i| i.path.to_string_lossy().into_owned()),
                    title,
                    artist,
                    found: info.is_some(),
                    rendered: info.as_ref().is_some_and(|i| is_rendered(&i.path.to_string_lossy())),
                    bpm: info.map(|i| i.bpm),
                    body_bpm: pos.map(|p| p.bpm),
                    bpm_override: e.bpm,
                    deck: pos.map_or_else(String::new, |p| p.deck.clone()),
                    start_beat: start,
                    start_sec: secs(start),
                    duration_beats: dur,
                    duration_sec: secs(start + dur) - secs(start),
                }
            })
            .collect();
    let joints = compiled.as_ref().map_or_else(Vec::new, |c| {
        c.joints
            .iter()
            .enumerate()
            .map(|(i, j)| {
                let entry = &loaded.set.entries[i];
                let (choice, pinned_id) = match &entry.out {
                    JointChoice::Resolve => ("resolve", None),
                    JointChoice::Auto => ("auto", None),
                    JointChoice::Transition(id) => ("pinned", Some(id.clone())),
                };
                let next = &loaded.set.entries[i + 1];
                JointView {
                    from_uid: j.from_uid,
                    to_uid: j.to_uid,
                    kind: kind_str(j.kind),
                    choice,
                    pinned_id,
                    transition: TransitionSummary::of(&j.transition),
                    at_beat: j.at_beat,
                    at_sec: secs(j.at_beat),
                    variants: loaded
                        .store
                        .variants(&entry.hash, &next.hash)
                        .into_iter()
                        .map(TransitionSummary::of)
                        .collect(),
                }
            })
            .collect()
    });
    let total_beats = compiled.as_ref().map_or(0.0, |c| c.total_beats);
    let mut warnings = compiled.as_ref().map_or_else(Vec::new, |c| c.warnings.clone());
    warnings.extend(loaded.store.problems.iter().map(|(p, m)| format!("transition file {}: {m}", p.display())));
    Ok(SetlistView {
        path: path.to_string_lossy().into_owned(),
        name: loaded.set.name.clone(),
        master_bpm: loaded.set.master_bpm,
        total_beats,
        total_sec: secs(total_beats),
        songs,
        joints,
        warnings,
        error,
        can_undo: !session.undo.is_empty(),
        can_redo: !session.redo.is_empty(),
        // Only this setlist's: a transition being edited in another setlist stays out of its view.
        editing: session.editing.as_ref().filter(|e| e.setlist == path).map(Editing::view),
        live_rules: LiveRulesView::current(),
    })
}

/// Where the setlist at `path` has its generated mix written, to play.
fn preview_path(v2: &V2State, path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "setlist".into());
    v2.workspace_dir().join(format!("{stem} (setlist).mix"))
}

/// The setlist at `path` as it plays now: the playhead and what it was compiled to.
struct Live {
    playing: Playing,
    set: Setlist,
    compiled: CompiledSet,
}

/// `Some` while the setlist at `path` (loaded as `loaded`) is playing or paused.
fn live_before(v2: &V2State, app: &dyn AppAccess, path: &Path, loaded: &Loaded) -> Option<Live> {
    let playing = app.playing().filter(|p| p.script == preview_path(v2, path))?;
    let compiled = loaded.compile().ok()?;
    Some(Live { playing, set: loaded.set.clone(), compiled })
}

/// Checks a change against the playhead; returns the new mix to play.
fn live_check(live: &Live, set: &Setlist, store: &TransitionStore, songs: &WithGrids<'_>) -> Result<String, String> {
    let compiled = compile_setlist(set, store, songs).map_err(|e| e.to_string())?;
    check_live_edit(&live.set, &live.compiled, set, &compiled, live.playing.beat, live.playing.bpm)?;
    Ok(compiled.script)
}

/// Runs a command's blocking work (reading and writing files, analysing songs, rendering) without
/// stalling the async runtime: the worker hands its other tasks to other threads first.
fn blocking<R>(work: impl FnOnce() -> Result<R, String>) -> Result<R, String> {
    tokio::task::block_in_place(|| crate::catch_command(work))
}

pub(crate) fn current_path(v2: &V2State) -> Result<PathBuf, String> {
    v2.session.relock().path.clone().ok_or_else(|| "no setlist is open".to_string())
}

pub(crate) fn open_path(v2: &V2State, app: &dyn AppAccess, path: PathBuf) -> Result<SetlistView, String> {
    let loaded = Loaded::open(v2, app, &path)?;
    {
        let mut s = v2.session.relock();
        if s.path.as_ref() != Some(&path) {
            s.undo.clear();
            s.redo.clear();
        }
        s.path = Some(path.clone());
    }
    let view = build_view(v2, &loaded, &path)?;
    // Remembered for the next launch only once it opened: a setlist that fails to build must not
    // be reopened, and fail, at every start.
    let _ = std::fs::create_dir_all(&v2.data_dir);
    let _ = std::fs::write(v2.last_setlist_file(), path.to_string_lossy().as_bytes());
    Ok(view)
}

/// Fingerprint and file name of a song, analysing it if the library has not.
fn identify(app: &dyn AppAccess, lib: &mut Library, flac_path: &str) -> Result<(String, String), String> {
    let path = Path::new(flac_path);
    let hash = mix_analysis::fingerprint_file(path).map_err(|e| format!("{flac_path}: {e}"))?;
    if lib.songs.song(&hash).is_none() {
        let cache = mix_analysis::AnalysisCache::new(app.cache_dir()).map_err(|e| e.to_string())?;
        lib.songs.add_file(&cache, path).map_err(|e| format!("{flac_path}: {e}"))?;
    }
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok((hash, file))
}

// ---------------------------------------------------------------------------------------------
// Commands

#[tauri::command]
pub fn setlist_new(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    path: String,
    name: String,
) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_new_impl(&v2, &*app, path, name))
}

pub(crate) fn setlist_new_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    path: String,
    name: String,
) -> Result<SetlistView, String> {
    let path = PathBuf::from(path);
    write_setlist(&path, &Setlist::new(&name))?;
    open_path(v2, app, path)
}

#[derive(Debug, Serialize)]
pub struct SetlistImported {
    view: SetlistView,
    saved: usize,
    reused: usize,
    grids_set: usize,
    notes: Vec<String>,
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

pub(crate) fn setlist_import_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    mix_path: String,
    setlist_path: String,
) -> Result<SetlistImported, String> {
    let cache_dir = app.cache_dir();
    let cache = mix_analysis::AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
    let mut lib = library(app)?;
    let locator = mix_engine::TrackLocator::from_cache_dir(&cache_dir);
    let mut store = v2.store()?;
    let mut grids = v2.grids()?;
    let into = mix_engine::ImportInto { store: &mut store, grids: &mut grids, replace_grids: false };
    let done = mix_engine::import_mix_file(Path::new(&mix_path), None, &mut lib.songs, &cache, &locator, into)?;
    let path = PathBuf::from(setlist_path);
    write_setlist(&path, &done.setlist)?;
    let view = open_path(v2, app, path)?;
    Ok(SetlistImported { view, saved: done.saved, reused: done.reused, grids_set: done.grids_set, notes: done.notes })
}

#[tauri::command]
pub fn setlist_open(v2: State<'_, V2State>, app: State<'_, AppState>, path: String) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_open_impl(&v2, &*app, path))
}

pub(crate) fn setlist_open_impl(v2: &V2State, app: &dyn AppAccess, path: String) -> Result<SetlistView, String> {
    open_path(v2, app, PathBuf::from(path))
}

/// The open setlist, else the last one opened (if it still exists).
#[tauri::command]
pub fn setlist_current(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<Option<SetlistView>, String> {
    crate::catch_command(|| setlist_current_impl(&v2, &*app))
}

pub(crate) fn setlist_current_impl(v2: &V2State, app: &dyn AppAccess) -> Result<Option<SetlistView>, String> {
    let open = v2.session.relock().path.clone();
    let path = match open {
        Some(p) => p,
        None => match std::fs::read_to_string(v2.last_setlist_file()) {
            Ok(raw) if Path::new(raw.trim()).is_file() => PathBuf::from(raw.trim()),
            _ => return Ok(None),
        },
    };
    open_path(v2, app, path).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetlistEdit {
    /// Adds songs from files at `index` (the end if past it).
    Insert {
        index: usize,
        flac_paths: Vec<String>,
    },
    Remove {
        uid: u64,
    },
    Replace {
        uid: u64,
        flac_path: String,
    },
    /// Moves the songs from `first` to `last` before `before` (the end when absent).
    MoveRange {
        first: u64,
        last: u64,
        before: Option<u64>,
    },
    /// `resolve`, `auto`, or a transition id.
    SetJoint {
        uid: u64,
        choice: String,
    },
    SetMasterBpm {
        bpm: Option<f64>,
    },
    SetSongBpm {
        uid: u64,
        bpm: Option<f64>,
    },
    Rename {
        name: String,
    },
}

fn apply_edit(app: &dyn AppAccess, loaded: &mut Loaded, edit: SetlistEdit) -> Result<(), String> {
    let set = &mut loaded.set;
    match edit {
        SetlistEdit::Insert { index, flac_paths } => {
            for (k, p) in flac_paths.iter().enumerate() {
                let (hash, file) = identify(app, &mut loaded.lib, p)?;
                set.insert(index.saturating_add(k), &hash, &file);
            }
        }
        SetlistEdit::Remove { uid } => set.remove(uid).map_err(|e| e.to_string())?,
        SetlistEdit::Replace { uid, flac_path } => {
            let (hash, file) = identify(app, &mut loaded.lib, &flac_path)?;
            set.replace(uid, &hash, &file).map_err(|e| e.to_string())?;
        }
        SetlistEdit::MoveRange { first, last, before } => {
            set.move_range(first, last, before).map_err(|e| e.to_string())?
        }
        SetlistEdit::SetJoint { uid, choice } => {
            let choice = match choice.as_str() {
                "resolve" => JointChoice::Resolve,
                "auto" => JointChoice::Auto,
                id => JointChoice::Transition(id.to_string()),
            };
            set.set_joint(uid, choice).map_err(|e| e.to_string())?;
        }
        SetlistEdit::SetMasterBpm { bpm } => set.master_bpm = bpm.filter(|b| *b > 0.0),
        SetlistEdit::SetSongBpm { uid, bpm } => {
            let i = set.index_of(uid).ok_or("no such song")?;
            set.entries[i].bpm = bpm.filter(|b| *b > 0.0);
        }
        SetlistEdit::Rename { name } => set.name = name,
    }
    Ok(())
}

/// Saves the setlist after an edit, keeping the old text for undo.
fn commit(v2: &V2State, path: &Path, before: String, loaded: &Loaded) -> Result<(), String> {
    let after = loaded.set.to_text();
    if after == before {
        return Ok(());
    }
    write_setlist(path, &loaded.set)?;
    let mut s = v2.session.relock();
    s.undo.push(before);
    if s.undo.len() > 200 {
        s.undo.remove(0);
    }
    s.redo.clear();
    Ok(())
}

#[tauri::command]
pub async fn setlist_edit(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    edit: SetlistEdit,
) -> Result<SetlistView, String> {
    blocking(|| setlist_edit_impl(&v2, &*app, edit))
}

pub(crate) fn setlist_edit_impl(v2: &V2State, app: &dyn AppAccess, edit: SetlistEdit) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    let mut loaded = Loaded::open(v2, app, &path)?;
    let before_set = loaded.set.clone();
    let before = loaded.set.to_text();
    // Adding songs may analyse them: that blocks this command's worker thread, not the UI.
    apply_edit(app, &mut loaded, edit)?;
    // The playhead is read after that (slow) part, so the check below uses where it is now.
    let edited = std::mem::replace(&mut loaded.set, before_set);
    let live = live_before(v2, app, &path, &loaded);
    loaded.set = edited;
    if let Some(live) = &live
        && loaded.set.to_text() != before
    {
        let script = live_check(live, &loaded.set, &loaded.store, &loaded.songs())?;
        app.publish(&live.playing, &script)?;
    }
    commit(v2, &path, before, &loaded)?;
    build_view(v2, &loaded, &path)
}

#[derive(Debug, Serialize)]
pub struct RendersFolded {
    view: SetlistView,
    notes: Vec<String>,
}

/// Turns the setlist's rendered songs (files made with Combine into file, which an imported
/// mix lists as songs) into clips of the transition around them: the songs either side are
/// joined by a new saved transition that plays the renders, and everything else stays as it
/// sounds now. One undo step.
#[tauri::command]
pub async fn setlist_fold_renders(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<RendersFolded, String> {
    blocking(|| setlist_fold_renders_impl(&v2, &*app))
}

pub(crate) fn setlist_fold_renders_impl(v2: &V2State, app: &dyn AppAccess) -> Result<RendersFolded, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    let mut loaded = Loaded::open(v2, app, &path)?;
    if live_before(v2, app, &path, &loaded).is_some() {
        return Err("stop the setlist first: this rebuilds transitions around the rendered songs".into());
    }
    let before = loaded.set.to_text();
    let songs = WithGrids { songs: &loaded.lib.songs, grids: &loaded.grids };
    let rendered: Vec<bool> = loaded
        .set
        .entries
        .iter()
        .map(|e| songs.song(&e.hash).is_some_and(|i| is_rendered(&i.path.to_string_lossy())))
        .collect();
    let kept: Vec<usize> = (0..rendered.len()).filter(|&i| !rendered[i]).collect();
    if kept.len() == rendered.len() {
        return Err("this setlist has no rendered songs (files from Combine into file)".into());
    }
    if kept.is_empty() {
        return Err("this setlist has only rendered songs: there is nothing to put them between".into());
    }
    // Read the mix as it plays now back in: the renders come out as clips.
    let compiled = compile_setlist(&loaded.set, &loaded.store, &songs).map_err(|e| e.to_string())?;
    let mut find = |declared: &str, hash: Option<&str>| -> Result<FoundSong, String> {
        let hash = hash.ok_or_else(|| format!("{declared} has no fingerprint"))?;
        let info = songs.song(hash).ok_or("not in the library")?;
        Ok(FoundSong { hash: hash.to_string(), info })
    };
    let imported = import_mix(&compiled.script, &loaded.set.name, &mut find).map_err(|e| e.to_string())?;
    let same = imported.setlist.entries.len() == kept.len()
        && imported.setlist.entries.iter().zip(&kept).all(|(e, &i)| e.hash == loaded.set.entries[i].hash);
    if !same {
        return Err("the setlist's songs could not be matched up with its mix (a song played twice in a row?)".into());
    }
    // The generated mix's own tempo lines come back as "outside every song": the setlist keeps
    // its tempo already, so only the rest is worth reporting.
    let mut notes: Vec<String> =
        imported.notes.into_iter().filter(|n| !n.starts_with("not imported (outside every song)")).collect();
    // Joints that had renders between them get the new transition; the rest are left alone.
    let mut joins = Vec::new();
    for k in 0..kept.len().saturating_sub(1) {
        if kept[k + 1] == kept[k] + 1 {
            continue;
        }
        let t = imported.transitions[k].clone();
        let clip_count = t.clips.len();
        let name = t.name.clone();
        let (id, reused, clip_notes) = mix_set::save_or_reuse_transition(&mut loaded.store, t, &songs, |h, p| {
            !loaded.lib.names.contains_key(h) || is_rendered(&p.to_string_lossy())
        })
        .map_err(|e| e.to_string())?;
        notes.extend(clip_notes);
        if !reused {
            notes.push(format!("saved “{name}” with {clip_count} clip(s)"));
        }
        joins.push((loaded.set.entries[kept[k]].uid, id));
    }
    let gone: Vec<u64> = loaded.set.entries.iter().zip(&rendered).filter(|(_, r)| **r).map(|(e, _)| e.uid).collect();
    for uid in gone {
        loaded.set.remove(uid).map_err(|e| e.to_string())?;
    }
    for (uid, id) in joins {
        loaded.set.set_joint(uid, JointChoice::Transition(id)).map_err(|e| e.to_string())?;
    }
    commit(v2, &path, before, &loaded)?;
    let view = build_view(v2, &loaded, &path)?;
    Ok(RendersFolded { view, notes })
}

#[derive(Debug, Serialize)]
pub struct SetlistExported {
    /// The folder the files were written to.
    dir: String,
    files: Vec<String>,
    warnings: Vec<String>,
}

/// Renders the open setlist, as it plays now, to `<setlist folder>/exports/<name>/<name>.flac`
/// (24-bit), with a CUE sheet and a tracklist when `cue_sheet` is set. Rendering uses an engine
/// of its own, so playback carries on meanwhile. Progress goes to the `setlist-export-progress`
/// event (0 to 1).
#[tauri::command]
pub async fn setlist_export(
    handle: tauri::AppHandle,
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    name: String,
    cue_sheet: bool,
) -> Result<SetlistExported, String> {
    use tauri::Emitter;
    let mut last = -1.0;
    let mut progress = |f: f64| {
        if f - last >= 0.002 || f >= 1.0 {
            last = f;
            let _ = handle.emit("setlist-export-progress", f);
        }
    };
    app.export_cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    blocking(|| setlist_export_impl(&v2, &*app, name, cue_sheet, &mut progress, &app.export_cancel))
}

pub(crate) fn setlist_export_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    name: String,
    cue_sheet: bool,
    progress: &mut dyn FnMut(f64),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<SetlistExported, String> {
    let path = current_path(v2)?;
    let loaded = Loaded::open(v2, app, &path)?;
    let compiled = loaded.compile().map_err(|e| format!("the setlist can't be built: {e}"))?;
    let view = build_view(v2, &loaded, &path)?;
    let safe = mix_engine::safe_file_name(&name, &mix_engine::safe_file_name(&loaded.set.name, "setlist"));
    let dir = mix_types::fsx::create_dir_within(path.parent().unwrap_or(Path::new(".")), &["exports", &safe])
        .map_err(|e| e.to_string())?;

    // The generated mix, compiled and rendered in memory with no temp script written to disk.
    let mut engine = mix_engine::EngineService::new(app.cache_dir()).map_err(|e| e.to_string())?;
    let snapshot = engine.load_text(&compiled.script, Some(&v2.workspace_dir())).map_err(|e| e.to_string())?;
    if !snapshot.missing_tracks.is_empty() {
        let names: Vec<String> = snapshot.missing_tracks.iter().map(|m| m.path.clone()).collect();
        return Err(format!("these files can't be found, so the export would have silence: {}", names.join(", ")));
    }
    let flac_name = format!("{safe}.flac");
    engine
        .render_to_flac(
            0.0,
            None,
            &dir.join(&flac_name),
            &mix_engine::RenderOptions::default(),
            Some(progress),
            Some(cancel),
        )
        .map_err(|e| match e.to_string() {
            e if e.contains(mix_engine::RENDER_CANCELLED) => mix_engine::RENDER_CANCELLED.to_string(),
            e => format!("rendering failed: {e}"),
        })?;
    let mut files = vec![flac_name.clone()];

    if cue_sheet {
        // Each song from where it comes in (the start of the transition into it).
        let tracks: Vec<mix_engine::CueTrack> = view
            .songs
            .iter()
            .map(|song| mix_engine::CueTrack {
                title: song.title.clone(),
                performer: song.artist.clone(),
                start_sec: song.start_sec,
            })
            .collect();
        let cue_file = format!("{safe}.cue");
        let txt_file = format!("{safe} tracklist.txt");
        mix_engine::export_cue_and_tracklist(
            &loaded.set.name,
            &flac_name,
            &tracks,
            &dir.join(&cue_file),
            &dir.join(&txt_file),
        )
        .map_err(|e| e.to_string())?;
        files.push(cue_file);
        files.push(txt_file);
    }
    Ok(SetlistExported { dir: dir.to_string_lossy().into_owned(), files, warnings: compiled.warnings })
}

/// Packages the open setlist and everything it needs (songs, saved transitions & variants,
/// extra clips, beat-grid overrides, and optionally cached stems) into a portable archive.
#[tauri::command]
pub async fn setlist_export_bundle(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    dest_path: String,
    include_stems: bool,
) -> Result<crate::bundle::BundleExported, String> {
    blocking(|| crate::bundle::export_bundle_impl(&v2, &*app, dest_path, include_stems))
}

/// Unpacks a portable `.djmix.zip` setlist bundle into `dest_dir`, restores transitions, extra
/// clips, grid overrides, and optional stems, adds songs to the library, and opens the setlist.
#[tauri::command]
pub async fn setlist_import_bundle(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    bundle_path: String,
    dest_dir: String,
) -> Result<crate::bundle::BundleImported, String> {
    blocking(|| crate::bundle::import_bundle_impl(&v2, &*app, bundle_path, dest_dir))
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

fn step_history(v2: &V2State, app: &dyn AppAccess, undo: bool) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    let current = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let next = {
        let s = v2.session.relock();
        if undo { s.undo.last().cloned() } else { s.redo.last().cloned() }
    };
    let Some(text) = next else { return open_path(v2, app, path) };
    let mut loaded = Loaded::open(v2, app, &path)?;
    if let Some(live) = live_before(v2, app, &path, &loaded) {
        let set = Setlist::parse(&text).map_err(|e| e.to_string())?;
        let script = live_check(&live, &set, &loaded.store, &loaded.songs())?;
        app.publish(&live.playing, &script)?;
    }
    {
        let mut s = v2.session.relock();
        if undo {
            s.undo.pop();
            s.redo.push(current);
        } else {
            s.redo.pop();
            s.undo.push(current);
        }
    }
    mix_types::write_replace(&path, &text).map_err(|e| e.to_string())?;
    loaded.set = read_setlist(&path)?;
    build_view(v2, &loaded, &path)
}

#[tauri::command]
pub fn setlist_undo(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_undo_impl(&v2, &*app))
}

pub(crate) fn setlist_undo_impl(v2: &V2State, app: &dyn AppAccess) -> Result<SetlistView, String> {
    step_history(v2, app, true)
}

#[tauri::command]
pub fn setlist_redo(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<SetlistView, String> {
    crate::catch_command(|| setlist_redo_impl(&v2, &*app))
}

pub(crate) fn setlist_redo_impl(v2: &V2State, app: &dyn AppAccess) -> Result<SetlistView, String> {
    step_history(v2, app, false)
}

/// Writes the setlist's generated mix and returns its path, for the timeline to open and play.
#[tauri::command]
pub fn setlist_preview(v2: State<'_, V2State>, app: State<'_, AppState>) -> Result<String, String> {
    crate::catch_command(|| setlist_preview_impl(&v2, &*app))
}

pub(crate) fn setlist_preview_impl(v2: &V2State, app: &dyn AppAccess) -> Result<String, String> {
    let path = current_path(v2)?;
    let loaded = Loaded::open(v2, app, &path)?;
    let compiled = loaded.compile().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(v2.workspace_dir()).map_err(|e| e.to_string())?;
    let out = preview_path(v2, &path);
    mix_types::write_replace(&out, compiled.script).map_err(|e| e.to_string())?;
    Ok(out.to_string_lossy().into_owned())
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
        mix_engine::song_thumbnail_url(&cache, &hash, Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
}

/// The song's art at cover size (the Now Playing card), as a `data:` URL; `None` when it has none.
#[tauri::command]
pub async fn song_cover(app: State<'_, AppState>, hash: String, path: String) -> Result<Option<String>, String> {
    let cache = app.cache_dir();
    crate::spawn_command(move || {
        let _permit = ART_GATE.acquire();
        mix_engine::song_cover_url(&cache, &hash, Path::new(&path)).map_err(|e| e.to_string())
    })
    .await
}

/// Opens transition `joint` (0 = first song into the second) in a working mix and returns its
/// path, for the timeline to open.
#[tauri::command]
pub async fn transition_edit(v2: State<'_, V2State>, app: State<'_, AppState>, joint: usize) -> Result<String, String> {
    blocking(|| transition_edit_impl(&v2, &*app, joint))
}

pub(crate) fn transition_edit_impl(v2: &V2State, app: &dyn AppAccess, joint: usize) -> Result<String, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    let loaded = Loaded::open(v2, app, &path)?;
    let compiled = loaded.compile().map_err(|e| e.to_string())?;
    let media = |hash: &str| loaded.store.media_file(hash);
    let j = compiled.joints.get(joint).ok_or_else(|| format!("the setlist has no transition {}", joint + 1))?;
    // A pair with no saved transition yet starts from a blank one: the automatic blend's timing
    // and tempo change, but none of its effects.
    let original = if j.kind == JointKind::Saved { j.transition.clone() } else { j.transition.blank() };
    let script = transition_workspace_with(&loaded.set, &compiled, joint, &original, &loaded.songs(), &media)
        .map_err(|e| e.to_string())?;
    let dir = v2.workspace_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let workspace = dir.join("transition.mix");
    mix_types::write_replace(&workspace, script).map_err(|e| e.to_string())?;
    v2.session.relock().editing = Some(Editing {
        setlist: path,
        from_uid: j.from_uid,
        to_uid: j.to_uid,
        kind: j.kind,
        original,
        workspace: workspace.clone(),
    });
    Ok(workspace.to_string_lossy().into_owned())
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

pub(crate) fn transition_save_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    variant_name: Option<String>,
) -> Result<TransitionSaved, String> {
    let _one = v2.one_change();
    let editing = v2.session.relock().editing.clone().ok_or("no transition is being edited")?;
    let mut loaded = Loaded::open(v2, app, &editing.setlist)?;
    let src = std::fs::read_to_string(&editing.workspace).map_err(|e| e.to_string())?;
    let edited = with_clip_files(&loaded.store, &editing.workspace, |files| {
        read_workspace(&src, &editing.original, &loaded.set.fx, &loaded.songs(), files)
    })
    .map_err(|e| e.to_string())?;
    // Clips that are not library songs (rendered files, files from elsewhere) are copied into
    // the transitions' media folder, so the transition never depends on the working folder.
    // Only the library's own entries count: its lookup also finds any file analysed once, such
    // as a render in the editor's scratch folder.
    for (hash, path) in &edited.clip_files {
        if !loaded.lib.names.contains_key(hash) || is_rendered(&path.to_string_lossy()) {
            loaded.store.keep_media(hash, path).map_err(|e| e.to_string())?;
        }
    }
    let mut notes: Vec<String> = edited.moved.into_iter().chain(edited.notes).collect();
    for (hash, grid) in &edited.grids {
        loaded.grids.set(hash, grid.clone()).map_err(|e| e.to_string())?;
        notes.push(format!(
            "{}: song grid set to {:.2} BPM, first downbeat {:.3}s, for every setlist",
            grid.file, grid.bpm, grid.downbeat_sec
        ));
    }

    let mut t = edited.transition;
    let saved_id = match (&variant_name, editing.kind) {
        (Some(name), _) => {
            let name = if name.trim().is_empty() { format!("{} (variant)", t.name) } else { name.trim().to_string() };
            loaded.store.save_as_variant(&t, &name)
        }
        (None, JointKind::Saved) => loaded.store.save(t),
        (None, _) => {
            // Saving an auto transition makes a new one.
            t.id = String::new();
            t.revision = 0;
            t.is_default = false;
            t.name = format!(
                "{} into {}",
                t.from.file.rsplit_once('.').map_or(t.from.file.as_str(), |(s, _)| s),
                t.to.file.rsplit_once('.').map_or(t.to.file.as_str(), |(s, _)| s)
            );
            loaded.store.save(t)
        }
    }
    .map_err(|e| e.to_string())?;

    // The joint plays what was saved: through the pair's default when it is that, else pinned.
    let before = loaded.set.to_text();
    if let Some(i) = loaded.set.index_of(editing.from_uid)
        && loaded.set.entries.get(i + 1).is_some_and(|n| n.uid == editing.to_uid)
    {
        let is_default = loaded.store.get(&saved_id).is_some_and(|t| t.is_default);
        loaded.set.entries[i].out = if is_default { JointChoice::Resolve } else { JointChoice::Transition(saved_id) };
        // Song tempos belong to the setlist: one changed in the editor is changed here too.
        let changed: Vec<(usize, f64)> = {
            let songs = loaded.songs();
            edited
                .tempos
                .iter()
                .enumerate()
                .filter_map(|(k, &tempo)| {
                    let e = &loaded.set.entries[i + k];
                    let now = e.bpm.or(loaded.set.master_bpm).or(songs.song(&e.hash).map(|s| s.bpm))?;
                    if tempo <= 0.0 || (tempo - now).abs() <= 0.005 {
                        return None;
                    }
                    let name = e.file.rsplit_once('.').map_or(e.file.as_str(), |(s, _)| s);
                    notes.push(format!("{name} now plays at {tempo:.2} BPM in this setlist (it was {now:.2})"));
                    Some((i + k, (tempo * 1000.0).round() / 1000.0))
                })
                .collect()
        };
        for (at, tempo) in changed {
            loaded.set.entries[at].bpm = Some(tempo);
        }
    } else {
        notes.push(
            "the setlist changed while editing: the transition is saved, but the setlist was left as it is".into(),
        );
    }
    commit(v2, &editing.setlist, before, &loaded)?;
    let current = {
        let mut s = v2.session.relock();
        s.editing = None;
        s.path.clone()
    };
    // The view of the setlist that is open now, which is not always the one saved into.
    let view = match current {
        Some(path) if path != editing.setlist => build_view(v2, &Loaded::open(v2, app, &path)?, &path)?,
        _ => build_view(v2, &loaded, &editing.setlist)?,
    };
    Ok(TransitionSaved { view, notes })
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

pub(crate) fn transition_resize_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    script: &str,
    length: f64,
    keep_end: bool,
) -> Result<String, String> {
    let editing = v2.session.relock().editing.clone().ok_or("no transition is being edited")?;
    let loaded = Loaded::open(v2, app, &editing.setlist)?;
    let compiled = loaded.compile().map_err(|e| e.to_string())?;
    let i = compiled
        .joints
        .iter()
        .position(|j| j.from_uid == editing.from_uid && j.to_uid == editing.to_uid)
        .ok_or("the setlist changed while editing: save or discard this transition first")?;
    // The tempos the songs play at around the transition, as the working mix was made with.
    let (a_bpm, b_bpm) = (compiled.positions[i].bpm, compiled.positions[i + 1].bpm);
    // It must not reach into the transition before it, nor into a saved one after it (an auto
    // one after it makes room by itself).
    let a_from = match i.checked_sub(1).map(|p| &compiled.joints[p].transition) {
        Some(prev) => prev.entry + prev.length,
        None => compiled.positions[0].cue_beat,
    };
    let b_until = compiled.joints.get(i + 1).filter(|n| n.kind == JointKind::Saved).map(|n| n.transition.exit);
    let room = ResizeRoom { a_from, b_until };
    let keep = if keep_end { Keep::End } else { Keep::Start };
    with_clip_files(&loaded.store, &editing.workspace, |files| {
        resize_workspace(
            script,
            &editing.original,
            &loaded.set,
            a_bpm,
            b_bpm,
            &loaded.songs(),
            files,
            room,
            length,
            keep,
        )
    })
    .map_err(|e| e.to_string())
}

/// Runs `f` with how the working mix at `workspace` finds its clips' audio.
fn with_clip_files<R>(store: &TransitionStore, workspace: &Path, f: impl FnOnce(&ClipFiles) -> R) -> R {
    let media = |hash: &str| store.media_file(hash);
    let fingerprint = |path: &Path| mix_analysis::fingerprint_file(path).map_err(|e| e.to_string());
    let dir = workspace.parent().unwrap_or(Path::new("."));
    f(&ClipFiles { media: &media, dir, fingerprint: &fingerprint })
}

#[tauri::command]
pub fn transition_cancel(v2: State<'_, V2State>) -> Result<(), String> {
    crate::catch_command(|| transition_cancel_impl(&v2))
}

pub(crate) fn transition_cancel_impl(v2: &V2State) -> Result<(), String> {
    v2.session.relock().editing = None;
    Ok(())
}

#[tauri::command]
pub fn transition_set_default(
    v2: State<'_, V2State>,
    app: State<'_, AppState>,
    id: String,
) -> Result<SetlistView, String> {
    crate::catch_command(|| transition_set_default_impl(&v2, &*app, id))
}

pub(crate) fn transition_set_default_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    id: String,
) -> Result<SetlistView, String> {
    let path = current_path(v2)?;
    change_store_live(v2, app, &path, |store| store.set_default(&id))?;
    open_path(v2, app, path)
}

/// Changes the transition library; while the setlist plays, tries the change on a copy first.
fn change_store_live(
    v2: &V2State,
    app: &dyn AppAccess,
    path: &Path,
    change: impl Fn(&mut TransitionStore) -> Result<(), SetError>,
) -> Result<(), String> {
    let _one = v2.one_change();
    let mut loaded = Loaded::open(v2, app, path)?;
    if let Some(live) = live_before(v2, app, path, &loaded) {
        let mut trial = TransitionStore::in_memory(loaded.store.all().to_vec());
        change(&mut trial).map_err(|e| e.to_string())?;
        let script = live_check(&live, &loaded.set, &trial, &loaded.songs())?;
        app.publish(&live.playing, &script)?;
    }
    change(&mut loaded.store).map_err(|e| e.to_string())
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

pub(crate) fn transition_rename_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    id: String,
    name: String,
) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let mut store = v2.store()?;
    let mut t = store.get(&id).cloned().ok_or("no such transition")?;
    t.name = name.trim().to_string();
    store.save(t).map_err(|e| e.to_string())?;
    let path = current_path(v2)?;
    open_path(v2, app, path)
}

/// Deletes a saved transition from the library (every setlist that used it falls back).
#[tauri::command]
pub fn transition_delete(v2: State<'_, V2State>, app: State<'_, AppState>, id: String) -> Result<SetlistView, String> {
    crate::catch_command(|| transition_delete_impl(&v2, &*app, id))
}

pub(crate) fn transition_delete_impl(v2: &V2State, app: &dyn AppAccess, id: String) -> Result<SetlistView, String> {
    let path = current_path(v2)?;
    change_store_live(v2, app, &path, |store| store.delete(&id))?;
    open_path(v2, app, path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct FakeLibrary {
        entries: Vec<mix_engine::LibraryEntry>,
        cache: PathBuf,
        playing: Mutex<Option<Playing>>,
        published: Mutex<Vec<String>>,
    }

    impl AppAccess for FakeLibrary {
        fn entries(&self) -> Result<Vec<mix_engine::LibraryEntry>, String> {
            Ok(self.entries.clone())
        }
        fn cache_dir(&self) -> PathBuf {
            self.cache.clone()
        }
        fn playing(&self) -> Option<Playing> {
            self.playing.lock().unwrap().clone()
        }
        fn publish(&self, expected: &Playing, script: &str) -> Result<(), String> {
            let current = self.playing.lock().unwrap().clone();
            if let Some(cur) = current
                && (cur.script != expected.script || cur.generation != expected.generation)
            {
                return Err("engine document changed while preparing edit".into());
            }
            self.published.lock().unwrap().push(script.to_string());
            Ok(())
        }
    }

    impl FakeLibrary {
        fn play(&self, script: &str, beat: f64) {
            *self.playing.lock().unwrap() =
                Some(Playing { script: PathBuf::from(script), generation: 1, beat, bpm: 120.0 });
        }
        fn published(&self) -> usize {
            self.published.lock().unwrap().len()
        }
    }

    /// Three 256-beat songs at 120 BPM (the files only need to exist).
    fn setup(name: &str) -> (tempfile::TempDir, V2State, FakeLibrary) {
        let tmp = tempfile::Builder::new().prefix(&format!("djmix-v2-{name}-")).tempdir().unwrap();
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
        std::fs::write(dir.join("t.set"), set).unwrap();
        let v2 = V2State::with_dir(dir.join("data"));
        let lib = FakeLibrary {
            entries,
            cache: dir.join("cache"),
            playing: Mutex::new(None),
            published: Mutex::new(Vec::new()),
        };
        (tmp, v2, lib)
    }

    /// Writes the analysis the cache would hold for `flac`, so a test skips the (slow) analyser.
    fn seed_analysis(cache: &Path, flac: &Path, bpm: f64, frames: u64, sample_rate: u32) {
        let hash = mix_analysis::fingerprint_file(flac).unwrap();
        let json = serde_json::json!({
            "analysis_version": mix_analysis::ANALYSIS_VERSION,
            "asset": {
                "id": "t", "path": flac.to_string_lossy(), "title": null, "artist": null,
                "duration_samples": frames, "sample_rate": sample_rate, "integrated_lufs": -14.0,
                "beatgrid": { "bpm": bpm, "first_downbeat_sec": 0.0, "time_signature": [4, 4], "key": null, "custom_beats_sec": null }
            },
            "peaks": { "samples_per_bucket": 512, "has_bands": false, "buckets": [] }
        });
        std::fs::create_dir_all(cache).unwrap();
        std::fs::write(cache.join(format!("{hash}.json")), json.to_string()).unwrap();
    }

    #[test]
    fn a_transition_being_edited_stays_with_its_own_setlist() {
        let (tmp, v2, lib) = setup("other-set");
        let dir = tmp.path();
        let first = dir.join("t.set").to_string_lossy().into_owned();
        let second = dir.join("u.set");
        std::fs::copy(dir.join("t.set"), &second).unwrap();
        let second = second.to_string_lossy().into_owned();

        setlist_open_impl(&v2, &lib, first.clone()).unwrap();
        transition_edit_impl(&v2, &lib, 0).unwrap();
        let other = setlist_open_impl(&v2, &lib, second.clone()).unwrap();
        assert!(other.editing.is_none(), "another setlist does not show the open transition");
        assert!(setlist_open_impl(&v2, &lib, first.clone()).unwrap().editing.is_some(), "its own setlist still does");

        // Saved while the other setlist is open: the answer is the setlist on screen.
        setlist_open_impl(&v2, &lib, second.clone()).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        assert_eq!(saved.view.path, second);
        assert!(saved.view.editing.is_none());
    }

    #[test]
    fn a_tempo_changed_in_the_editor_is_carried_back_to_the_setlist() {
        let (tmp, v2, lib) = setup("tempo");
        let dir = tmp.path();
        setlist_open_impl(&v2, &lib, dir.join("t.set").to_string_lossy().into_owned()).unwrap();
        let view = setlist_edit_impl(&v2, &lib, SetlistEdit::SetSongBpm { uid: 2, bpm: Some(124.0) }).unwrap();
        assert_eq!(view.songs[1].body_bpm, Some(124.0));

        // The editor ramps from A's tempo to B's; hold it at 120 instead.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        let src = std::fs::read_to_string(&ws).unwrap();
        assert!(src.contains("to 124.000 at"), "{src}");
        std::fs::write(&ws, src.replace("to 124.000 at", "to 120.000 at")).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        assert_eq!(saved.notes.len(), 1, "{:?}", saved.notes);
        assert!(saved.notes[0].contains("now plays at 120.00 BPM"), "{:?}", saved.notes);
        assert_eq!(saved.view.songs[1].body_bpm, Some(120.0));
        assert_eq!(saved.view.songs[0].bpm_override, None, "A's tempo did not change");

        // Opened again, there is no tempo change left to make.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        assert!(!std::fs::read_to_string(&ws).unwrap().contains("ramp tempo"));
    }

    #[test]
    fn edit_save_variant_default_and_undo() {
        let (tmp, v2, lib) = setup("flow");
        let dir = tmp.path();
        let view = setlist_open_impl(&v2, &lib, dir.join("t.set").to_string_lossy().into_owned()).unwrap();
        assert_eq!(view.error, None);
        let kinds: Vec<&str> = view.joints.iter().map(|j| j.kind).collect();
        assert_eq!(kinds, vec!["auto", "auto"]);
        assert_eq!(view.songs[1].title, "Song bb");
        assert!(view.total_sec > 0.0);

        // Edit the first (auto) transition: it opens blank, with none of the auto blend's
        // effects. Bring B in 8 beats later, and save it.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        let src = std::fs::read_to_string(&ws).unwrap();
        assert!(!src.contains("ramp fader") && !src.contains("eq.low"), "{src}");
        assert!(src.contains("on deck B at 32b"), "{src}");
        std::fs::write(&ws, src.replace("on deck B at 32b", "on deck B at 40b")).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        assert!(saved.notes.is_empty(), "{:?}", saved.notes);
        let j = &saved.view.joints[0];
        assert_eq!((j.kind, j.choice, j.transition.length), ("saved", "resolve", 56.0));
        assert_eq!(j.transition.effects, 0, "saved as it was edited: blank");
        assert!(j.transition.is_default, "the first transition saved for a pair is its default");
        assert!(saved.view.editing.is_none());
        let first_id = j.transition.id.clone();

        // Open it again and save it as a variant: the joint picks the variant.
        transition_edit_impl(&v2, &lib, 0).unwrap();
        let saved = transition_save_impl(&v2, &lib, Some("Long blend".into())).unwrap();
        let j = &saved.view.joints[0];
        assert_eq!((j.choice, j.variants.len()), ("pinned", 2));
        assert_eq!(j.transition.name, "Long blend");
        let variant_id = j.transition.id.clone();
        assert_ne!(variant_id, first_id);

        let view = transition_set_default_impl(&v2, &lib, variant_id.clone()).unwrap();
        let default = view.joints[0].variants.iter().find(|v| v.is_default).unwrap();
        assert_eq!(default.id, variant_id);

        // Move the last song to the front, then undo it.
        let view = setlist_edit_impl(&v2, &lib, SetlistEdit::MoveRange { first: 3, last: 3, before: Some(1) }).unwrap();
        let order: Vec<u64> = view.songs.iter().map(|s| s.uid).collect();
        assert_eq!(order, vec![3, 1, 2]);
        assert_eq!(view.joints[1].kind, "saved", "1→2 kept its transition");
        let view = setlist_undo_impl(&v2, &lib).unwrap();
        let order: Vec<u64> = view.songs.iter().map(|s| s.uid).collect();
        assert_eq!(order, vec![1, 2, 3]);
        assert!(view.can_redo);
    }

    #[test]
    fn a_transition_is_made_longer_or_shorter_in_the_editor() {
        let (tmp, v2, lib) = setup("resize");
        let dir = tmp.path();
        let view = setlist_open_impl(&v2, &lib, dir.join("t.set").to_string_lossy().into_owned()).unwrap();
        let auto = view.joints[0].transition.clone();
        assert_eq!(auto.length, 64.0);
        assert!(transition_resize_impl(&v2, &lib, "", 32.0, false).is_err(), "nothing is being edited");

        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        let src = std::fs::read_to_string(&ws).unwrap();
        // Half as long, the end moving in: it starts where it did.
        let shorter = transition_resize_impl(&v2, &lib, &src, 32.0, false).unwrap();
        std::fs::write(&ws, &shorter).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        let t = &saved.view.joints[0].transition;
        assert_eq!((t.exit, t.length), (auto.exit, 32.0));

        // 48 beats, the start moving: it ends at the same beat of A, B coming in sooner.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        let src = std::fs::read_to_string(&ws).unwrap();
        let longer = transition_resize_impl(&v2, &lib, &src, 48.0, true).unwrap();
        std::fs::write(&ws, &longer).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        let t = &saved.view.joints[0].transition;
        assert_eq!((t.exit, t.length), (auto.exit - 16.0, 48.0));
    }

    #[test]
    fn a_rendered_file_on_deck_c_is_kept_with_the_transition() {
        let (tmp, v2, lib) = setup("clips");
        let dir = tmp.path();
        setlist_open_impl(&v2, &lib, dir.join("t.set").to_string_lossy().into_owned()).unwrap();
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        // A file made in the editor, beside the working mix, with no fingerprint declared.
        let combined = Path::new(&ws).parent().unwrap().join("combined");
        std::fs::create_dir_all(&combined).unwrap();
        let tone = vec![0.1_f64; 44_100];
        let mashup = combined.join("mashup.flac");
        mix_analysis::encode_flac_24bit(&mashup, 44_100, &tone, &tone).unwrap();
        // The timeline analysed it, so the analysis cache knows it; that must not count as a
        // library song (it would leave the transition playing a scratch file).
        let hash = mix_analysis::fingerprint_file(&mashup).unwrap();
        seed_analysis(&lib.cache, &mashup, 120.0, 44_100, 44_100);
        assert!(mix_set::SongSource::song(&library(&lib).unwrap().songs, &hash).is_some(), "found through the cache");
        let src = std::fs::read_to_string(&ws).unwrap().replace(
            "timeline {\n",
            "track mashup \"combined/mashup.flac\" {\n  bpm = 120.0\n  downbeat = 0s\n}\n\ntimeline {\n  play mashup on deck C at 36b {\n    cue_in = 0b\n    duration = 2b\n  }\n",
        );
        std::fs::write(&ws, src).unwrap();
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        assert!(saved.notes.is_empty(), "{:?}", saved.notes);
        assert_eq!(saved.view.joints[0].transition.clips, 1);

        // The audio is copied into the transitions' media folder, and the set plays it from there.
        let store = v2.store().unwrap();
        let t = store.get(&saved.view.joints[0].transition.id).unwrap();
        assert_eq!((t.clips[0].file.as_str(), t.clips[0].start), ("mashup.flac", 4.0));
        let kept = store.media_file(&t.clips[0].hash).expect("kept in media");
        assert!(kept.starts_with(dir.join("data")), "{}", kept.display());
        std::fs::remove_dir_all(&combined).unwrap();
        let preview = std::fs::read_to_string(setlist_preview_impl(&v2, &lib).unwrap()).unwrap();
        assert!(preview.contains(&*kept.to_string_lossy()) && preview.contains("on deck C"), "{preview}");

        // Opening it again puts the clip back on deck C.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        assert!(std::fs::read_to_string(&ws).unwrap().contains("on deck C at 36b"));
    }

    #[test]
    fn rendered_songs_fold_into_the_transition_around_them() {
        let (tmp, v2, mut lib) = setup("fold");
        let dir = tmp.path();
        // Song bb is a Combine-into-file render, listed as a song (as an imported mix has it).
        let combined = dir.join("combined");
        std::fs::create_dir_all(&combined).unwrap();
        let render = combined.join("combined_bb.flac");
        std::fs::write(&render, "bb").unwrap();
        let mut entry = serde_json::to_value(&lib.entries[1]).unwrap();
        entry["path"] = serde_json::json!(render.to_string_lossy());
        lib.entries[1] = serde_json::from_value(entry).unwrap();

        let set = dir.join("t.set").to_string_lossy().into_owned();
        let view = setlist_open_impl(&v2, &lib, set).unwrap();
        assert_eq!(view.songs.iter().map(|s| s.rendered).collect::<Vec<_>>(), vec![false, true, false]);
        let total = view.total_beats;

        let folded = setlist_fold_renders_impl(&v2, &lib).unwrap();
        let view = &folded.view;
        assert_eq!(view.songs.iter().map(|s| s.uid).collect::<Vec<_>>(), vec![1, 3]);
        let j = &view.joints[0];
        assert_eq!((j.kind, j.choice, j.transition.clips), ("saved", "pinned", 1));
        // aa stops at its end (beat 256); cc came in 128 beats later: a gap, the render in it.
        assert_eq!(j.transition.length, -128.0);
        assert_eq!(view.total_beats, total, "it plays as it did");
        assert_eq!(view.error, None);
        let store = v2.store().unwrap();
        let t = store.get(j.pinned_id.as_deref().unwrap()).unwrap();
        assert_eq!((t.clips[0].start, t.clips[0].duration), (-192.0, 256.0));
        assert!(!t.from_effects.is_empty() && !t.clips[0].effects.is_empty(), "the fades are kept");
        assert!(store.media_file("bb").is_some(), "the render is copied with the transition");
        assert!(setlist_fold_renders_impl(&v2, &lib).is_err(), "nothing left to fold");

        // The editor opens it with the render on deck C, and saves it unchanged.
        let ws = transition_edit_impl(&v2, &lib, 0).unwrap();
        assert!(std::fs::read_to_string(&ws).unwrap().contains("on deck C"));
        let saved = transition_save_impl(&v2, &lib, None).unwrap();
        assert!(saved.notes.is_empty(), "{:?}", saved.notes);
        assert_eq!(saved.view.joints[0].transition.length, -128.0);

        // One undo puts the songs back.
        let view = setlist_undo_impl(&v2, &lib).unwrap();
        let view = if view.songs.len() == 2 { setlist_undo_impl(&v2, &lib).unwrap() } else { view };
        assert_eq!(view.songs.len(), 3);
    }

    #[test]
    fn a_setlist_exports_to_flac_with_a_cue_sheet_and_tracklist() {
        let (tmp, v2, lib) = setup("export");
        let dir = tmp.path();
        // Real audio this time: 128 s of a quiet tone for each song, at the render's 48 kHz so
        // nothing is resampled, with the analysis pre-seeded so the analyser doesn't run.
        const SR: u32 = 48_000;
        for (h, hz) in [("aa", 220.0), ("bb", 330.0), ("cc", 440.0)] {
            let frames = SR as usize * 128;
            let tone: Vec<f64> =
                (0..frames).map(|i| (i as f64 * hz * std::f64::consts::TAU / SR as f64).sin() * 0.1).collect();
            let flac = dir.join("music").join(format!("{h}.flac"));
            mix_analysis::encode_flac_24bit(&flac, SR, &tone, &tone).unwrap();
            seed_analysis(&lib.cache, &flac, 120.0, frames as u64, SR);
        }
        let view = setlist_open_impl(&v2, &lib, dir.join("t.set").to_string_lossy().into_owned()).unwrap();
        let mut last = 0.0;
        let done =
            setlist_export_impl(&v2, &lib, "My set: take 1".into(), true, &mut |f| last = f, &Default::default())
                .unwrap();
        assert_eq!(last, 1.0);
        let out = dir.join("exports").join("My set_ take 1");
        assert_eq!(PathBuf::from(&done.dir), out);
        assert_eq!(done.files, vec!["My set_ take 1.flac", "My set_ take 1.cue", "My set_ take 1 tracklist.txt"]);
        let info = mix_analysis::read_flac_info(&out.join("My set_ take 1.flac")).unwrap();
        let secs = info.total_samples.unwrap() as f64 / info.sample_rate as f64;
        assert!((secs - view.total_sec).abs() < 1.0, "{secs} s rendered, the set is {} s", view.total_sec);
        let cue = std::fs::read_to_string(out.join("My set_ take 1.cue")).unwrap();
        assert!(cue.contains("TRACK 03 AUDIO") && cue.contains("TITLE \"Song cc\""), "{cue}");
        let txt = std::fs::read_to_string(out.join("My set_ take 1 tracklist.txt")).unwrap();
        assert!(txt.contains("00:00:00  Song aa") && txt.contains("00:01:36  Song bb"), "{txt}");
    }

    #[test]
    fn importing_a_v1_mix_saves_its_transitions() {
        let (tmp, v2, lib) = setup("import");
        let dir = tmp.path();
        let music = dir.join("music");
        let mix = format!(
            "set {{ initial_bpm = 120 }}\ntrack a \"{a}\" {{ bpm = 120 downbeat = 0s hash = \"aa\" }}\ntrack b \"{b}\" {{ bpm = 120 downbeat = 0s hash = \"bb\" }}\ntimeline {{\n  play a on deck A at 0b {{ cue_in = 0b duration = 128b\n    ramp fader from 100% at 112b to 0% at 128b }}\n  play b on deck B at 96b {{ cue_in = 0b duration = 128b }}\n}}\n",
            a = music.join("aa.flac").display(),
            b = music.join("bb.flac").display()
        );
        std::fs::write(dir.join("old.mix"), mix).unwrap();
        let set = dir.join("old.set").to_string_lossy().into_owned();
        let done =
            setlist_import_impl(&v2, &lib, dir.join("old.mix").to_string_lossy().into_owned(), set.clone()).unwrap();
        assert_eq!((done.saved, done.reused, done.grids_set), (1, 0, 0));
        assert_eq!(done.view.joints[0].kind, "saved");
        assert_eq!((done.view.joints[0].transition.exit, done.view.joints[0].transition.length), (96.0, 32.0));
        assert_eq!(done.view.joints[0].transition.effects, 1);
        let again = setlist_import_impl(&v2, &lib, dir.join("old.mix").to_string_lossy().into_owned(), set).unwrap();
        assert_eq!((again.saved, again.reused), (0, 1));
    }
    #[test]
    fn a_playing_setlist_takes_edits_ahead_of_the_playhead() {
        let (tmp, v2, lib) = setup("live");
        let dir = tmp.path();
        let set_path = dir.join("t.set");
        setlist_open_impl(&v2, &lib, set_path.to_string_lossy().into_owned()).unwrap();
        // Auto transitions: bb starts at 192, cc at 384.
        let mix = setlist_preview_impl(&v2, &lib).unwrap();
        lib.play(&mix, 100.0);
        let on_disk = || std::fs::read_to_string(&set_path).unwrap();

        // The playing song stays.
        let before = on_disk();
        let err = setlist_edit_impl(&v2, &lib, SetlistEdit::Remove { uid: 1 }).unwrap_err();
        assert!(err.contains("already started"), "{err}");
        assert_eq!(on_disk(), before, "a refused edit is not saved");
        assert_eq!(lib.published(), 0);

        // Later songs can move: the engine gets the new mix.
        let view = setlist_edit_impl(&v2, &lib, SetlistEdit::MoveRange { first: 3, last: 3, before: Some(2) }).unwrap();
        assert_eq!(view.songs.iter().map(|s| s.uid).collect::<Vec<_>>(), vec![1, 3, 2]);
        assert_eq!(lib.published(), 1);
        let sent = lib.published.lock().unwrap()[0].clone();
        assert!(sent.find("cc.flac").unwrap() < sent.find("bb.flac").unwrap(), "{sent}");

        // Near the end of the first song the next one is locked, by an edit or by undo …
        lib.play(&mix, 180.0);
        let err = setlist_edit_impl(&v2, &lib, SetlistEdit::Remove { uid: 3 }).unwrap_err();
        assert!(err.contains("up next"), "{err}");
        let err = setlist_undo_impl(&v2, &lib).unwrap_err();
        assert!(err.contains("up next"), "{err}");
        assert!(setlist_current_impl(&v2, &lib).unwrap().unwrap().can_undo, "a refused undo stays undoable");
        // … while the song after it is free.
        let view = setlist_edit_impl(&v2, &lib, SetlistEdit::SetSongBpm { uid: 2, bpm: Some(124.0) }).unwrap();
        assert_eq!(view.songs[2].body_bpm, Some(124.0));
        assert_eq!(lib.published(), 2);

        // Another mix playing (a transition in the editor, a v1 project): no checks, nothing sent.
        lib.play("/elsewhere/other.mix", 100.0);
        setlist_edit_impl(&v2, &lib, SetlistEdit::Remove { uid: 1 }).unwrap();
        assert_eq!(lib.published(), 2);
    }

    pub(crate) fn sample_setlist_view_with_editing() -> serde_json::Value {
        let (tmp, v2, lib) = setup("contract-view");
        let path = tmp.path().join("t.set").to_string_lossy().into_owned();
        setlist_open_impl(&v2, &lib, path.clone()).unwrap();
        transition_edit_impl(&v2, &lib, 0).unwrap();
        transition_save_impl(&v2, &lib, Some("Alt".into())).unwrap();
        transition_edit_impl(&v2, &lib, 0).unwrap();
        let view = setlist_open_impl(&v2, &lib, path).unwrap();
        serde_json::to_value(view).unwrap()
    }
}
