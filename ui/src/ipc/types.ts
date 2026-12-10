export interface AstOrigin {
  node_id: number;
  byte_start: number;
  byte_end: number;
  template_call_id: number | null;
  /** The script statement that made this node (the unit that is edited or deleted). */
  stmt_id: number;
  /** The song placement whose `play` block owns this node: its effects follow the song. */
  song: number | null;
}

export interface BeatGrid {
  bpm: number;
  first_downbeat_sec: number;
  time_signature: [number, number];
  key: string | null;
  custom_beats_sec: number[] | null;
}

export interface TrackAsset {
  id: string;
  path: string;
  title?: string | null;
  artist?: string | null;
  duration_samples: number;
  sample_rate: number;
  integrated_lufs: number;
  beatgrid: BeatGrid;
}

export interface TrackPlacement {
  id: number;
  key?: string | null;
  track_id: string;
  deck: string;
  set_start_beat: number;
  track_cue_in_beat: number;
  duration_beats: number;
  target_bpm: number | null;
  pitch_mode: 'KeyLock' | 'VinylWarp';
  sync_mode: 'Beatmatched' | 'FreeRun';
  gain_trim_db: number;
  origin: AstOrigin | null;
}

export interface TimelineTime {
  beat: number;
  sample: number;
}

export type CurveType =
  | 'Linear'
  | 'SCurve'
  | 'Step'
  | { SCurveWeighted: { tension: number } }
  | { Exponential: { tension: number } }
  | { Logarithmic: { tension: number } };

export interface Keyframe {
  time: TimelineTime;
  value: number;
  curve: CurveType;
  origin: AstOrigin | null;
  connect_prev?: boolean;
  connect_next?: boolean;
}

export type StemKind = 'vocals' | 'drums' | 'bass' | 'other';

export type ParamTarget =
  | { DeckGain: { deck: string } }
  | { DeckFader: { deck: string } }
  | { DeckEq: { deck: string; band: 'Low' | 'Mid' | 'High' } }
  | { DeckFilter: { deck: string; param: 'CutoffHz' | 'ResonanceQ' | 'Mix' } }
  | { DeckFilterMode: { deck: string } }
  | { DeckStem: { deck: string; stem: StemKind } }
  | { DeckSend: { deck: string; bus: string } }
  | { DeckInsertFx: { deck: string; fx_id: string; param: string } }
  | 'Crossfader'
  | { BusParam: { bus: string; param: string } }
  | 'MasterTempoBpm';

export interface AutomationTrack {
  target: ParamTarget;
  default_value: number;
  keyframes: Keyframe[];
}

export interface TracklistMarker {
  title: string;
  performer: string | null;
  start_beat: number;
  start_sec: number;
}

export interface FxSettingSchema {
  key: string;
  field: keyof FxDefaults;
  param: string | null;
  min: number;
  max: number;
  suffix: string;
  round: boolean;
  default_value: number;
}

export interface FxDefaults {
  gate_rate_beats: number;
  gate_duty: number;
  roll_beats: number;
  crush_bits: number;
  crush_downsample: number;
  drive_amount: number;
  flanger_rate_hz: number;
  flanger_feedback: number;
  phaser_rate_hz: number;
  phaser_feedback: number;
  chorus_rate_hz: number;
  chorus_depth_ms: number;
  duck_rate_beats: number;
  duck_release: number;
  autopan_rate_beats: number;
  tremolo_rate_beats: number;
  echo_beats: number;
  echo_feedback: number;
  echo_damping: number;
  reverb_size: number;
  reverb_damping: number;
  shimmer_beats: number;
  shimmer_feedback: number;
  riser_res: number;
  /** 0 noise sweep, 1 snare roll, 2 synth rise, 3 siren, 4 Shepard tone, 5 whoosh. */
  riser_style: number;
  /** Tonal riser styles' starting note, in semitones from A3. */
  riser_pitch: number;
  /** Semitones the tonal riser styles climb by the peak. */
  riser_range: number;
  lpf_res: number;
  hpf_res: number;
}

export type TempoCurveKind = 'Linear' | 'SCurve' | { SCurveWeighted: number };

export interface TempoSegment {
  start_beat: number;
  end_beat: number | null;
  start_bpm: number;
  end_bpm: number;
  curve: TempoCurveKind;
}

export interface CompiledMix {
  sample_rate: number;
  target_lufs: number;
  true_peak_ceiling_db: number;
  tempo_mode: 'AutoCrossfade' | 'Manual';
  initial_bpm: number;
  default_echo_beats: number;
  fx_defaults: FxDefaults;
  decks: string[];
  fx_buses: string[];
  tracks: Record<string, TrackAsset>;
  tempo_map?: { segments: TempoSegment[] };
  placements: TrackPlacement[];
  automations: AutomationTrack[];
  markers: TracklistMarker[];
}

