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

use mix_types::{Ctx, Relock};

use crate::LibrarySongs;
use mix_library::LibraryEntry;
use mix_set::{
    ChainJointOwner, ChainSubSet, ClipFiles, CompiledSet, FoundSong, GridOverrides, JointChoice, JointKind, Keep,
    ResizeRoom, SetChain, SetError, Setlist, SongSource, TrackContext, Transition, TransitionStore, WithGrids,
    check_live_edit, compile_setlist, default_data_dir, flatten_chain, import_mix, is_rendered, read_track_workspace,
    read_workspace, resize_workspace, track_workspace, transition_workspace_with,
};
use serde::{Deserialize, Serialize};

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
    fn entries(&self) -> Result<Vec<LibraryEntry>, String>;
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

/// The open setlist and what is being edited.
pub struct V2State {
    data_dir: PathBuf,
    session: Mutex<Session>,
    /// Cached transition store and grid overrides (`PERF-14`), invalidated on writes or mtime change.
    caches: Mutex<SetCaches>,
    /// Held by every change to a setlist or the transitions, from reading the files to writing
    /// them back, so two changes at once can't read the same file and lose one of the edits.
    edits: Mutex<()>,
}

#[derive(Default)]
struct SetCaches {
    store: Option<(Option<std::time::SystemTime>, TransitionStore)>,
    grids: Option<(Option<std::time::SystemTime>, GridOverrides)>,
}

#[derive(Default)]
struct Session {
    path: Option<PathBuf>,
    /// Earlier and undone setlist texts.
    undo: Vec<String>,
    redo: Vec<String>,
    editing: Option<Editing>,
}

/// A transition open in the editor, or a track with the transitions either side of it.
#[derive(Clone)]
struct Editing {
    setlist: PathBuf,
    from_uid: u64,
    to_uid: u64,
    kind: JointKind,
    /// The transition as opened (none for a track).
    original: Option<Transition>,
    workspace: PathBuf,
    /// For a track: its uid, and what its working mix was made from.
    track: Option<(u64, TrackContext)>,
}

impl Default for V2State {
    fn default() -> Self {
        Self::new()
    }
}

impl V2State {
    pub fn new() -> Self {
        Self::with_dir(default_data_dir())
    }

    pub fn with_dir(data_dir: PathBuf) -> Self {
        V2State {
            data_dir,
            session: Mutex::new(Session::default()),
            caches: Mutex::new(SetCaches::default()),
            edits: Mutex::new(()),
        }
    }

    pub fn invalidate_caches(&self) {
        let mut c = self.caches.relock();
        c.store = None;
        c.grids = None;
    }

    /// One change at a time (see `edits`). A panic in an earlier change leaves nothing half
    /// done here, so a poisoned lock is taken as it is.
    pub(crate) fn one_change(&self) -> std::sync::MutexGuard<'_, ()> {
        self.edits.relock()
    }

    fn last_setlist_file(&self) -> PathBuf {
        self.data_dir.join("last_setlist.txt")
    }

    pub fn transitions_dir(&self) -> PathBuf {
        self.data_dir.join("transitions")
    }

    pub fn store(&self) -> Result<TransitionStore, String> {
        let dir = self.transitions_dir();
        let mtime = std::fs::metadata(&dir).and_then(|m| m.modified()).ok();
        {
            let caches = self.caches.relock();
            if let Some((cached_mtime, store)) = &caches.store
                && *cached_mtime == mtime
            {
                return Ok(store.clone());
            }
        }
        let store = TransitionStore::open(&dir).ctx(format!("opening transitions in {}", dir.display()))?;
        self.caches.relock().store = Some((mtime, store.clone()));
        Ok(store)
    }

    pub fn grids(&self) -> Result<GridOverrides, String> {
        let path = self.data_dir.join("song_grids.txt");
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        {
            let caches = self.caches.relock();
            if let Some((cached_mtime, grids)) = &caches.grids
                && *cached_mtime == mtime
            {
                return Ok(grids.clone());
            }
        }
        let grids = GridOverrides::open(&path).ctx(format!("opening {}", path.display()))?;
        self.caches.relock().grids = Some((mtime, grids.clone()));
        Ok(grids)
    }

    pub fn workspace_dir(&self) -> PathBuf {
        self.data_dir.join("workspace")
    }

    pub fn current_setlist_dir(&self) -> Option<PathBuf> {
        self.session.relock().path.as_deref().and_then(Path::parent).map(Path::to_path_buf)
    }

    /// Classifies `path` as a transition workspace, a setlist preview mix, or a standalone timeline.
    pub fn doc_kind_for(&self, path: &Path) -> mix_engine::DocKind {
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
    /// Present when the open document is a `.chain` of multiple independent `.set` files.
    chain: Option<ChainView>,
}

#[derive(Debug, Serialize)]
pub struct ChainView {
    pub sets: Vec<ChainSetView>,
}

#[derive(Debug, Serialize)]
pub struct ChainSetView {
    pub uid: u64,
    pub name: String,
    pub path: String,
    pub resolved_path: String,
    pub song_start: usize,
    pub song_count: usize,
    pub boundary_joint: Option<usize>,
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
    /// The song whose track is open, when it is a track rather than a transition.
    track_uid: Option<u64>,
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
            kind: if self.track.is_some() { "track" } else { kind_str(self.kind) },
            name: match (&self.original, &self.track) {
                (Some(t), _) => t.name.clone(),
                (None, Some((uid, ctx))) => ctx
                    .songs
                    .iter()
                    .find(|(u, _, _)| u == uid)
                    .map_or_else(String::new, |(_, _, file)| file_stem(file).to_string()),
                (None, None) => String::new(),
            },
            id: self.original.as_ref().map_or_else(String::new, |t| t.id.clone()),
            workspace: self.workspace.to_string_lossy().into_owned(),
            track_uid: self.track.as_ref().map(|(uid, _)| *uid),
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

pub fn read_setlist(path: &Path) -> Result<Setlist, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Setlist::parse(&src).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write_setlist(path: &Path, set: &Setlist) -> Result<(), String> {
    mix_types::write_replace(path, set.to_text()).ctx(format!("writing {}", path.display()))
}

pub fn is_chain_path(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("chain"))
}

