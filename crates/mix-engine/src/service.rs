use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mix_analysis::{AnalysisCache, PeakBucket, WaveformPeaks, encode_flac_24bit};
use mix_dsl::{AstPatch, apply_patch_with_mix, compile_script, parse_script};
use mix_stems::StemCache;
use mix_types::{CompiledMix, MixError, Relock, TrackAsset};
use serde::{Deserialize, Serialize};

use crate::metadata::export_metadata;
use crate::player::play_audio_blocking;
use crate::renderer::{
    DEFAULT_AUDIO_CACHE_BYTES, DEFAULT_MAX_CACHED_TRACKS, DecodedAudio, DecodedTrackStems, MixPlaybackEngine,
    RenderOptions, StemFailureHook, ensure_placed_tracks_stems_decoded, ensure_window_tracks_decoded,
    render_mix_range_with_stems,
};

/// What kind of document is currently loaded in [`EngineService`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DocKind {
    /// A standalone `.mix` project file.
    #[default]
    Timeline,
    /// A transition editor workspace created from a setlist.
    TransitionWorkspace,
    /// An in-memory or rendered setlist preview mix.
    SetPreview,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSnapshot {
    pub script_path: Option<PathBuf>,
    pub script_text: String,
    pub compiled: CompiledMix,
    #[serde(default)]
    pub doc_kind: DocKind,
    /// Monotonic document revision bumped on every load or compile for compare-and-swap updates.
    #[serde(default)]
    pub generation: u64,
    /// Tracks whose file is neither at its path nor in the library: they play silent.
    #[serde(default)]
    pub missing_tracks: Vec<MissingTrack>,
    /// Tracks whose file was not at its path and was found through the library instead.
    #[serde(default)]
    pub relocated_tracks: Vec<String>,
}

/// A track whose audio file could not be found.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MissingTrack {
    pub id: String,
    /// The path the script gives.
    pub path: String,
}

/// How far ahead of the playhead live playback decodes songs in the background.
pub const PREFETCH_LOOKAHEAD_SEC: f64 = 90.0;

/// Callback locating a missing audio file `(wanted_path, content_hash) -> Option<PathBuf>`.
pub type TrackLocatorFn = Arc<dyn Fn(&Path, Option<&str>) -> Option<PathBuf> + Send + Sync>;

/// Transport-agnostic backend service API used by `mix-cli` and the future Tauri GUI.
pub struct EngineService {
    cache: AnalysisCache,
    stem_cache: StemCache,
    peaks: std::sync::Mutex<HashMap<String, (PathBuf, WaveformPeaks)>>,
    decoded_tracks: Arc<std::sync::Mutex<HashMap<String, Arc<DecodedAudio>>>>,
    stems_decoded: Arc<std::sync::Mutex<HashMap<String, DecodedTrackStems>>>,
    script_path: Option<PathBuf>,
    script_text: String,
    compiled: Option<CompiledMix>,
    doc_kind: DocKind,
    generation: u64,
    live_mix: Arc<std::sync::RwLock<(u64, CompiledMix)>>,
    live_stems: Arc<std::sync::RwLock<(u64, HashMap<String, DecodedTrackStems>)>>,
    locator: Option<TrackLocatorFn>,
    missing_tracks: Vec<MissingTrack>,
    relocated_tracks: Vec<String>,
    on_stem_failure: Option<StemFailureHook>,
}

impl EngineService {
    pub fn new(cache_dir: PathBuf) -> Result<Self, MixError> {
        Self::with_locator(cache_dir, None)
    }

    pub fn with_locator(cache_dir: PathBuf, locator: Option<TrackLocatorFn>) -> Result<Self, MixError> {
        let stem_cache = StemCache::new(cache_dir.clone()).map_err(|e| MixError::DspInit(e.to_string()))?;
        Ok(Self {
            cache: AnalysisCache::new(cache_dir.clone())?,
            stem_cache,
            peaks: std::sync::Mutex::new(HashMap::new()),
            decoded_tracks: Arc::new(std::sync::Mutex::new(HashMap::new())),
            stems_decoded: Arc::new(std::sync::Mutex::new(HashMap::new())),
            script_path: None,
            script_text: String::new(),
            compiled: None,
            doc_kind: DocKind::Timeline,
            generation: 0,
            live_mix: Arc::new(std::sync::RwLock::new((0, CompiledMix::default()))),
            live_stems: Arc::new(std::sync::RwLock::new((0, HashMap::new()))),
            locator,
            missing_tracks: Vec::new(),
            relocated_tracks: Vec::new(),
            on_stem_failure: None,
        })
    }

