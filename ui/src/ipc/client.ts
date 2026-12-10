import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AstPatchPayload,
  BeatPosition,
  BundleExported,
  BundleImported,
  ChainEdit,
  CopiedSong,
  DiagSummary,
  ExportFormat,
  FxSettingSchema,
  LibrarySnapshot,
  LibraryImported,
  LibraryOrganized,
  LibraryProgress,
  OrganizeAction,
  PeakTexels,
  PlaybackCursor,
  ProjectSnapshot,
  RenderOptions,
  SetlistEdit,
  SetlistImported,
  SetlistView,
  StemKind,
  TransitionSaved,
  RendersFolded,
  SetlistExported,
} from './types';

/** The error an export ends with when {@link backendIpc.cancelExport} stops it. */
export const EXPORT_CANCELLED = 'the export was cancelled';

export const backendIpc = {
  // v2: setlists and saved transitions

  setlistNew(path: string, name: string): Promise<SetlistView> {
    return invoke('setlist_new', { path, name });
  },

  setlistOpen(path: string): Promise<SetlistView> {
    return invoke('setlist_open', { path });
  },

  /** Imports a v1 mix as a new setlist, saving its transitions to the library. */
  setlistImport(mixPath: string, setlistPath: string): Promise<SetlistImported> {
    return invoke('setlist_import', { mixPath, setlistPath });
  },

  /** The open setlist, else the last one opened. */
  setlistCurrent(): Promise<SetlistView | null> {
    return invoke('setlist_current');
  },

  setlistEdit(edit: SetlistEdit): Promise<SetlistView> {
    return invoke('setlist_edit', { edit });
  },

  chainNew(path: string, name: string, setPaths: string[]): Promise<SetlistView> {
    return invoke('chain_new', { path, name, setPaths });
  },

  chainEdit(edit: ChainEdit): Promise<SetlistView> {
    return invoke('chain_edit', { edit });
  },

  setlistUndo(): Promise<SetlistView> {
    return invoke('setlist_undo');
  },

  setlistRedo(): Promise<SetlistView> {
    return invoke('setlist_redo');
  },

  /** A song's album art as a small JPEG data URL, or null when it has none. */
  songArt(hash: string, path: string): Promise<string | null> {
    return invoke('song_art', { hash, path });
  },

  /** The song's art at cover size, for the Now Playing card. */
  songCover(hash: string, path: string): Promise<string | null> {
    return invoke('song_cover', { hash, path });
  },

  /** Writes the setlist's generated mix; returns its path for `openProject`. */
  setlistPreview(): Promise<string> {
    return invoke('setlist_preview');
  },

  /** Opens transition `joint` (0 = first song into the second) as a working mix; returns its path. */
  transitionEdit(joint: number): Promise<string> {
    return invoke('transition_edit', { joint });
  },

  /** Saves the transition being edited, over itself or (with a name) as a new variant. */
  transitionSave(variantName: string | null): Promise<TransitionSaved> {
    return invoke('transition_save', { variantName });
  },

  /** Opens song `uid`'s track, with the transitions either side, as a working mix; returns its path. */
  trackEdit(uid: number): Promise<string> {
    return invoke('track_edit', { uid });
  },

  /** Saves the track being edited into its setlist (and either transition, when it changed). */
  trackSave(): Promise<TransitionSaved> {
    return invoke('track_save');
  },

  /** Turns the setlist's rendered songs into clips of the transitions around them (one undo step). */
  setlistFoldRenders(): Promise<RendersFolded> {
    return invoke('setlist_fold_renders');
  },

  /**
   * Renders the open setlist to `exports/<name>/` beside it: FLAC, plus CUE and tracklist with
   * `cueSheet`. With `songs` (setlist indexes, inclusive), only those songs, as a set of their own.
   */
  setlistExport(
    name: string,
    cueSheet: boolean,
    format: ExportFormat = 'flac',
    songs: { first: number; last: number } | null = null,
  ): Promise<SetlistExported> {
    return invoke('setlist_export', {
      name,
      cueSheet,
      format,
      firstSong: songs?.first ?? null,
      lastSong: songs?.last ?? null,
    });
  },

  /** Packages the open setlist, transitions, clips, grids, and optional songs/stems into `.djmix.zip`. */
  setlistExportBundle(destPath: string, includeSongs = false, includeStems = false): Promise<BundleExported> {
    return invoke('setlist_export_bundle', { destPath, includeSongs, includeStems });
  },

  /** Unpacks a `.djmix.zip` bundle into `destDir`, restores everything, adds songs to library, and opens the setlist. */
  setlistImportBundle(bundlePath: string, destDir: string): Promise<BundleImported> {
    return invoke('setlist_import_bundle', { bundlePath, destDir });
  },

  diagSummary(): Promise<DiagSummary> {
    return invoke('diag_summary');
  },

  diagExportLog(destPath: string): Promise<string> {
    return invoke('diag_export_log', { destPath });
  },

  diagLogEvent(level: string, category: string, message: string): Promise<void> {
    return invoke('diag_log_event', { level, category, message });
  },

  feedbackSave(
    destPath: string,
    category: string,
    title: string,
    details: string,
    context: string,
  ): Promise<string> {
    return invoke('feedback_save', { destPath, category, title, details, context });
  },

  /** Stops the export that is rendering (setlist or mix); it then fails with {@link EXPORT_CANCELLED}. */
  cancelExport(): Promise<void> {
    return invoke('cancel_export');
  },

  /** The mix export's progress (`renderBundle`), 0 to 1. */
  onRenderProgress(cb: (fraction: number) => void): Promise<UnlistenFn> {
    return listen<number>('render-progress', (e) => cb(e.payload));
  },

  /** The export's progress, 0 to 1. */
  onSetlistExportProgress(cb: (fraction: number) => void): Promise<UnlistenFn> {
    return listen<number>('setlist-export-progress', (e) => cb(e.payload));
  },

  /** Shows a file or folder in Finder (or the system's file manager). */
  revealPath(path: string): Promise<void> {
    return invoke('reveal_path', { path });
  },

  /** Opens an `https://` URL in the system's default browser. */
  openExternalUrl(url: string): Promise<void> {
    return invoke('open_external_url', { url });
  },

  transitionResize(script: string, length: number, keepEnd: boolean): Promise<string> {
    return invoke('transition_resize', { script, length, keepEnd });
  },

  transitionCancel(): Promise<void> {
    return invoke('transition_cancel');
  },

  transitionSetDefault(id: string): Promise<SetlistView> {
    return invoke('transition_set_default', { id });
  },

  transitionRename(id: string, name: string): Promise<SetlistView> {
    return invoke('transition_rename', { id, name });
  },

  transitionDelete(id: string): Promise<SetlistView> {
    return invoke('transition_delete', { id });
  },

  openProject(path: string): Promise<ProjectSnapshot> {
    return invoke('open_project', { path });
  },

  setDeckCount(count: number): Promise<ProjectSnapshot> {
    return invoke('set_deck_count', { count });
  },

  getFxSettings(): Promise<FxSettingSchema[]> {
    return invoke('get_fx_settings');
  },

  setFxDefault(key: string, value: number): Promise<ProjectSnapshot> {
    return invoke('set_fx_default', { key, value });
  },

  addSongToDeck(
    flacPath: string,
    deck: string,
    startBeat: number | null,
    bpmOverride: number | null = null,
    downbeatOverride: number | null = null,
  ): Promise<ProjectSnapshot> {
    return invoke('add_song_to_deck', {
      flacPath,
      deck,
      startBeat,
      bpmOverride,
      downbeatOverride,
    });
  },

  /** Copies songs with their effects, for `pasteSongs` (into this project or another). */
  copySongs(placementIds: number[]): Promise<CopiedSong[]> {
    return invoke('copy_songs', { placementIds });
  },

  /** Pastes copied songs, the earliest at `atBeat`; on `deck` if given, else on free decks. */
  pasteSongs(songs: CopiedSong[], atBeat: number, deck: string | null = null): Promise<ProjectSnapshot> {
    return invoke('paste_songs', { songs, atBeat, deck });
  },

  /** Puts a library song right after a song; later songs move back to make room. */
  insertSongAfter(
    placementId: number,
    flacPath: string,
    bpmOverride: number | null = null,
    downbeatOverride: number | null = null,
  ): Promise<ProjectSnapshot> {
    return invoke('insert_song_after', { placementId, flacPath, bpmOverride, downbeatOverride });
  },

  /** Puts a library song in a song's place; the old song's effects go with it. */
  replaceSong(
    placementId: number,
    flacPath: string,
    bpmOverride: number | null = null,
    downbeatOverride: number | null = null,
  ): Promise<ProjectSnapshot> {
    return invoke('replace_song', { placementId, flacPath, bpmOverride, downbeatOverride });
  },

  moveSongPlacement(
    placementId: number,
    newDeck: string,
    newStartBeat: number,
  ): Promise<ProjectSnapshot> {
    return invoke('move_song_placement', { placementId, newDeck, newStartBeat });
  },

  moveSongPlacements(
    moves: { placementId: number; newDeck: string; newStartBeat: number }[],
  ): Promise<ProjectSnapshot> {
    return invoke('move_song_placements', { moves });
  },

  removeSongPlacement(placementId: number): Promise<ProjectSnapshot> {
    return invoke('remove_song_placement', { placementId });
  },

  removeSongPlacements(placementIds: number[]): Promise<ProjectSnapshot> {
    return invoke('remove_song_placements', { placementIds });
  },

  trimSongPlacement(
    placementId: number,
    newStartBeat: number,
    newCueInBeat: number,
    newDurationBeats: number,
  ): Promise<ProjectSnapshot> {
    return invoke('trim_song_placement', {
      placementId,
      newStartBeat,
      newCueInBeat,
      newDurationBeats,
    });
  },

  splitSongPlacement(placementId: number, splitBeat: number): Promise<ProjectSnapshot> {
    return invoke('split_song_placement', { placementId, splitBeat });
  },

  combineSplitPlacements(leftId: number, rightId: number): Promise<ProjectSnapshot> {
    return invoke('combine_split_placements', { leftId, rightId });
  },

  combineSplitChains(chains: number[][]): Promise<ProjectSnapshot> {
    return invoke('combine_split_chains', { chains });
  },

  setClipStemMute(placementId: number, stem: StemKind, mute: boolean): Promise<ProjectSnapshot> {
    return invoke('set_clip_stem_mute', { placementId, stem, mute });
  },

  toggleClipStemSolo(placementId: number, stem: StemKind): Promise<ProjectSnapshot> {
    return invoke('toggle_clip_stem_solo', { placementId, stem });
  },

  /** Renders songs, as they sound with their effects, into one new file that replaces them. */
  bouncePlacements(placementIds: number[]): Promise<ProjectSnapshot> {
    return invoke('bounce_placements', { placementIds });
  },

  loopSongRegion(
    placementId: number,
    loopStartBeat: number,
    loopEndBeat: number,
    loopCount: number,
  ): Promise<ProjectSnapshot> {
    return invoke('loop_song_region', {
      placementId,
      loopStartBeat,
      loopEndBeat,
      loopCount,
    });
  },

  setPlacementPitchMode(
    placementId: number,
    pitchMode: 'KeyLock' | 'VinylWarp',
  ): Promise<ProjectSnapshot> {
    return invoke('set_placement_pitch_mode', { placementId, pitchMode });
  },

  setTrackBpm(trackId: string, bpm: number): Promise<ProjectSnapshot> {
    return invoke('set_track_bpm', { trackId, bpm });
  },

  resetTrackBpm(trackId: string): Promise<ProjectSnapshot> {
    return invoke('reset_track_bpm', { trackId });
  },

  setMasterBpm(bpm: number): Promise<ProjectSnapshot> {
    return invoke('set_master_bpm', { bpm });
  },

  setPlacementTargetBpm(placementId: number, targetBpm: number | null): Promise<ProjectSnapshot> {
    return invoke('set_placement_target_bpm', { placementId, targetBpm });
  },

  setTempoMode(manualBpm: number | null): Promise<ProjectSnapshot> {
    return invoke('set_tempo_mode', { manualBpm });
  },

  updateScriptText(text: string, save: boolean): Promise<ProjectSnapshot> {
    return invoke('update_script_text', { text, save });
  },

  /** Adds an effect keyframe into the song on `deck` at `beat` (or deck-wide if none). */
  addEffectKeyframe(
    deck: string,
    beat: number,
    path: string,
    value: string,
    connected = true,
  ): Promise<ProjectSnapshot> {
    return invoke('add_effect_keyframe', { deck, beat, path, value, connected });
  },

  applyAstPatch(patch: AstPatchPayload): Promise<ProjectSnapshot> {
    return invoke('apply_ast_patch', { patch });
  },

  async getWaveformPeaks(
    trackId: string,
    startSample: number,
    endSample: number,
    buckets: number,
  ): Promise<PeakTexels> {
    // Raw bytes, 4 per bucket (see `PeakTexels`): an ArrayBuffer from Tauri, a plain array from a mock.
    const raw = await invoke<ArrayBuffer | number[]>('get_waveform_peaks', {
      trackId,
      startSample,
      endSample,
      buckets,
    });
    return raw instanceof ArrayBuffer ? new Uint8Array(raw) : Uint8Array.from(raw);
  },

  playRange(
    startSec: number,
    endSec: number | null,
    loopRange: boolean,
    options: RenderOptions,
    /** Where a loop goes back to, when playback starts partway through it. */
    loopStartSec: number | null = null,
  ): Promise<void> {
    return invoke('play_range', { startSec, endSec, loopRange, loopStartSec, options });
  },

  pausePlayback(paused: boolean): Promise<void> {
    return invoke('pause_playback', { paused });
  },

  stopPlayback(): Promise<void> {
    return invoke('stop_playback');
  },

  getCursor(): Promise<PlaybackCursor> {
    return invoke('get_cursor');
  },

  clearAnalysisCache(): Promise<number> {
    return invoke('clear_analysis_cache');
  },

  getLibrary(): Promise<LibrarySnapshot> {
    return invoke('get_library');
  },

  /** Imports files and folders into library folder `folder` (the top level when null). */
  importLibraryPaths(paths: string[], folder: string | null = null): Promise<LibraryImported> {
    return invoke('import_library_paths', { paths, folder });
  },

  libraryOrganize(action: OrganizeAction): Promise<LibraryOrganized> {
    return invoke('library_organize', { action });
  },

  removeLibraryTrack(path: string): Promise<LibrarySnapshot> {
    return invoke('remove_library_track', { path });
  },

  splitTrackStems(path: string): Promise<LibrarySnapshot> {
    return invoke('split_track_stems', { path });
  },

  splitPlacementStems(placementId: number): Promise<LibrarySnapshot> {
    return invoke('split_placement_stems', { placementId });
  },

  extractStemsToDecks(placementId: number): Promise<ProjectSnapshot> {
    return invoke('extract_stems_to_decks', { placementId });
  },

  beatToSeconds(beat: number): Promise<BeatPosition> {
    return invoke('beat_to_seconds', { beat });
  },

  renderBundle(
    name: string,
    fromSec: number | null,
    toSec: number | null,
    options: RenderOptions,
    exportCue: boolean,
    format: ExportFormat = 'flac',
  ): Promise<string> {
    return invoke('render_bundle', {
      name,
      fromSec,
      toSec,
      options,
      exportCue,
      format,
    });
  },

  onProjectUpdated(cb: (snap: ProjectSnapshot) => void): Promise<UnlistenFn> {
    return listen<ProjectSnapshot>('project-updated', (e) => cb(e.payload));
  },

  onLibraryUpdated(cb: (snap: LibrarySnapshot) => void): Promise<UnlistenFn> {
    return listen<LibrarySnapshot>('library-updated', (e) => cb(e.payload));
  },

  onLibraryProgress(cb: (progress: LibraryProgress) => void): Promise<UnlistenFn> {
    return listen<LibraryProgress>('library-progress', (e) => cb(e.payload));
  },
};