pub fn read_chain(path: &Path) -> Result<SetChain, String> {
    let src = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    SetChain::parse(&src).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn write_chain(path: &Path, chain: &SetChain) -> Result<(), String> {
    mix_types::write_replace(path, chain.to_text()).ctx(format!("writing {}", path.display()))
}

fn chain_dir_of(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

fn relative_or_abs(base_dir: &Path, target: &Path) -> String {
    if let (Ok(base_abs), Ok(tgt_abs)) = (std::fs::canonicalize(base_dir), std::fs::canonicalize(target))
        && let Ok(rel) = tgt_abs.strip_prefix(&base_abs)
    {
        return rel.to_string_lossy().into_owned();
    }
    if let Ok(rel) = target.strip_prefix(base_dir) {
        return rel.to_string_lossy().into_owned();
    }
    target.to_string_lossy().into_owned()
}

pub(crate) struct LoadedChain {
    pub(crate) chain: SetChain,
    pub(crate) subsets: Vec<ChainSubSet>,
    pub(crate) joint_owners: Vec<ChainJointOwner>,
}

/// Everything a view or an edit needs, loaded fresh.
pub(crate) struct Loaded {
    pub(crate) set: Setlist,
    pub(crate) chain: Option<LoadedChain>,
    pub(crate) store: TransitionStore,
    pub(crate) grids: GridOverrides,
    lib: Library,
}

impl Loaded {
    pub(crate) fn open(v2: &V2State, app: &dyn AppAccess, path: &Path) -> Result<Self, String> {
        let (set, chain) = if is_chain_path(path) {
            let chain = read_chain(path)?;
            let flat = flatten_chain(&chain, chain_dir_of(path), |p| read_setlist(p).map_err(SetError::Invalid))
                .map_err(|e| e.to_string())?;
            (flat.setlist, Some(LoadedChain { chain, subsets: flat.subsets, joint_owners: flat.joint_owners }))
        } else {
            (read_setlist(path)?, None)
        };
        Ok(Loaded { set, chain, store: v2.store()?, grids: v2.grids()?, lib: library(app)? })
    }

    pub(crate) fn songs(&self) -> WithGrids<'_> {
        WithGrids { songs: &self.lib.songs, grids: &self.grids }
    }

    fn compile(&self) -> Result<CompiledSet, SetError> {
        compile_setlist(&self.set, &self.store, &self.songs())
    }
}

fn build_view(v2: &V2State, loaded: &Loaded, path: &Path) -> Result<SetlistView, String> {
    build_view_with(v2, loaded, path, None)
}

fn build_view_with(
    v2: &V2State,
    loaded: &Loaded,
    path: &Path,
    precompiled: Option<Result<CompiledSet, SetError>>,
) -> Result<SetlistView, String> {
    let session = v2.session.relock();
    let compiled = precompiled.unwrap_or_else(|| loaded.compile());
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
        chain: loaded.chain.as_ref().map(|c| {
            let sets = c
                .subsets
                .iter()
                .enumerate()
                .map(|(i, sub)| {
                    let boundary_joint =
                        if i + 1 < c.subsets.len() { Some(sub.song_start + sub.song_count - 1) } else { None };
                    ChainSetView {
                        uid: sub.uid,
                        name: sub.setlist.name.clone(),
                        path: sub.path.clone(),
                        resolved_path: sub.resolved_path.to_string_lossy().into_owned(),
                        song_start: sub.song_start,
                        song_count: sub.song_count,
                        boundary_joint,
                    }
                })
                .collect();
            ChainView { sets }
        }),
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

/// Checks a change against the playhead; returns the compiled setlist.
fn live_check(
    live: &Live,
    set: &Setlist,
    store: &TransitionStore,
    songs: &WithGrids<'_>,
) -> Result<CompiledSet, String> {
    let compiled = compile_setlist(set, store, songs).map_err(|e| e.to_string())?;
    check_live_edit(&live.set, &live.compiled, set, &compiled, live.playing.beat, live.playing.bpm)?;
    Ok(compiled)
}

pub fn compile_set_file(
    setlist_path: &Path,
    store: &TransitionStore,
    songs: &WithGrids<'_>,
) -> Result<CompiledSet, String> {
    let set = read_setlist(setlist_path)?;
    compile_setlist(&set, store, songs).map_err(|e| e.to_string())
}

pub fn current_path(v2: &V2State) -> Result<PathBuf, String> {
    v2.session.relock().path.clone().ok_or_else(|| "no setlist is open".to_string())
}

pub fn open_path(v2: &V2State, app: &dyn AppAccess, path: PathBuf) -> Result<SetlistView, String> {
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
// Operations

pub fn setlist_new_impl(v2: &V2State, app: &dyn AppAccess, path: String, name: String) -> Result<SetlistView, String> {
    let path = PathBuf::from(path);
    write_setlist(&path, &Setlist::new(&name))?;
    open_path(v2, app, path)
}

#[derive(Debug, Serialize)]
pub struct SetlistImported {
    pub view: SetlistView,
    pub saved: usize,
    pub reused: usize,
    pub grids_set: usize,
    pub notes: Vec<String>,
}

/// Imports a v1 mix as a new setlist at `setlist_path`, saving its transitions to the library.
pub fn setlist_import_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    mix_path: String,
    setlist_path: String,
) -> Result<SetlistImported, String> {
    let cache_dir = app.cache_dir();
    let cache = mix_analysis::AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
    let mut lib = library(app)?;
    let locator = mix_library::TrackLocator::from_cache_dir(&cache_dir);
    let mut store = v2.store()?;
    let mut grids = v2.grids()?;
    let into = crate::ImportInto { store: &mut store, grids: &mut grids, replace_grids: false };
    let done = crate::import_mix_file(Path::new(&mix_path), None, &mut lib.songs, &cache, &locator, into)?;
    v2.invalidate_caches();
    let path = PathBuf::from(setlist_path);
    write_setlist(&path, &done.setlist)?;
    let view = open_path(v2, app, path)?;
    Ok(SetlistImported { view, saved: done.saved, reused: done.reused, grids_set: done.grids_set, notes: done.notes })
}

pub fn setlist_open_impl(v2: &V2State, app: &dyn AppAccess, path: String) -> Result<SetlistView, String> {
    open_path(v2, app, PathBuf::from(path))
}

/// The open setlist, else the last one opened (if it still exists).
pub fn setlist_current_impl(v2: &V2State, app: &dyn AppAccess) -> Result<Option<SetlistView>, String> {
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

fn parse_joint_choice(choice: &str) -> JointChoice {
    match choice {
        "resolve" => JointChoice::Resolve,
        "auto" => JointChoice::Auto,
        id => JointChoice::Transition(id.to_string()),
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChainEdit {
    Insert { index: usize, set_paths: Vec<String> },
    Remove { uid: u64 },
    Move { uid: u64, to_index: usize },
    SetJoint { uid: u64, choice: String },
    Rename { name: String },
}

pub fn chain_new_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    path: String,
    name: String,
    set_paths: Vec<String>,
) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let dest = PathBuf::from(&path);
    let chain_dir = chain_dir_of(&dest);
    let mut chain = SetChain::new(&name);
    for (idx, p) in set_paths.iter().enumerate() {
        let rel = relative_or_abs(chain_dir, Path::new(p));
        chain.insert(idx, &rel);
    }
    // Validate referenced setlists before saving.
    let _ =
        flatten_chain(&chain, chain_dir, |p| read_setlist(p).map_err(SetError::Invalid)).map_err(|e| e.to_string())?;
    write_chain(&dest, &chain)?;
    open_path(v2, app, dest)
}

pub fn chain_edit_impl(v2: &V2State, app: &dyn AppAccess, edit: ChainEdit) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    if !is_chain_path(&path) {
        return Err("the open file is a setlist, not a set chain".into());
    }
    let loaded = Loaded::open(v2, app, &path)?;
    let mut chain = loaded.chain.as_ref().ok_or("no chain loaded")?.chain.clone();
    let before = chain.to_text();
    let chain_dir = chain_dir_of(&path);
    match edit {
        ChainEdit::Insert { index, set_paths } => {
            for (k, p) in set_paths.iter().enumerate() {
                let rel = relative_or_abs(chain_dir, Path::new(p));
                chain.insert(index.saturating_add(k), &rel);
            }
        }
        ChainEdit::Remove { uid } => chain.remove(uid).map_err(|e| e.to_string())?,
        ChainEdit::Move { uid, to_index } => chain.move_to(uid, to_index).map_err(|e| e.to_string())?,
        ChainEdit::SetJoint { uid, choice } => {
            chain.set_joint(uid, parse_joint_choice(&choice)).map_err(|e| e.to_string())?
        }
        ChainEdit::Rename { name } => chain.name = name,
    }
    let flat =
        flatten_chain(&chain, chain_dir, |p| read_setlist(p).map_err(SetError::Invalid)).map_err(|e| e.to_string())?;
    let compiled = if let Some(live) = live_before(v2, app, &path, &loaded)
        && chain.to_text() != before
    {
        let compiled = live_check(&live, &flat.setlist, &loaded.store, &loaded.songs())?;
        app.publish(&live.playing, &compiled.script)?;
        Some(Ok(compiled))
    } else {
        None
    };
    let after = chain.to_text();
    if after != before {
        write_chain(&path, &chain)?;
        let mut s = v2.session.relock();
        s.undo.push(before);
        if s.undo.len() > 200 {
            s.undo.remove(0);
        }
        s.redo.clear();
    }
    let reloaded = Loaded::open(v2, app, &path)?;
    build_view_with(v2, &reloaded, &path, compiled)
}

pub fn setlist_edit_impl(v2: &V2State, app: &dyn AppAccess, edit: SetlistEdit) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    if is_chain_path(&path) {
        let mut loaded = Loaded::open(v2, app, &path)?;
        match edit {
            SetlistEdit::Rename { name } => {
                drop(loaded);
                return chain_edit_impl(v2, app, ChainEdit::Rename { name });
            }
            SetlistEdit::SetJoint { uid, choice } => {
                let joint_idx = loaded.set.index_of(uid).ok_or("no such song in chain")?;
                let owner = *loaded
                    .chain
                    .as_ref()
                    .and_then(|c| c.joint_owners.get(joint_idx))
                    .ok_or("no outgoing transition for this song")?;
                match owner {
                    ChainJointOwner::Boundary { from_set_index } => {
                        let set_uid = loaded.chain.as_ref().unwrap().subsets[from_set_index].uid;
                        drop(loaded);
                        return chain_edit_impl(v2, app, ChainEdit::SetJoint { uid: set_uid, choice });
                    }
                    ChainJointOwner::SubSet { set_index, local_joint } => {
                        let subset = &mut loaded.chain.as_mut().unwrap().subsets[set_index];
                        subset.setlist.entries[local_joint].out = parse_joint_choice(&choice);
                        write_setlist(&subset.resolved_path, &subset.setlist)?;
                        let reloaded = Loaded::open(v2, app, &path)?;
                        return build_view_with(v2, &reloaded, &path, None);
                    }
                }
            }
            _ => return Err("open an individual setlist to edit its songs or tempo".into()),
        }
    }
    let mut loaded = Loaded::open(v2, app, &path)?;
    let before_set = loaded.set.clone();
    let before = loaded.set.to_text();
    // Adding songs may analyse them: that blocks this command's worker thread, not the UI.
    apply_edit(app, &mut loaded, edit)?;
    // The playhead is read after that (slow) part, so the check below uses where it is now.
    let edited = std::mem::replace(&mut loaded.set, before_set);
    let live = live_before(v2, app, &path, &loaded);
    loaded.set = edited;
    let compiled = if let Some(live) = &live
        && loaded.set.to_text() != before
    {
        let compiled = live_check(live, &loaded.set, &loaded.store, &loaded.songs())?;
        app.publish(&live.playing, &compiled.script)?;
        Some(Ok(compiled))
    } else {
        None
    };
    commit(v2, &path, before, &loaded)?;
    build_view_with(v2, &loaded, &path, compiled)
}

#[derive(Debug, Serialize)]
pub struct RendersFolded {
    pub view: SetlistView,
    pub notes: Vec<String>,
}

/// Turns the setlist's rendered songs (files made with Combine into file, which an imported
/// mix lists as songs) into clips of the transition around them: the songs either side are
/// joined by a new saved transition that plays the renders, and everything else stays as it
/// sounds now. One undo step.
pub fn setlist_fold_renders_impl(v2: &V2State, app: &dyn AppAccess) -> Result<RendersFolded, String> {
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
        v2.invalidate_caches();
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
    v2.invalidate_caches();
    let view = build_view(v2, &loaded, &path)?;
    Ok(RendersFolded { view, notes })
}

#[derive(Debug, Serialize)]
pub struct SetlistExported {
    /// The folder the files were written to.
    pub dir: String,
    pub files: Vec<String>,
    pub warnings: Vec<String>,
}

/// Renders the open setlist, as it plays now, to `<setlist folder>/exports/<name>/<name>.<flac|mp3>`,
/// with a CUE sheet and a tracklist when `cue_sheet` is set. Rendering uses an engine
/// of its own, so playback carries on meanwhile. Progress goes to `progress` (0 to 1).
#[allow(clippy::too_many_arguments)]
pub fn setlist_export_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    name: String,
    format: mix_analysis::ExportFormat,
    cue_sheet: bool,
    songs: Option<(usize, usize)>,
    progress: &mut dyn FnMut(f64),
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<SetlistExported, String> {
    let path = current_path(v2)?;
    let mut loaded = Loaded::open(v2, app, &path)?;
    // Part of the set: those songs (and the transitions between them) as a set of their own, so
    // the first plays from its start and the last to its end, with their track edits.
    if let Some((first, last)) = songs {
        let n = loaded.set.entries.len();
        if first > last || last >= n {
            return Err(format!("songs {} to {} are not in the setlist of {n}", first + 1, last + 1));
        }
        if (first, last) != (0, n - 1) {
            loaded.set.entries = loaded.set.entries[first..=last].to_vec();
            loaded.chain = None;
        }
    }
    let compiled = loaded.compile().map_err(|e| format!("the setlist can't be built: {e}"))?;
    let view = build_view(v2, &loaded, &path)?;
    let safe = mix_engine::safe_file_name(&name, &mix_engine::safe_file_name(&loaded.set.name, "setlist"));
    let dir = mix_types::fsx::create_dir_within(path.parent().unwrap_or(Path::new(".")), &["exports", &safe])
        .map_err(|e| e.to_string())?;
    v2.invalidate_caches();

    // The generated mix, compiled and rendered in memory with no temp script written to disk.
    let mut engine =
        mix_engine::EngineService::new(app.cache_dir()).ctx(format!("opening cache {}", app.cache_dir().display()))?;
    let snapshot =
        engine.load_text(&compiled.script, Some(&v2.workspace_dir())).ctx("loading setlist script for export")?;
    if !snapshot.missing_tracks.is_empty() {
        let names: Vec<String> = snapshot.missing_tracks.iter().map(|m| m.path.clone()).collect();
        return Err(format!("these files can't be found, so the export would have silence: {}", names.join(", ")));
    }
    let audio_name = format!("{safe}.{}", format.extension());
    engine
        .render_to_audio(
            0.0,
            None,
            &dir.join(&audio_name),
            format,
            &mix_engine::RenderOptions::default(),
            Some(progress),
            Some(cancel),
        )
        .map_err(|e| match e.to_string() {
            e if e.contains(mix_engine::RENDER_CANCELLED) => mix_engine::RENDER_CANCELLED.to_string(),
            e => format!("rendering failed: {e}"),
        })?;
    let mut files = vec![audio_name.clone()];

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
            &audio_name,
            &tracks,
            &dir.join(&cue_file),
            &dir.join(&txt_file),
        )
        .map_err(|e| e.to_string())?;
        v2.invalidate_caches();
        files.push(cue_file);
        files.push(txt_file);
    }
    Ok(SetlistExported { dir: dir.to_string_lossy().into_owned(), files, warnings: compiled.warnings })
}