    /// Reports songs whose cached stems turn out unreadable (they then play their full mix), so
    /// the library can mark their stems failed. Called without the engine's lock held where
    /// possible, never on an audio thread.
    pub fn set_stem_failure_hook(&mut self, hook: StemFailureHook) {
        self.on_stem_failure = Some(hook);
    }

    pub fn set_locator(&mut self, locator: Option<TrackLocatorFn>) {
        self.locator = locator;
    }

    /// Clears all cached track analysis entries (beatmarkers, BPM, peaks, metadata).
    pub fn clear_analysis_cache(&self) -> Result<usize, MixError> {
        self.cache.clear()
    }

    /// Returns the analyzer's detected native BPM for `track_id` (ignoring script overrides).
    pub fn detected_track_bpm(&self, track_id: &str) -> Result<f64, MixError> {
        let mix = self.compiled()?;
        let asset =
            mix.tracks.get(track_id).ok_or_else(|| MixError::DspProcess(format!("track '{track_id}' not found")))?;
        let analyzed = self.cache.load_or_analyze_meta(track_id.to_string(), &asset.path)?;
        Ok(analyzed.asset.beatgrid.bpm)
    }

    pub fn live_mix_handle(&self) -> Arc<std::sync::RwLock<(u64, CompiledMix)>> {
        Arc::clone(&self.live_mix)
    }

    pub fn load_script(&mut self, path: &Path) -> Result<ProjectSnapshot, MixError> {
        self.load_script_as(path, DocKind::Timeline)
    }

    /// Loads and compiles `path`, marking the open document with `doc_kind`.
    pub fn load_script_as(&mut self, path: &Path, doc_kind: DocKind) -> Result<ProjectSnapshot, MixError> {
        let text = std::fs::read_to_string(path)?;
        self.script_path = Some(path.to_path_buf());
        self.doc_kind = doc_kind;
        self.compile_text(&text)
    }

    /// Loads and compiles script `text` in memory without backing it with a file on disk.
    pub fn load_text(&mut self, text: &str, base_dir: Option<&Path>) -> Result<ProjectSnapshot, MixError> {
        self.script_path = None;
        self.doc_kind = DocKind::SetPreview;
        self.compile_text_in(text, base_dir)
    }

    pub fn update_script_text(&mut self, text: &str) -> Result<ProjectSnapshot, MixError> {
        self.compile_text(text)
    }

    pub fn apply_ast_patch(&mut self, patch: AstPatch) -> Result<ProjectSnapshot, MixError> {
        let updated = apply_patch_with_mix(&self.script_text, self.compiled.as_ref(), &patch)
            .map_err(|e| MixError::Script(e.to_string()))?;
        self.commit_script_text(&updated)
    }

    /// Compiles edited script text and, if it compiles, saves it to the script file.
    pub fn commit_script_text(&mut self, text: &str) -> Result<ProjectSnapshot, MixError> {
        let snap = self.compile_text(text)?;
        if let Some(path) = &self.script_path {
            mix_types::write_replace(path, text)?;
        }
        Ok(snap)
    }

    /// Compare-and-swap commit: fails if the engine switched documents or compiled again since
    /// `(expected_path, expected_generation)` was read.
    pub fn commit_script_if(
        &mut self,
        expected_path: &Path,
        expected_generation: u64,
        text: &str,
    ) -> Result<ProjectSnapshot, MixError> {
        if self.script_path.as_deref() != Some(expected_path) || self.generation != expected_generation {
            return Err(MixError::Conflict(
                "engine document changed while preparing edit; reload and try again".into(),
            ));
        }
        self.commit_script_text(text)
    }

