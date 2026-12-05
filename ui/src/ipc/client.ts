import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AstPatchPayload,
  BeatPosition,
  CopiedSong,
  LibrarySnapshot,
  PeakBucket,
  PlaybackCursor,
  ProjectSnapshot,
  RenderOptions,
} from './types';

export const backendIpc = {
  openProject(path: string): Promise<ProjectSnapshot> {
    return invoke('open_project', { path });
  },

  newProject(path: string): Promise<ProjectSnapshot> {
    return invoke('new_project', { path });
  },

  openLastProject(): Promise<ProjectSnapshot | null> {
    return invoke('open_last_project');
  },

  setDeckCount(count: number): Promise<ProjectSnapshot> {
    return invoke('set_deck_count', { count });
  },

  setEchoTime(beats: number): Promise<ProjectSnapshot> {
    return invoke('set_echo_time', { beats });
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

  getWaveformPeaks(
    trackId: string,
    startSample: number,
    endSample: number,
    buckets: number,
  ): Promise<PeakBucket[]> {
    return invoke('get_waveform_peaks', {
      trackId,
      startSample,
      endSample,
      buckets,
    });
  },

  playRange(
    startSec: number,
    endSec: number | null,
    loopRange: boolean,
    options: RenderOptions,
  ): Promise<void> {
    return invoke('play_range', { startSec, endSec, loopRange, options });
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

  importLibraryPaths(paths: string[]): Promise<LibrarySnapshot> {
    return invoke('import_library_paths', { paths });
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
  ): Promise<string> {
    return invoke('render_bundle', {
      name,
      fromSec,
      toSec,
      options,
      exportCue,
    });
  },

  onProjectUpdated(cb: (snap: ProjectSnapshot) => void): Promise<UnlistenFn> {
    return listen<ProjectSnapshot>('project-updated', (e) => cb(e.payload));
  },

  onLibraryUpdated(cb: (snap: LibrarySnapshot) => void): Promise<UnlistenFn> {
    return listen<LibrarySnapshot>('library-updated', (e) => cb(e.payload));
  },
};