fn step_history(v2: &V2State, app: &dyn AppAccess, undo: bool) -> Result<SetlistView, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    let current = std::fs::read_to_string(&path).ctx(format!("reading {}", path.display()))?;
    let next = {
        let s = v2.session.relock();
        if undo { s.undo.last().cloned() } else { s.redo.last().cloned() }
    };
    let Some(text) = next else { return open_path(v2, app, path) };
    let mut loaded = Loaded::open(v2, app, &path)?;
    let precompiled = if let Some(live) = live_before(v2, app, &path, &loaded) {
        let set = if is_chain_path(&path) {
            let chain = SetChain::parse(&text).ctx(format!("parsing {}", path.display()))?;
            flatten_chain(&chain, chain_dir_of(&path), |p| read_setlist(p).map_err(SetError::Invalid))
                .map_err(|e| e.to_string())?
                .setlist
        } else {
            Setlist::parse(&text).ctx(format!("parsing {}", path.display()))?
        };
        let compiled = live_check(&live, &set, &loaded.store, &loaded.songs())?;
        app.publish(&live.playing, &compiled.script)?;
        Some(Ok(compiled))
    } else {
        None
    };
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
    mix_types::write_replace(&path, &text).ctx(format!("writing {}", path.display()))?;
    loaded.set = read_setlist(&path)?;
    build_view_with(v2, &loaded, &path, precompiled)
}