    pub fn doc_kind(&self) -> DocKind {
        self.doc_kind
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The script file loaded, if any.
    pub fn script_path(&self) -> Option<&Path> {
        self.script_path.as_deref()
    }

    pub fn compiled(&self) -> Result<&CompiledMix, MixError> {
        self.compiled.as_ref().ok_or_else(|| MixError::DspInit("no script loaded".into()))
    }

    pub fn snapshot(&self) -> Result<ProjectSnapshot, MixError> {
        let compiled = self.compiled()?.clone();
        Ok(ProjectSnapshot {
            script_path: self.script_path.clone(),
            script_text: self.script_text.clone(),
            compiled,
            doc_kind: self.doc_kind,
            generation: self.generation,
            missing_tracks: self.missing_tracks.clone(),
            relocated_tracks: self.relocated_tracks.clone(),
        })
    }

    pub fn render_full(
        &self,
        output_flac: &Path,
        opts: &RenderOptions,
        on_progress: Option<&mut dyn FnMut(f64)>,
    ) -> Result<(), MixError> {
        self.render_to_flac(0.0, None, output_flac, opts, on_progress, None)
    }

    /// Renders `[start_sec, end_sec)` (or to the end) straight into the file, block by block: a
    /// long set is never held whole in memory. Setting `cancel` stops it and removes the file.
    pub fn render_to_flac(
        &self,
        start_sec: f64,
        end_sec: Option<f64>,
        output_flac: &Path,
        opts: &RenderOptions,
        on_progress: Option<&mut dyn FnMut(f64)>,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), MixError> {
        self.render_to_audio(
            start_sec,
            end_sec,
            output_flac,
            mix_analysis::ExportFormat::Flac,
            opts,
            on_progress,
            cancel,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_to_audio(
        &self,
        start_sec: f64,
        end_sec: Option<f64>,
        output_path: &Path,
        format: mix_analysis::ExportFormat,
        opts: &RenderOptions,
        on_progress: Option<&mut dyn FnMut(f64)>,
        cancel: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), MixError> {
        let mix = self.compiled()?;
        crate::renderer::render_mix_to_audio(
            mix,
            start_sec,
            end_sec,
            opts,
            Some(&self.stem_cache),
            output_path,
            format,
            on_progress,
            cancel,
        )
    }

    /// The stem cache, for rendering a snapshot of the mix away from the engine.
    pub fn stem_cache(&self) -> &StemCache {
        &self.stem_cache
    }

    pub fn render_range(
        &self,
        start_sec: f64,
        end_sec: f64,
        output_flac: &Path,
        opts: &RenderOptions,
    ) -> Result<(), MixError> {
        let mix = self.compiled()?;
        let audio = render_mix_range_with_stems(mix, start_sec, Some(end_sec), opts, Some(&self.stem_cache), None)?;
        encode_flac_24bit(output_flac, audio.sample_rate, &audio.left, &audio.right)
    }

    pub fn play_range(&self, start_sec: f64, end_sec: Option<f64>, opts: &RenderOptions) -> Result<(), MixError> {
        let mix = self.compiled()?;
        let audio = render_mix_range_with_stems(mix, start_sec, end_sec, opts, Some(&self.stem_cache), None)?;
        play_audio_blocking(&audio)
    }

    pub fn export_metadata(
        &self,
        audio_filename: &str,
        cue_path: Option<&Path>,
        json_path: Option<&Path>,
        txt_path: Option<&Path>,
    ) -> Result<(), MixError> {
        let mix = self.compiled()?;
        export_metadata(mix, audio_filename, cue_path, json_path, txt_path)
    }

    /// Releases cached decoded track & stem buffers (e.g. when live playback stops) to keep idle RAM small.
    pub fn clear_playback_caches(&mut self) {
        self.decoded_tracks.relock().clear();
        self.stems_decoded.relock().clear();
        if let Ok(mut guard) = self.live_stems.write() {
            guard.0 = guard.0.wrapping_add(1);
            guard.1.clear();
        }
    }

    fn enforce_cache_budget(
        decoded_tracks: &mut HashMap<String, Arc<DecodedAudio>>,
        stems_decoded: &mut HashMap<String, DecodedTrackStems>,
        keep_ids: &[String],
    ) {
        let main: usize = decoded_tracks.values().map(|d| d.byte_len()).sum();
        let stems: usize = stems_decoded.values().flat_map(|s| s.iter()).map(|d| d.byte_len()).sum();
        if main + stems <= DEFAULT_AUDIO_CACHE_BYTES {
            return;
        }
        decoded_tracks.retain(|id, _| keep_ids.contains(id));
        stems_decoded.retain(|id, _| keep_ids.contains(id));
        let main: usize = decoded_tracks.values().map(|d| d.byte_len()).sum();
        let stems: usize = stems_decoded.values().flat_map(|s| s.iter()).map(|d| d.byte_len()).sum();
        if main + stems > DEFAULT_AUDIO_CACHE_BYTES {
            stems_decoded.clear();
        }
    }

    /// Captures the compiled mix and shared caches under the engine lock so playback decoding
    /// runs outside `EngineService` (`PERF-6`).
    pub fn prepare_live_engine(&mut self) -> Result<LiveEnginePrep, MixError> {
        let mix = self.compiled()?.clone();
        Ok(LiveEnginePrep {
            mix,
            decoded_tracks: Arc::clone(&self.decoded_tracks),
            stems_decoded: Arc::clone(&self.stems_decoded),
            stem_cache: self.stem_cache.clone(),
            live_mix: Arc::clone(&self.live_mix),
            live_stems: Arc::clone(&self.live_stems),
            on_stem_failure: self.on_stem_failure.clone(),
        })
    }

    pub fn create_live_engine(
        &mut self,
        start_sec: f64,
        end_sec: Option<f64>,
        loop_start_sec: Option<f64>,
        opts: RenderOptions,
    ) -> Result<MixPlaybackEngine, MixError> {
        self.prepare_live_engine()?.build(start_sec, end_sec, loop_start_sec, opts)
    }

    /// Re-checks cached stems for resident tracks in the current project and pushes updates to live playback.
    pub fn refresh_stems(&mut self) -> Result<(), MixError> {
        let Some(mix) = self.compiled.clone() else {
            return Ok(());
        };
        let before = self.stem_ids();
        let result = self.decode_warm_stems(&mix);
        self.publish_stems_if_changed(before);
        result
    }

    /// Which tracks have stems decoded.
    fn stem_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.stems_decoded.relock().keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Decodes stems for the songs of `mix` whose audio is already decoded (the ones playing or
    /// about to): not every song placed, which would mean gigabytes on every edit.
    fn decode_warm_stems(&mut self, mix: &CompiledMix) -> Result<(), MixError> {
        let decoded = self.decoded_tracks.relock().clone();
        // Only songs still decoded keep their stems (four more copies of the song each).
        self.stems_decoded.relock().retain(|id, _| decoded.contains_key(id));
        let mut warm_mix = mix.clone();
        warm_mix.placements.retain(|p| decoded.contains_key(&p.track_id));
        if warm_mix.placements.is_empty() {
            return Ok(());
        }
        let mut stems = self.stems_decoded.relock();
        ensure_placed_tracks_stems_decoded(&warm_mix, &self.stem_cache, &decoded, &mut stems)
    }

    /// Hands playback the decoded stems, only when that set changed since `before` (playback
    /// merges them into its own, so an unchanged set needs no update).
    fn publish_stems_if_changed(&self, before: Vec<String>) {
        if self.stem_ids() == before {
            return;
        }
        if let Ok(mut guard) = self.live_stems.write() {
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = self.stems_decoded.relock().clone();
        }
    }

    /// Re-bins cached `WaveformPeaks` for `track_id` into `target_buckets` for GUI rendering,
    /// loading `<hash>.peaks` lazily on first request.
    pub fn get_waveform_peaks(
        &self,
        track_id: &str,
        start_sample: u64,
        end_sample: u64,
        target_buckets: usize,
    ) -> Result<Vec<PeakBucket>, MixError> {
        let track_path = self
            .compiled()?
            .tracks
            .get(track_id)
            .map(|a| a.path.clone())
            .ok_or_else(|| MixError::DspInit(format!("no waveform peaks for '{track_id}'")))?;

        let cached = {
            let guard = self.peaks.relock();
            guard.get(track_id).filter(|(p, _)| *p == track_path).map(|(_, wp)| wp.clone())
        };
        let wp = match cached {
            Some(wp) => wp,
            None => {
                let loaded = match self.cache.load_peaks(&track_path)? {
                    Some(wp) => wp,
                    None => self.cache.load_or_analyze(track_id.to_string(), &track_path)?.peaks,
                };
                self.peaks.relock().insert(track_id.to_string(), (track_path, loaded.clone()));
                loaded
            }
        };
        if wp.buckets.is_empty() || target_buckets == 0 {
            return Ok(Vec::new());
        }
        let step = wp.samples_per_bucket.max(1) as u64;
        let b_start = (start_sample / step) as usize;
        let b_end = ((end_sample.div_ceil(step)) as usize).min(wp.buckets.len());
        if b_start >= b_end {
            return Ok(Vec::new());
        }
        let slice = &wp.buckets[b_start..b_end];
        let mut out = Vec::with_capacity(target_buckets);
        for i in 0..target_buckets {
            let s0 = i * slice.len() / target_buckets;
            let s1 = ((i + 1) * slice.len() / target_buckets).max(s0 + 1).min(slice.len());
            let mut min_v = f32::MAX;
            let mut max_v = f32::MIN;
            let mut rms_sq = 0.0_f32;
            let mut low_v = 0.0_f32;
            let mut mh_v = 0.0_f32;
            for b in &slice[s0..s1] {
                min_v = min_v.min(b.min);
                max_v = max_v.max(b.max);
                rms_sq += b.rms * b.rms;
                low_v = low_v.max(b.low);
                mh_v = mh_v.max(b.mid_high);
            }
            let count = (s1 - s0) as f32;
            out.push(PeakBucket { min: min_v, max: max_v, rms: (rms_sq / count).sqrt(), low: low_v, mid_high: mh_v });
        }
        Ok(out)
    }

    fn compile_text(&mut self, text: &str) -> Result<ProjectSnapshot, MixError> {
        let parent = self.script_path.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        self.compile_text_in(text, parent.as_deref())
    }

    fn compile_text_in(&mut self, text: &str, base_dir: Option<&Path>) -> Result<ProjectSnapshot, MixError> {
        let ast = parse_script(text).map_err(|e| MixError::Script(e.to_string()))?;

        // Pre-analyze each track's file: at its path, or else wherever the library has it.
        let mut assets: HashMap<String, TrackAsset> = HashMap::new();
        let mut missing_tracks = Vec::new();
        let mut relocated_tracks = Vec::new();
        let base_dir = base_dir.map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));

        for item in &ast.items {
            if let mix_dsl::ast::TopItem::Track(t) = &item.node {
                let resolved = match resolve_track(t, &base_dir, self.locator.as_deref()) {
                    Resolved::Here(path) => Some(path),
                    Resolved::Moved(path) => {
                        relocated_tracks.push(t.id.clone());
                        Some(path)
                    }
                    Resolved::Missing => {
                        missing_tracks.push(MissingTrack { id: t.id.clone(), path: t.path.clone() });
                        None
                    }
                };
                if let Some(resolved) = resolved {
                    let mut analyzed = self.cache.load_or_analyze_meta(t.id.clone(), &resolved)?;
                    analyzed.asset.path = resolved;
                    assets.insert(t.id.clone(), analyzed.asset);
                }
            }
        }

        let mut compiled = compile_script(&ast, &assets).map_err(|e| MixError::Script(e.to_string()))?;

        // Ensure resolved paths from `assets` are preserved even after DSL overrides
        for (id, asset) in assets {
            if let Some(target) = compiled.tracks.get_mut(&id) {
                target.path = asset.path;
            }
        }
        self.peaks.relock().retain(|id, (p, _)| compiled.tracks.get(id).is_some_and(|a| a.path == *p));

        let stems_before = self.stem_ids();
        let prev_sr = self.compiled.as_ref().map(|c| c.sample_rate);
        if prev_sr != Some(compiled.sample_rate) {
            self.decoded_tracks.relock().clear();
            self.stems_decoded.relock().clear();
        } else {
            self.decoded_tracks.relock().retain(|id, _| compiled.tracks.contains_key(id));
            self.stems_decoded.relock().retain(|id, _| compiled.tracks.contains_key(id));
        }

        if let Err(e) = self.decode_warm_stems(&compiled) {
            eprintln!("warning: stem cache decode failed: {e}");
        }
        self.publish_stems_if_changed(stems_before);

        self.script_text = text.to_string();
        self.compiled = Some(compiled.clone());
        self.generation = self.generation.wrapping_add(1);
        self.missing_tracks = missing_tracks;
        self.relocated_tracks = relocated_tracks;
        if let Ok(mut guard) = self.live_mix.write() {
            guard.0 = guard.0.wrapping_add(1);
            guard.1 = compiled.clone();
        }

        Ok(ProjectSnapshot {
            script_path: self.script_path.clone(),
            script_text: self.script_text.clone(),
            compiled,
            doc_kind: self.doc_kind,
            generation: self.generation,
            missing_tracks: self.missing_tracks.clone(),
            relocated_tracks: self.relocated_tracks.clone(),
        })
    }
}

/// Where a script's track is on this machine.
enum Resolved {
    /// At the path the script gives.
    Here(PathBuf),
    /// Not there, but the library has it (by fingerprint) here.
    Moved(PathBuf),
    Missing,
}

/// Finds track `t` of a script in `base_dir`: at its path, or else via `locator`.
fn resolve_track<F>(t: &mix_dsl::ast::TrackDecl, base_dir: &Path, locator: Option<&F>) -> Resolved
where
    F: Fn(&Path, Option<&str>) -> Option<PathBuf> + ?Sized,
{
    let candidate = Path::new(&t.path);
    let resolved = if candidate.is_absolute() { candidate.to_path_buf() } else { base_dir.join(candidate) };
    if resolved.is_file() {
        return Resolved::Here(resolved);
    }
    let hash = t.props.iter().find(|p| p.key == "hash").and_then(|p| match &p.value.node {
        mix_dsl::ast::Expr::StringLit(h) => Some(h.as_str()),
        _ => None,
    });
    match locator.and_then(|locate| locate(&resolved, hash)) {
        Some(found) => Resolved::Moved(found),
        None => Resolved::Missing,
    }
}

type LocatorFnPtr = fn(&Path, Option<&str>) -> Option<PathBuf>;

/// Analyses the songs of script `text` (in `script_path`) that have no analysis yet, so that
/// loading or compiling it afterwards only reads the cache.
pub fn warm_analysis(cache_dir: &Path, script_path: Option<&Path>, text: &str) {
    let none: Option<&LocatorFnPtr> = None;
    warm_analysis_with(cache_dir, none, script_path, text);
}

/// Cloned mix + shared cache handles ready to decode outside `EngineService`'s lock (`PERF-6`).
pub struct LiveEnginePrep {
    mix: CompiledMix,
    decoded_tracks: Arc<std::sync::Mutex<HashMap<String, Arc<DecodedAudio>>>>,
    stems_decoded: Arc<std::sync::Mutex<HashMap<String, DecodedTrackStems>>>,
    stem_cache: StemCache,
    live_mix: Arc<std::sync::RwLock<(u64, CompiledMix)>>,
    live_stems: Arc<std::sync::RwLock<(u64, HashMap<String, DecodedTrackStems>)>>,
    on_stem_failure: Option<StemFailureHook>,
}

impl LiveEnginePrep {
    /// Decodes only the track(s) at `start_sec` (off the engine lock) and starts background prefetching
    /// for upcoming tracks and stems.
    pub fn build(
        self,
        start_sec: f64,
        end_sec: Option<f64>,
        loop_start_sec: Option<f64>,
        opts: RenderOptions,
    ) -> Result<MixPlaybackEngine, MixError> {
        let from_sec = (loop_start_sec.unwrap_or(start_sec).min(start_sec) - 0.5).max(0.0);
        let lookahead_end = end_sec.unwrap_or(start_sec + 1.0).min(start_sec + 1.0);
        let window_ids: Vec<String> = self
            .mix
            .placements
            .iter()
            .filter(|p| {
                let s0 = self.mix.tempo_map.beat_to_seconds(p.set_start_beat);
                let s1 = self.mix.tempo_map.beat_to_seconds(p.set_start_beat + p.duration_beats);
                s1 >= from_sec && s0 <= lookahead_end
            })
            .map(|p| p.track_id.clone())
            .collect();

        let (decoded_snapshot, stems_snapshot, warnings) = {
            let mut decoded = self.decoded_tracks.relock();
            let mut stems = self.stems_decoded.relock();
            EngineService::enforce_cache_budget(&mut decoded, &mut stems, &window_ids);
            let mut warnings = Vec::new();
            ensure_window_tracks_decoded(
                &self.mix,
                from_sec,
                lookahead_end,
                DEFAULT_MAX_CACHED_TRACKS,
                &mut decoded,
                Some((&self.stem_cache, &mut stems)),
                true,
                &mut warnings,
            )?;
            EngineService::enforce_cache_budget(&mut decoded, &mut stems, &window_ids);
            (decoded.clone(), stems.clone(), warnings)
        };

        let rev = self.live_mix.read().map(|g| g.0).unwrap_or(0);
        let stems_rev = self.live_stems.read().map(|g| g.0).unwrap_or(0);
        if let Ok(mut sg) = self.live_stems.write() {
            sg.1 = stems_snapshot.clone();
        }
        let mut engine = MixPlaybackEngine::new(self.mix, decoded_snapshot, start_sec, end_sec, opts)?
            .with_live_mix(rev, self.live_mix)
            .with_shared_decoded(self.decoded_tracks)
            .with_stems(stems_snapshot)
            .with_stem_cache(self.stem_cache)
            .with_stem_failure_hook(self.on_stem_failure)
            .try_with_prefetch(PREFETCH_LOOKAHEAD_SEC)?
            .with_nonblocking_prefetch(true)
            .with_silent_missing_sources(true)
            .with_warnings(warnings)
            .with_live_stems(stems_rev, self.live_stems);
        if let Some(sec) = loop_start_sec {
            engine = engine.with_loop_start(sec);
        }
        Ok(engine)
    }
}

/// Like [`warm_analysis`], using `locator` to find relocated library songs before compiling.
pub fn warm_analysis_with<F>(cache_dir: &Path, locator: Option<&F>, script_path: Option<&Path>, text: &str)
where
    F: Fn(&Path, Option<&str>) -> Option<PathBuf> + ?Sized,
{
    let Ok(ast) = parse_script(text) else { return };
    let Ok(cache) = AnalysisCache::new(cache_dir.to_path_buf()) else { return };
    let base_dir = script_path.and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    for item in &ast.items {
        if let mix_dsl::ast::TopItem::Track(t) = &item.node
            && let Resolved::Here(path) | Resolved::Moved(path) = resolve_track(t, &base_dir, locator)
        {
            let _ = cache.load_or_analyze_meta(t.id.clone(), &path);
        }
    }
}

/// How a `.mix` script in `script_dir` should refer to the file at `target`.
///
/// Relative to the script's folder when the two share a folder below the filesystem root, so a
/// project keeps working when it lives under a different home directory on another machine
/// (`/home/<user>/...` on Linux, `/Users/<user>/...` on macOS). Otherwise, or when either path
/// is relative, `target` is returned unchanged. Scripts resolve relative paths against their own
/// folder, so the result always points at the same file on this machine.
pub fn path_for_script(script_dir: &Path, target: &Path) -> PathBuf {
    use std::path::Component;
    if !script_dir.is_absolute() || !target.is_absolute() {
        return target.to_path_buf();
    }
    let base: Vec<Component> = script_dir.components().collect();
    let tgt: Vec<Component> = target.components().collect();
    let common = base.iter().zip(&tgt).take_while(|(a, b)| a == b).count();
    let root_len = tgt.iter().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).count();
    if common <= root_len {
        return target.to_path_buf();
    }
    let mut rel = PathBuf::new();
    for _ in common..base.len() {
        rel.push("..");
    }
    for c in &tgt[common..] {
        rel.push(c.as_os_str());
    }
    rel
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn songs_near_the_script_become_relative() {
        let dir = Path::new("/home/dj/Repos/Mixer/examples");
        assert_eq!(
            path_for_script(dir, Path::new("/home/dj/Repos/Mixer/songs/a b.flac")),
            PathBuf::from("../songs/a b.flac")
        );
        assert_eq!(path_for_script(dir, Path::new("/home/dj/Music/x.flac")), PathBuf::from("../../../Music/x.flac"));
        assert_eq!(path_for_script(dir, Path::new("/home/dj/Repos/Mixer/examples/y.flac")), PathBuf::from("y.flac"));
    }

    #[test]
    fn unrelated_or_relative_paths_are_kept() {
        let dir = Path::new("/Users/dj/sets");
        assert_eq!(path_for_script(dir, Path::new("/Volumes/USB/z.flac")), PathBuf::from("/Volumes/USB/z.flac"));
        assert_eq!(
            path_for_script(Path::new("sets"), Path::new("/Users/dj/z.flac")),
            PathBuf::from("/Users/dj/z.flac")
        );
    }

    #[test]
    fn relative_result_resolves_back_to_the_same_file() {
        let dir = Path::new("/Users/dj/Repos/Mixer/examples");
        let target = Path::new("/Users/dj/Music/Artist/t.flac");
        let rel = path_for_script(dir, target);
        let mut resolved = dir.to_path_buf();
        for c in rel.components() {
            match c {
                std::path::Component::ParentDir => {
                    resolved.pop();
                }
                other => resolved.push(other.as_os_str()),
            }
        }
        assert_eq!(resolved, target);
    }

    #[test]
    fn commit_script_text_preserves_file_on_error_and_rebins_peaks() {
        let tmp = tempfile::Builder::new().prefix("djmix-service-").tempdir().unwrap();
        let dir = tmp.path();

        let flac_path = dir.join("t.flac");
        let n = 4096;
        let tone: Vec<f64> = (0..n).map(|i| 0.3 * (i as f64 / n as f64).sin()).collect();
        mix_analysis::encode_flac_24bit(&flac_path, 48_000, &tone, &tone).unwrap();

        let script_path = dir.join("mix.mix");
        let valid = "track t \"t.flac\" { bpm = 120.0 }\ntimeline { play t on deck A at 0b { duration = 8b } }\n";
        std::fs::write(&script_path, valid).unwrap();

        let mut svc = EngineService::new(dir.join("cache")).unwrap();
        let snap = svc.load_script(&script_path).unwrap();
        assert_eq!(snap.compiled.placements.len(), 1);

        // Waveform peaks exist for analyzed track and re-bin cleanly to target bucket count
        let buckets = svc.get_waveform_peaks("t", 0, n as u64, 16).unwrap();
        assert_eq!(buckets.len(), 16);
        assert!(svc.get_waveform_peaks("missing", 0, 100, 8).is_err());

        // Invalid commit returns Err and does NOT clobber script on disk or memory snapshot
        assert!(svc.commit_script_text("invalid { @@@ }").is_err());
        assert_eq!(std::fs::read_to_string(&script_path).unwrap(), valid);
        assert_eq!(svc.snapshot().unwrap().script_text, valid);

        // Valid commit updates both disk and snapshot
        let valid2 = "track t \"t.flac\" { bpm = 124.0 }\ntimeline { play t on deck A at 4b { duration = 8b } }\n";
        let snap2 = svc.commit_script_text(valid2).unwrap();
        assert_eq!(snap2.compiled.placements[0].set_start_beat, 4.0);
        assert!(snap2.generation > snap.generation);
        assert_eq!(std::fs::read_to_string(&script_path).unwrap(), valid2);

        // Stale generation or mismatched document path is rejected by CAS commit
        assert!(svc.commit_script_if(&script_path, snap.generation, valid).is_err());
        assert!(svc.commit_script_if(&dir.join("other.mix"), snap2.generation, valid).is_err());
        assert_eq!(std::fs::read_to_string(&script_path).unwrap(), valid2);

        let snap3 = svc.commit_script_if(&script_path, snap2.generation, valid).unwrap();
        assert!(snap3.generation > snap2.generation);

        // Script parse error surfaces as MixError::Script, not DspInit, and load_text keeps script_path None.
        assert!(matches!(svc.commit_script_text("invalid { @@@ }"), Err(MixError::Script(_))));
        assert!(matches!(svc.commit_script_if(&script_path, snap2.generation, valid), Err(MixError::Conflict(_))));
        let mem = svc.load_text(valid, Some(dir)).unwrap();
        assert_eq!(mem.script_path, None);
        assert_eq!(mem.compiled.placements.len(), 1);
    }
}