/** A copied song (`copy_songs`), pasted with `paste_songs`. */
export interface CopiedSong {
  track_id: string;
  file: string;
  track_props: string[];
  deck: string;
  start: number;
  duration: number;
  play_text: string;
}

export type DocKind = 'Timeline' | 'TransitionWorkspace' | 'SetPreview';

export interface ProjectSnapshot {
  script_path: string | null;
  script_text: string;
  compiled: CompiledMix;
  doc_kind?: DocKind;
  generation?: number;
  /** Tracks whose file is neither at its path nor in the library (they play silent). */
  missing_tracks?: { id: string; path: string }[];
  /** Tracks found through the library because their file was not at the script's path. */
  relocated_tracks?: string[];
}

export interface PeakBucket {
  min: number;
  max: number;
  rms: number;
  low: number;
  mid_high: number;
}

/**
 * A track's waveform peaks as `get_waveform_peaks` sends them: 4 bytes per bucket, each a value
 * over `[0, 2]` scaled to 0-255 (low band, mid/high band, envelope `max(|min|, |max|)`, RMS).
 * The GPU uploads them as they are (see `glWaveform.ts`; reading them: `lib/peakTexels.ts`).
 */
export type PeakTexels = Uint8Array;

export interface PlaybackCursor {
  sample: number;
  sec: number;
  beat: number;
  bpm: number;
  is_playing: boolean;
  error?: string | null;
}

export interface BeatPosition {
  sec: number;
  bpm: number;
}

export interface RenderOptions {
  block_size: number;
  click_track: boolean;
  solo_deck: string | null;
  muted_decks: string[];
}

export interface AstPatchPayload {
  kind:
    | 'ReplaceSpan'
    | 'UpdateKeyframe'
    | 'DeleteKeyframe'
    | 'InsertRampPoint'
    | 'ConnectKeyframes'
    | 'SetSegmentCurve'
    | 'ExtendFromPoint'
    | 'DeleteStatements'
    | 'UnrollTemplate'
    | 'SetSongKeyshiftMotion'
    | 'SetSongKeyshift';
  /** The song placement (`SetSongKeyshiftMotion`, `SetSongKeyshift`). */
  song?: number;
  jump?: boolean;
  semitones?: number;
  byte_start?: number;
  byte_end?: number;
  origin?: AstOrigin;
  left?: AstOrigin;
  right?: AstOrigin;
  curve?: string | null;
  anchor?: AstOrigin;
  beat_is_after?: boolean;
  stmt_id?: number;
  after_node_id?: number;
  call_id?: number;
  ids?: number[];
  replacement?: string;
  value?: string;
  beat?: number;
}

export type LibraryTrackStatus = 'Pending' | 'Analyzing' | 'Ready' | 'Failed';
export type StemStatus = 'NotSplit' | 'Queued' | 'Splitting' | 'Ready' | 'Failed';

export interface LibraryEntry {
  path: string;
  title: string;
  artist: string | null;
  duration_sec: number | null;
  bpm: number | null;
  first_downbeat_sec: number | null;
  key: string | null;
  integrated_lufs: number | null;
  status: LibraryTrackStatus;
  error: string | null;
  added_at_ms: number;
  content_hash?: string | null;
  stem_status?: StemStatus;
  stem_progress?: number | null;
  stem_stage?: string | null;
  stem_provider?: string | null;
  stem_error?: string | null;
  stem_files?: Partial<Record<StemKind, string>> | null;
}

export interface LibraryProgress {
  path: string;
  stem_progress: number | null;
  stem_stage: string | null;
  stem_provider: string | null;
}

export interface LibrarySnapshot {
  tracks: LibraryEntry[];
  total: number;
  pending: number;
  analyzing: string | null;
  ready: number;
  failed: number;
  stem_splitting?: string | null;
  stem_queued?: number;
  /** Library folders (they exist only in the library; files stay where they are). */
  folders: LibraryFolder[];
  /** Named lists of songs; a song can be in many. */
  crates: LibraryCrate[];
  /** Fingerprint → folder id, for songs in a folder. */
  song_folders: Record<string, string>;
  /** Last persistence error when saving library files, if any. */
  error?: string | null;
}

export interface LibraryFolder {
  id: string;
  name: string;
  /** The folder it is in; null at the top level. */
  parent: string | null;
}

export interface LibraryCrate {
  id: string;
  name: string;
  /** Fingerprints, in order. */
  songs: string[];
}

/** A change to the library's folders or crates. */
export type OrganizeAction =
  | { kind: 'create_folder'; name: string; parent: string | null }
  | { kind: 'rename_folder'; id: string; name: string }
  | { kind: 'move_folder'; id: string; parent: string | null }
  | { kind: 'delete_folder'; id: string }
  | { kind: 'move_songs'; hashes: string[]; folder: string | null }
  | { kind: 'create_crate'; name: string }
  | { kind: 'rename_crate'; id: string; name: string }
  | { kind: 'delete_crate'; id: string }
  | { kind: 'add_to_crate'; id: string; hashes: string[] }
  | { kind: 'remove_from_crate'; id: string; hashes: string[] };