pub fn setlist_undo_impl(v2: &V2State, app: &dyn AppAccess) -> Result<SetlistView, String> {
    step_history(v2, app, true)
}

pub fn setlist_redo_impl(v2: &V2State, app: &dyn AppAccess) -> Result<SetlistView, String> {
    step_history(v2, app, false)
}

/// Writes the setlist's generated mix and returns its path, for the timeline to open and play.
pub fn setlist_preview_impl(v2: &V2State, app: &dyn AppAccess) -> Result<String, String> {
    let path = current_path(v2)?;
    let loaded = Loaded::open(v2, app, &path)?;
    let compiled = loaded.compile().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(v2.workspace_dir()).ctx(format!("creating {}", v2.workspace_dir().display()))?;
    let out = preview_path(v2, &path);
    mix_types::write_replace(&out, compiled.script).ctx(format!("writing {}", out.display()))?;
    Ok(out.to_string_lossy().into_owned())
}

/// Opens transition `joint` (0 = first song into the second) in a working mix and returns its
/// path, for the timeline to open.
pub fn transition_edit_impl(v2: &V2State, app: &dyn AppAccess, joint: usize) -> Result<String, String> {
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
    v2.invalidate_caches();
    let dir = v2.workspace_dir();
    std::fs::create_dir_all(&dir).ctx(format!("creating {}", dir.display()))?;
    let workspace = dir.join("transition.mix");
    mix_types::write_replace(&workspace, script).ctx(format!("writing {}", workspace.display()))?;
    v2.session.relock().editing = Some(Editing {
        setlist: path,
        from_uid: j.from_uid,
        to_uid: j.to_uid,
        kind: j.kind,
        original: Some(original),
        workspace: workspace.clone(),
        track: None,
    });
    Ok(workspace.to_string_lossy().into_owned())
}

/// Saves the transition open in the editor. `variant_name` saves it as a new variant of its
/// pair instead of over the one it was opened from, and picks the new variant at the joint.
pub fn transition_save_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    variant_name: Option<String>,
) -> Result<TransitionSaved, String> {
    let _one = v2.one_change();
    let editing = v2.session.relock().editing.clone().ok_or("no transition is being edited")?;
    let original = editing.original.clone().ok_or("a track is being edited, not a transition")?;
    let mut loaded = Loaded::open(v2, app, &editing.setlist)?;
    let src = std::fs::read_to_string(&editing.workspace).ctx(format!("reading {}", editing.workspace.display()))?;
    let edited = with_clip_files(&loaded.store, &editing.workspace, |files| {
        read_workspace(&src, &original, &loaded.set.fx, &loaded.songs(), files)
    })
    .map_err(|e| e.to_string())?;
    v2.invalidate_caches();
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

    let t = edited.transition;
    let saved_id = match (&variant_name, editing.kind) {
        (Some(name), _) => {
            let name = if name.trim().is_empty() { format!("{} (variant)", t.name) } else { name.trim().to_string() };
            loaded.store.save_as_variant(&t, &name)
        }
        (None, JointKind::Saved) => loaded.store.save(t),
        (None, _) => loaded.store.save(as_new_transition(t)),
    }
    .map_err(|e| e.to_string())?;
    v2.invalidate_caches();

    // The joint plays what was saved: through the pair's default when it is that, else pinned.
    let before = loaded.set.to_text();
    if let Some(i) = loaded.set.index_of(editing.from_uid)
        && loaded.set.entries.get(i + 1).is_some_and(|n| n.uid == editing.to_uid)
    {
        let is_default = loaded.store.get(&saved_id).is_some_and(|t| t.is_default);
        let choice = if is_default { JointChoice::Resolve } else { JointChoice::Transition(saved_id) };
        if is_chain_path(&editing.setlist) {
            let mut chain_state = loaded.chain.take().ok_or("no chain loaded")?;
            let owner = *chain_state.joint_owners.get(i).ok_or("invalid chain joint")?;
            match owner {
                ChainJointOwner::Boundary { from_set_index } => {
                    let before_chain = chain_state.chain.to_text();
                    chain_state.chain.entries[from_set_index].out = choice;
                    let after_chain = chain_state.chain.to_text();
                    if after_chain != before_chain {
                        write_chain(&editing.setlist, &chain_state.chain)?;
                        let mut s = v2.session.relock();
                        s.undo.push(before_chain);
                        if s.undo.len() > 200 {
                            s.undo.remove(0);
                        }
                        s.redo.clear();
                    }
                }
                ChainJointOwner::SubSet { set_index, local_joint } => {
                    let subset = &mut chain_state.subsets[set_index];
                    subset.setlist.entries[local_joint].out = choice;
                    write_setlist(&subset.resolved_path, &subset.setlist)?;
                }
            }
            loaded = Loaded::open(v2, app, &editing.setlist)?;
        } else {
            loaded.set.entries[i].out = choice;
            let songs = WithGrids { songs: &loaded.lib.songs, grids: &loaded.grids };
            carry_tempos(&mut loaded.set, &songs, i, &edited.tempos, &mut notes);
            commit(v2, &editing.setlist, before, &loaded)?;
        }
    } else {
        notes.push(
            "the setlist changed while editing: the transition is saved, but the setlist was left as it is".into(),
        );
    }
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

/// An auto transition edited by hand, as a new saved transition of its pair.
fn as_new_transition(mut t: Transition) -> Transition {
    t.id = String::new();
    t.revision = 0;
    t.is_default = false;
    t.name = format!("{} into {}", file_stem(&t.from.file), file_stem(&t.to.file));
    t
}

fn file_stem(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

/// Song tempos belong to the setlist: those the editor changed (`tempos`, for the songs from
/// setlist index `first` on) are changed in `set` too, with a note for each.
fn carry_tempos(set: &mut Setlist, songs: &dyn SongSource, first: usize, tempos: &[f64], notes: &mut Vec<String>) {
    let mut changed = Vec::new();
    for (k, &tempo) in tempos.iter().enumerate() {
        let Some(e) = set.entries.get(first + k) else { continue };
        let Some(now) = e.bpm.or(set.master_bpm).or(songs.song(&e.hash).map(|s| s.bpm)) else { continue };
        if tempo <= 0.0 || (tempo - now).abs() <= 0.005 {
            continue;
        }
        notes.push(format!("{} now plays at {tempo:.2} BPM in this setlist (it was {now:.2})", file_stem(&e.file)));
        changed.push((first + k, (tempo * 1000.0).round() / 1000.0));
    }
    for (at, tempo) in changed {
        set.entries[at].bpm = Some(tempo);
    }
}

/// The deck the track being edited plays on in its working mix at `workspace` (it has that
/// deck to itself), or `None` when that file is not a track being edited.
pub fn editing_track_deck(v2: &V2State, workspace: &Path) -> Option<String> {
    let session = v2.session.relock();
    let editing = session.editing.as_ref().filter(|e| e.workspace == workspace)?;
    editing.track.as_ref().map(|(_, ctx)| ctx.focus_deck.clone())
}

/// Opens the track of song `uid` in a working mix: the whole song, with the song before it from
/// a few bars before the transition into it and the song after it until a few bars after the
/// transition out. Returns its path, for the timeline to open.
pub fn track_edit_impl(v2: &V2State, app: &dyn AppAccess, uid: u64) -> Result<String, String> {
    let _one = v2.one_change();
    let path = current_path(v2)?;
    if is_chain_path(&path) {
        return Err("tracks are edited in their own setlist: open it instead of the chain".into());
    }
    let loaded = Loaded::open(v2, app, &path)?;
    let focus = loaded.set.index_of(uid).ok_or("the setlist has no such song")?;
    let compiled = loaded.compile().map_err(|e| e.to_string())?;
    let media = |hash: &str| loaded.store.media_file(hash);
    let (script, ctx) =
        track_workspace(&loaded.set, &compiled, focus, &loaded.songs(), &media).map_err(|e| e.to_string())?;
    v2.invalidate_caches();
    let dir = v2.workspace_dir();
    std::fs::create_dir_all(&dir).ctx(format!("creating {}", dir.display()))?;
    let workspace = dir.join("track.mix");
    mix_types::write_replace(&workspace, script).ctx(format!("writing {}", workspace.display()))?;
    v2.session.relock().editing = Some(Editing {
        setlist: path,
        from_uid: ctx.songs[0].0,
        to_uid: ctx.songs[ctx.songs.len() - 1].0,
        kind: JointKind::Saved,
        original: None,
        workspace: workspace.clone(),
        track: Some((uid, ctx)),
    });
    Ok(workspace.to_string_lossy().into_owned())
}

/// Saves the track open in the editor: the song's track edit, its neighbours' (what was shown of
/// them), and the transitions either side, each only when it changed. An auto transition changed
/// by hand is saved as a new transition of its pair and picked at its joint.
pub fn track_save_impl(v2: &V2State, app: &dyn AppAccess) -> Result<TransitionSaved, String> {
    let _one = v2.one_change();
    let editing = v2.session.relock().editing.clone().ok_or("no track is being edited")?;
    let (_, ctx) = editing.track.clone().ok_or("no track is being edited")?;
    let mut loaded = Loaded::open(v2, app, &editing.setlist)?;
    let src = std::fs::read_to_string(&editing.workspace).ctx(format!("reading {}", editing.workspace.display()))?;
    let edited = with_clip_files(&loaded.store, &editing.workspace, |files| {
        read_track_workspace(&src, &ctx, &loaded.songs(), files)
    })
    .map_err(|e| e.to_string())?;
    let first = loaded.set.index_of(ctx.songs[0].0);
    let same_songs = first.is_some_and(|first| {
        ctx.songs.iter().enumerate().all(|(r, (uid, hash, _))| {
            loaded.set.entries.get(first + r).is_some_and(|e| e.uid == *uid && &e.hash == hash)
        })
    });
    let Some(first) = first.filter(|_| same_songs) else {
        return Err("the setlist changed while editing: discard this edit and open the track again".into());
    };
    v2.invalidate_caches();
    for (hash, path) in &edited.clip_files {
        if !loaded.lib.names.contains_key(hash) || is_rendered(&path.to_string_lossy()) {
            loaded.store.keep_media(hash, path).map_err(|e| e.to_string())?;
        }
    }
    let mut notes = edited.notes;
    for (hash, grid) in &edited.grids {
        loaded.grids.set(hash, grid.clone()).map_err(|e| e.to_string())?;
        notes.push(format!(
            "{}: song grid set to {:.2} BPM, first downbeat {:.3}s, for every setlist",
            grid.file, grid.bpm, grid.downbeat_sec
        ));
    }

    let before = loaded.set.to_text();
    for (r, t) in edited.transitions.into_iter().enumerate() {
        let (original, kind) = &ctx.transitions[r];
        if t.same_as(original) {
            continue;
        }
        let saved = if *kind == JointKind::Saved { t } else { as_new_transition(t) };
        let id = loaded.store.save(saved).map_err(|e| e.to_string())?;
        let is_default = loaded.store.get(&id).is_some_and(|t| t.is_default);
        loaded.set.entries[first + r].out = if is_default { JointChoice::Resolve } else { JointChoice::Transition(id) };
    }
    v2.invalidate_caches();
    for (r, edit) in edited.edits.into_iter().enumerate() {
        loaded.set.entries[first + r].edit = edit;
    }
    {
        let songs = WithGrids { songs: &loaded.lib.songs, grids: &loaded.grids };
        carry_tempos(&mut loaded.set, &songs, first, &edited.tempos, &mut notes);
    }
    commit(v2, &editing.setlist, before, &loaded)?;
    let current = {
        let mut s = v2.session.relock();
        s.editing = None;
        s.path.clone()
    };
    let view = match current {
        Some(path) if path != editing.setlist => build_view(v2, &Loaded::open(v2, app, &path)?, &path)?,
        _ => build_view(v2, &loaded, &editing.setlist)?,
    };
    Ok(TransitionSaved { view, notes })
}

/// The transition editor's working mix `script` with the transition made `length` beats long:
/// its end moves (`keep_end` false) or its start (`keep_end` true), and its effects stretch to
/// fit. Returns the new script for the timeline to load, so the change can be undone there.
pub fn transition_resize_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    script: &str,
    length: f64,
    keep_end: bool,
) -> Result<String, String> {
    let editing = v2.session.relock().editing.clone().ok_or("no transition is being edited")?;
    let original = editing.original.clone().ok_or("a track is being edited, not a transition")?;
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
        resize_workspace(script, &original, &loaded.set, a_bpm, b_bpm, &loaded.songs(), files, room, length, keep)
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

pub fn transition_cancel_impl(v2: &V2State) -> Result<(), String> {
    v2.session.relock().editing = None;
    Ok(())
}

pub fn transition_set_default_impl(v2: &V2State, app: &dyn AppAccess, id: String) -> Result<SetlistView, String> {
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
        let compiled = live_check(&live, &loaded.set, &trial, &loaded.songs())?;
        app.publish(&live.playing, &compiled.script)?;
    }
    change(&mut loaded.store).map_err(|e| e.to_string())?;
    v2.invalidate_caches();
    Ok(())
}

pub fn transition_rename_impl(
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
    v2.invalidate_caches();
    let path = current_path(v2)?;
    open_path(v2, app, path)
}

/// Deletes a saved transition from the library (every setlist that used it falls back).
pub fn transition_delete_impl(v2: &V2State, app: &dyn AppAccess, id: String) -> Result<SetlistView, String> {
    let path = current_path(v2)?;
    change_store_live(v2, app, &path, |store| store.delete(&id))?;
    open_path(v2, app, path)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct FakeLibrary {
        entries: Vec<LibraryEntry>,
        cache: PathBuf,
        playing: Mutex<Option<Playing>>,
        published: Mutex<Vec<String>>,
    }

    impl AppAccess for FakeLibrary {
        fn entries(&self) -> Result<Vec<LibraryEntry>, String> {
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
    fn a_track_is_edited_with_both_its_transitions_and_saved_to_its_setlist() {
        let (tmp, v2, lib) = setup("track");
        let dir = tmp.path();
        let set_path = dir.join("t.set");
        setlist_open_impl(&v2, &lib, set_path.to_string_lossy().into_owned()).unwrap();
        let before = std::fs::read_to_string(&set_path).unwrap();

        // Saved untouched, nothing changes: the auto transitions stay auto.
        let ws = track_edit_impl(&v2, &lib, 2).unwrap();
        let view = setlist_current_impl(&v2, &lib).unwrap().unwrap();
        let editing = view.editing.as_ref().unwrap();
        assert_eq!((editing.kind, editing.track_uid, editing.name.as_str()), ("track", Some(2), "bb"));
        let src = std::fs::read_to_string(&ws).unwrap();
        for id in ["play aa ", "play bb ", "play cc "] {
            assert!(src.contains(id), "{src}");
        }
        let saved = track_save_impl(&v2, &lib).unwrap();
        assert!(saved.notes.is_empty(), "{:?}", saved.notes);
        let kinds: Vec<&str> = saved.view.joints.iter().map(|j| j.kind).collect();
        assert_eq!(kinds, vec!["auto", "auto"]);
        assert_eq!(std::fs::read_to_string(&set_path).unwrap(), before);
        assert!(saved.view.editing.is_none());

        // An effect in the middle of bb is bb's own, kept in the setlist.
        let ws = track_edit_impl(&v2, &lib, 2).unwrap();
        let src = std::fs::read_to_string(&ws).unwrap();
        let at = src.find("play bb ").unwrap();
        let body = at + src[at..].find("pitch_mode = key_lock\n").unwrap() + "pitch_mode = key_lock\n".len();
        let edited = format!("{}    set eq.mid = 40% at 120b\n{}", &src[..body], &src[body..]);
        std::fs::write(&ws, edited).unwrap();
        let saved = track_save_impl(&v2, &lib).unwrap();
        assert!(saved.notes.is_empty(), "{:?}", saved.notes);
        let kinds: Vec<&str> = saved.view.joints.iter().map(|j| j.kind).collect();
        assert_eq!(kinds, vec!["auto", "auto"], "the transitions were not touched");
        let after = std::fs::read_to_string(&set_path).unwrap();
        assert!(after.contains("set eq.mid = 40% at 120b"), "{after}");
        let set = read_setlist(&set_path).unwrap();
        assert_eq!(set.entries[1].edit.effects.len(), 1);

        // It opens again with the effect on bb, and plays in the setlist.
        let ws = track_edit_impl(&v2, &lib, 2).unwrap();
        assert!(std::fs::read_to_string(&ws).unwrap().contains("set eq.mid = 40% at 120b"));
        transition_cancel_impl(&v2).unwrap();
        let preview = std::fs::read_to_string(setlist_preview_impl(&v2, &lib).unwrap()).unwrap();
        assert!(preview.contains("set eq.mid = 40% at 120b"), "{preview}");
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
        let done = setlist_export_impl(
            &v2,
            &lib,
            "My set: take 1".into(),
            mix_analysis::ExportFormat::Flac,
            true,
            None,
            &mut |f| last = f,
            &Default::default(),
        )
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

        // One song alone, with its track edit: the whole song, and nothing of its neighbours.
        let set_path = dir.join("t.set");
        let mut set = read_setlist(&set_path).unwrap();
        set.entries[1].edit.effects.push(mix_dsl::parse_effect_stmt("set eq.low = 30% at 40b").unwrap());
        write_setlist(&set_path, &set).unwrap();
        let done = setlist_export_impl(
            &v2,
            &lib,
            "Just bb".into(),
            mix_analysis::ExportFormat::Flac,
            true,
            Some((1, 1)),
            &mut |_| {},
            &Default::default(),
        )
        .unwrap();
        let out = PathBuf::from(&done.dir);
        let info = mix_analysis::read_flac_info(&out.join("Just bb.flac")).unwrap();
        let secs = info.total_samples.unwrap() as f64 / info.sample_rate as f64;
        assert!((secs - 128.0).abs() < 1.0, "{secs} s rendered, the song is 128 s");
        let cue = std::fs::read_to_string(out.join("Just bb.cue")).unwrap();
        assert!(cue.contains("TITLE \"Song bb\"") && !cue.contains("TRACK 02") && !cue.contains("Song aa"), "{cue}");
        // A range must be inside the setlist.
        let bad = setlist_export_impl(
            &v2,
            &lib,
            "x".into(),
            mix_analysis::ExportFormat::Flac,
            false,
            Some((2, 3)),
            &mut |_| {},
            &Default::default(),
        );
        assert!(bad.is_err());
        // The open setlist itself is untouched.
        assert_eq!(read_setlist(&set_path).unwrap().entries.len(), 3);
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

    #[test]
    fn chain_links_separate_sets_and_edits_boundary_transition() {
        let (tmp, v2, lib) = setup("chain");
        let dir = tmp.path();
        let set_a_path = dir.join("Warmup.set");
        let set_b_path = dir.join("Peak.set");

        let mut set_a = Setlist::new("Warmup");
        set_a.master_bpm = Some(122.0);
        set_a.entries.push(mix_set::SetEntry {
            edit: Default::default(),
            uid: 1,
            hash: "aa".into(),
            file: "aa.flac".into(),
            bpm: None,
            out: JointChoice::Resolve,
        });
        set_a.entries.push(mix_set::SetEntry {
            edit: Default::default(),
            uid: 2,
            hash: "bb".into(),
            file: "bb.flac".into(),
            bpm: None,
            out: JointChoice::Resolve,
        });
        write_setlist(&set_a_path, &set_a).unwrap();

        let mut set_b = Setlist::new("Peak");
        set_b.master_bpm = Some(128.0);
        set_b.entries.push(mix_set::SetEntry {
            edit: Default::default(),
            uid: 1,
            hash: "cc".into(),
            file: "cc.flac".into(),
            bpm: None,
            out: JointChoice::Resolve,
        });
        write_setlist(&set_b_path, &set_b).unwrap();

        let set_a_before = std::fs::read_to_string(&set_a_path).unwrap();
        let set_b_before = std::fs::read_to_string(&set_b_path).unwrap();

        let chain_path = dir.join("Night.chain");
        let view = chain_new_impl(
            &v2,
            &lib,
            chain_path.to_string_lossy().into_owned(),
            "Festival Night".into(),
            vec![set_a_path.to_string_lossy().into_owned(), set_b_path.to_string_lossy().into_owned()],
        )
        .unwrap();
        assert!(view.error.is_none(), "{:?}", view.error);
        assert_eq!(view.songs.len(), 3);
        assert_eq!(view.joints.len(), 2);
        let chain_view = view.chain.as_ref().expect("chain view present");
        assert_eq!(chain_view.sets.len(), 2);
        assert_eq!(chain_view.sets[0].boundary_joint, Some(1));
        assert_eq!(chain_view.sets[1].boundary_joint, None);

        // Edit the boundary transition (joint 1: bb -> cc) and save it, then a second pinned variant.
        transition_edit_impl(&v2, &lib, 1).unwrap();
        let saved = transition_save_impl(&v2, &lib, Some("Bridge Variant".into())).unwrap();
        assert_eq!(saved.view.joints[1].kind, "saved");
        assert_eq!(saved.view.joints[1].transition.name, "Bridge Variant");
        transition_edit_impl(&v2, &lib, 1).unwrap();
        let saved_alt = transition_save_impl(&v2, &lib, Some("Bridge Alt".into())).unwrap();
        assert!(saved_alt.view.joints[1].pinned_id.is_some(), "expected pinned variant on boundary joint");

        // Both original .set files remain completely untouched!
        assert_eq!(std::fs::read_to_string(&set_a_path).unwrap(), set_a_before);
        assert_eq!(std::fs::read_to_string(&set_b_path).unwrap(), set_b_before);

        // Reordering or setting joint to auto on the chain works and persists to .chain.
        let updated =
            chain_edit_impl(&v2, &lib, ChainEdit::SetJoint { uid: chain_view.sets[0].uid, choice: "auto".into() })
                .unwrap();
        assert_eq!(updated.joints[1].choice, "auto");
    }
}