export interface LibraryImported {
  snapshot: LibrarySnapshot;
  report: {
    added: number;
    queued: number;
    relocated: number;
    /** Files skipped: the library has the same song at another path. */
    duplicates: string[];
  };
}

export interface LibraryOrganized {
  snapshot: LibrarySnapshot;
  /** The folder or crate made, if any. */
  id: string | null;
}

// ---------------------------------------------------------------------------------------------
// v2: setlists and saved transitions

export interface SetlistSong {
  uid: number;
  hash: string;
  file: string;
  /** Where the file is, when the library knows it. */
  path: string | null;
  title: string;
  artist: string | null;
  /** False when the library cannot find the song. */
  found: boolean;
  /** Made with Combine into file: it belongs in a transition as a clip (see setlistFoldRenders). */
  rendered: boolean;
  /** The song's own tempo, and the tempo its body plays at. */
  bpm: number | null;
  body_bpm: number | null;
  /** A tempo the setlist sets for this song. */
  bpm_override: number | null;
  deck: string;
  start_beat: number;
  start_sec: number;
  duration_beats: number;
  duration_sec: number;
}

export interface TransitionSummary {
  id: string;
  name: string;
  length: number;
  exit: number;
  entry: number;
  is_default: boolean;
  revision: number;
  effects: number;
  /** Extra audio clips (on decks C and D in the editor). */
  clips: number;
}

export type JointKind = 'saved' | 'auto' | 'fallback';

export interface SetlistJoint {
  from_uid: number;
  to_uid: number;
  kind: JointKind;
  /** What the setlist asks for: the pair's default, auto, or a picked variant. */
  choice: 'resolve' | 'auto' | 'pinned';
  pinned_id: string | null;
  transition: TransitionSummary;
  at_beat: number;
  at_sec: number;
  variants: TransitionSummary[];
}

/** A transition open in the editor, or a track (kind `track`) with the transitions either side. */
export interface EditingTransition {
  setlist: string;
  /** For a track: the first and last song shown. */
  from_uid: number;
  to_uid: number;
  kind: JointKind | 'track';
  name: string;
  id: string;
  workspace: string;
  /** The song whose track is open; null for a transition. */
  track_uid: number | null;
}

export interface LiveRules {
  lock_min_beats: number;
  lock_min_sec: number;
  started_guard_beats: number;
}

export interface ChainSetView {
  uid: number;
  name: string;
  path: string;
  resolved_path: string;
  song_start: number;
  song_count: number;
  boundary_joint: number | null;
}

export interface ChainView {
  sets: ChainSetView[];
}

export interface SetlistView {
  path: string;
  name: string;
  master_bpm: number | null;
  total_beats: number;
  total_sec: number;
  songs: SetlistSong[];
  joints: SetlistJoint[];
  warnings: string[];
  error: string | null;
  can_undo: boolean;
  can_redo: boolean;
  editing: EditingTransition | null;
  live_rules: LiveRules;
  chain: ChainView | null;
}

export type ChainEdit =
  | { kind: 'insert'; index: number; set_paths: string[] }
  | { kind: 'remove'; uid: number }
  | { kind: 'move'; uid: number; to_index: number }
  | { kind: 'set_joint'; uid: number; choice: string }
  | { kind: 'rename'; name: string };

export type SetlistEdit =
  | { kind: 'insert'; index: number; flac_paths: string[] }
  | { kind: 'remove'; uid: number }
  | { kind: 'replace'; uid: number; flac_path: string }
  | { kind: 'move_range'; first: number; last: number; before: number | null }
  | { kind: 'set_joint'; uid: number; choice: string }
  | { kind: 'set_master_bpm'; bpm: number | null }
  | { kind: 'set_song_bpm'; uid: number; bpm: number | null }
  | { kind: 'rename'; name: string };

export interface TransitionSaved {
  view: SetlistView;
  notes: string[];
}

export interface SetlistExported {
  /** The folder the files were written to. */
  dir: string;
  files: string[];
  warnings: string[];
}

export interface RendersFolded {
  view: SetlistView;
  notes: string[];
}

export interface SetlistImported {
  view: SetlistView;
  saved: number;
  reused: number;
  grids_set: number;
  notes: string[];
}

export interface BundleExported {
  path: string;
  songs: number;
  transitions: number;
  media: number;
  grids: number;
  stems: number;
}

export interface BundleImported {
  view: SetlistView;
  setlist_path: string;
  songs_extracted: number;
  transitions_saved: number;
  transitions_reused: number;
  media_restored: number;
  grids_set: number;
  stems_restored: number;
  notes: string[];
}

export type ExportFormat = 'flac' | 'mp3';

export interface DiagSummary {
  log_path: string;
  total_events: number;
  error_count: number;
  warn_count: number;
  perf_count: number;
  recent_lines: string[];
}
