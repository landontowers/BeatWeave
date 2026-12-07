import { EXPORT_CANCELLED, backendIpc } from '../ipc/client';
import { findCombinableChains, findPlacementsStraddlingBeat } from '../lib/clipSplitSeam';
import { modKey } from '../lib/platform';
import { stemIsolationSteps } from '../lib/stemIsolation';
import type {
  AstPatchPayload,
  CompiledMix,
  CopiedSong,
  LibraryEntry,
  LibrarySnapshot,
  PeakBucket,
  ProjectSnapshot,
  RenderOptions,
  StemKind,
} from '../ipc/types';

export type ManipulationKind =
  | 'all'
  | 'fader'
  | 'pitch.shift'
  | 'stem.vocals'
  | 'stem.drums'
  | 'stem.bass'
  | 'stem.other'
  | 'eq.low'
  | 'eq.mid'
  | 'eq.high'
  | 'filter.cutoff'
  | 'filter.resonance'
  | 'filter.mix'
  | 'lpf.mix'
  | 'hpf.mix'
  | 'color_filter'
  | 'pan'
  | 'phaser.mix'
  | 'chorus.mix'
  | 'duck.mix'
  | 'autopan.mix'
  | 'tremolo.mix'
  | 'gate.mix'
  | 'crush.mix'
  | 'drive.mix'
  | 'flanger.mix'
  | 'roll.active'
  | 'send.echo'
  | 'echo.time'
  | 'send.reverb'
  | 'send.shimmer'
  | 'riser.mix';

class ProjectStore {
  // Raw (not deeply reactive): each is replaced whole, never changed in place, and a deep
  // proxy over a mix's waveforms costs ~100 MB and seconds per song.
  snapshot = $state.raw<ProjectSnapshot | null>(null);
  peaksByTrack = $state.raw<Record<string, PeakBucket[]>>({});
  error = $state<string | null>(null);
  statusMessage = $state<string>('');
  isPlaying = $state(false);
  isPaused = $state(false);
  isExporting = $state(false);
  /** The mix export's progress, 0 to 1, while one renders. */
  exportProgress = $state<number | null>(null);
  lastExportDir = $state<string | null>(null);
  cursorSec = $state(0);
  cursorBeat = $state(0);
  currentBpm = $state(128.0);
  loopRange = $state(false);
  /** The loop the engine is playing: what a change to the range or its timing is checked against. */
  private playingLoop: { inSec: number; outSec: number } | null = null;
  clickTrack = $state(false);
  soloDeck = $state<string | null>(null);
  mutedDecks = $state<string[]>([]);
  activeManipulation = $state<ManipulationKind>('all');
  selectedPlacementIds = $state<number[]>([]);
  loopSelectMode = $state(false);
  loopRegion = $state<{ placementId: number; startBeat: number; endBeat: number } | null>(null);
  loopCount = $state(4);
  inBeat = $state<number | null>(null);
  outBeat = $state<number | null>(null);
  undoStack = $state<string[]>([]);
  redoStack = $state<string[]>([]);
  library = $state.raw<LibrarySnapshot>({
    tracks: [],
    total: 0,
    pending: 0,
    analyzing: null,
    ready: 0,
    failed: 0,
    stem_splitting: null,
    stem_queued: 0,
    folders: [],
    crates: [],
    song_folders: {},
  });

  private cursorTimer: number | null = null;
  private peakSourceKeys: Record<string, string> = {};
  private peakGeneration = 0;
  private unlistenLibrary: (() => void) | null = null;

  get selectedPlacementId(): number | null {
    return this.selectedPlacementIds.length > 0
      ? this.selectedPlacementIds[this.selectedPlacementIds.length - 1]
      : null;
  }

  set selectedPlacementId(id: number | null) {
    this.selectedPlacementIds = id === null ? [] : [id];
  }

  isPlacementSelected(id: number): boolean {
    return this.selectedPlacementIds.includes(id);
  }

  selectPlacement(id: number, mode: 'replace' | 'add' | 'toggle' = 'replace') {
    if (mode === 'replace') {
      this.selectedPlacementIds = [id];
    } else if (mode === 'add') {
      if (!this.selectedPlacementIds.includes(id)) {
        this.selectedPlacementIds = [...this.selectedPlacementIds, id];
      }
    } else {
      this.selectedPlacementIds = this.selectedPlacementIds.includes(id)
        ? this.selectedPlacementIds.filter((x) => x !== id)
        : [...this.selectedPlacementIds, id];
    }
  }

  selectAllPlacements() {
    if (!this.snapshot) return;
    this.selectedPlacementIds = this.snapshot.compiled.placements.map((p) => p.id);
    if (this.selectedPlacementIds.length > 0) {
      this.statusMessage = `Selected all ${this.selectedPlacementIds.length} songs`;
    }
  }

  clearPlacementSelection() {
    this.selectedPlacementIds = [];
    this.loopSelectMode = false;
    this.loopRegion = null;
  }

  get renderOptions(): RenderOptions {
    return {
      block_size: 512,
      click_track: this.clickTrack,
      solo_deck: this.soloDeck,
      muted_decks: this.mutedDecks,
    };
  }

  get hasValidInOut(): boolean {
    return this.inBeat !== null && this.outBeat !== null && this.outBeat - this.inBeat >= 0.25;
  }

  async openProject(path: string) {
    this.error = null;
    this.statusMessage = `Loading ${path}...`;
    try {
      const snap = await backendIpc.openProject(path);
      this.undoStack = [];
      this.redoStack = [];
      this.selectedPlacementId = null;
      this.loopSelectMode = false;
      this.loopRegion = null;
      this.inBeat = null;
      this.outBeat = null;
      await this.applySnapshot(snap);
      this.statusMessage = `Loaded ${path}${this.trackLocationNote(snap)}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Load failed';
    }
  }

  async newProject(path: string) {
    this.error = null;
    this.statusMessage = `Creating ${path}...`;
    try {
      const snap = await backendIpc.newProject(path);
      this.undoStack = [];
      this.redoStack = [];
      this.selectedPlacementId = null;
      this.loopSelectMode = false;
      this.loopRegion = null;
      this.inBeat = null;
      this.outBeat = null;
      await this.applySnapshot(snap);
      this.statusMessage = `Created ${path}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Create failed';
    }
  }

  async openLastProject() {
    try {
      const snap = await backendIpc.openLastProject();
      if (!snap) return;
      this.undoStack = [];
      this.redoStack = [];
      this.selectedPlacementId = null;
      this.loopSelectMode = false;
      this.loopRegion = null;
      await this.applySnapshot(snap);
      this.statusMessage = `Loaded ${snap.script_path ?? 'last mix'}${this.trackLocationNote(snap)}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Could not reopen last mix';
    }
  }

  async initLibrary() {
    try {
      if (!this.unlistenLibrary) {
        this.unlistenLibrary = await backendIpc.onLibraryUpdated((snap) => {
          this.library = snap;
          if (snap.error) {
            this.error = snap.error;
          }
          void this.relinkMissingTracks();
        });
      }
      this.library = await backendIpc.getLibrary();
      if (this.library.error) {
        this.error = this.library.error;
      }
    } catch {
      // Running outside Tauri WebView
    }
  }

  disposeLibraryListener() {
    this.unlistenLibrary?.();
    this.unlistenLibrary = null;
  }

  /**
   * Imports files and folders into library folder `folder` (the top level when null). Songs the
   * library already has, at any path, are not added again.
   */
  async importLibraryPaths(paths: string[], folder: string | null = null) {
    if (paths.length === 0) return;
    this.error = null;
    try {
      const { snapshot: snap, report } = await backendIpc.importLibraryPaths(paths, folder);
      this.library = snap;
      const parts = [`Imported ${report.added} song(s)`];
      if (report.relocated > 0) parts.push(`found ${report.relocated} moved song(s) at their new place`);
      if (report.duplicates.length > 0) {
        parts.push(`skipped ${report.duplicates.length} already in the library`);
        console.info('Skipped duplicates:\n' + report.duplicates.join('\n'));
      }
      if (snap.pending > 0) parts.push(`analyzing ${snap.pending} in the background`);
      this.statusMessage = parts.join('; ');
    } catch (e) {
      this.error = String(e);
    }
  }

  async removeLibraryTrack(path: string) {
    this.error = null;
    try {
      this.library = await backendIpc.removeLibraryTrack(path);
    } catch (e) {
      this.error = String(e);
    }
  }

  libraryEntryForPath(path: string): LibraryEntry | null {
    return this.library.tracks.find((t) => t.path === path) ?? null;
  }

  async splitTrackStems(path: string) {
    this.error = null;
    try {
      this.library = await backendIpc.splitTrackStems(path);
      this.statusMessage = 'Stem separation queued in background…';
    } catch (e) {
      this.error = String(e);
    }
  }

  async splitPlacementStems(placementId: number) {
    this.error = null;
    try {
      this.library = await backendIpc.splitPlacementStems(placementId);
      this.statusMessage = 'Stem separation queued in background…';
    } catch (e) {
      this.error = String(e);
    }
  }

  async extractStemsToDecks(placementId: number) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.extractStemsToDecks(placementId);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = 'Extracted 4 stems to Decks A–D';
    } catch (e) {
      this.error = String(e);
    }
  }

  private stemStatementIds(placementId: number, stem: StemKind): number[] {
    const snap = this.snapshot;
    if (!snap) return [];
    const p = snap.compiled.placements.find((x) => x.id === placementId);
    if (!p) return [];
    const ids = new Set<number>();
    for (const auto of snap.compiled.automations) {
      const t = auto.target;
      if (
        typeof t === 'object' &&
        'DeckStem' in t &&
        t.DeckStem.deck === p.deck &&
        t.DeckStem.stem === stem
      ) {
        for (const kf of auto.keyframes) {
          if (kf.origin && kf.origin.song === placementId && kf.origin.template_call_id === null) {
            ids.add(kf.origin.stmt_id);
          }
        }
      }
    }
    return [...ids];
  }

  clipStemMuted(placementId: number, stem: StemKind): boolean {
    const snap = this.snapshot;
    if (!snap) return false;
    const p = snap.compiled.placements.find((x) => x.id === placementId);
    if (!p) return false;
    const auto = snap.compiled.automations.find(
      (a) =>
        typeof a.target === 'object' &&
        'DeckStem' in a.target &&
        a.target.DeckStem.deck === p.deck &&
        a.target.DeckStem.stem === stem,
    );
    if (!auto) return false;
    const own = auto.keyframes.filter((k) => k.origin?.song === placementId);
    return own.length > 0 && own.every((k) => k.value <= 0.01);
  }

  async setClipStemMute(placementId: number, stem: StemKind, mute: boolean) {
    const snap = this.snapshot;
    if (!snap) return;
    const p = snap.compiled.placements.find((x) => x.id === placementId);
    if (!p) return;
    this.error = null;
    const prev = snap.script_text;
    let curSnap = snap;
    try {
      const ids = this.stemStatementIds(placementId, stem);
      if (ids.length > 0) {
        curSnap = await backendIpc.applyAstPatch({ kind: 'DeleteStatements', ids });
      }
      if (mute) {
        curSnap = await backendIpc.addEffectKeyframe(
          p.deck,
          p.set_start_beat,
          `stem.${stem}`,
          '0%',
          true,
        );
        curSnap = await backendIpc.addEffectKeyframe(
          p.deck,
          p.set_start_beat + p.duration_beats,
          `stem.${stem}`,
          '0%',
          true,
        );
      }
      if (prev !== curSnap.script_text) this.pushUndo(prev);
      await this.applySnapshot(curSnap);
    } catch (e) {
      this.error = String(e);
      await this.adoptPartial(prev, snap, curSnap);
    }
  }

  /**
   * After a multi-step edit failed partway: the steps that worked are in the engine, so show
   * them, as one undo step, rather than a script the engine no longer has.
   */
  private async adoptPartial(prev: string, start: ProjectSnapshot, reached: ProjectSnapshot) {
    if (reached === start || reached.script_text === prev) return;
    this.pushUndo(prev);
    await this.applySnapshot(reached);
  }

  async toggleClipStemSolo(placementId: number, stem: StemKind) {
    const snap = this.snapshot;
    if (!snap) return;
    const p = snap.compiled.placements.find((x) => x.id === placementId);
    if (!p) return;
    const allStems: StemKind[] = ['vocals', 'drums', 'bass', 'other'];
    const isAlreadySoloed =
      !this.clipStemMuted(placementId, stem) &&
      allStems.filter((s) => s !== stem).every((s) => this.clipStemMuted(placementId, s));

    this.error = null;
    const prev = snap.script_text;
    let curSnap = snap;
    try {
      // All four stems' statements in one patch: ids are renumbered after every edit.
      const ids = allStems.flatMap((s) => this.stemStatementIds(placementId, s));
      if (ids.length > 0) {
        curSnap = await backendIpc.applyAstPatch({ kind: 'DeleteStatements', ids });
      }
      if (!isAlreadySoloed) {
        for (const s of allStems) {
          if (s === stem) continue;
          curSnap = await backendIpc.addEffectKeyframe(
            p.deck,
            p.set_start_beat,
            `stem.${s}`,
            '0%',
            true,
          );
          curSnap = await backendIpc.addEffectKeyframe(
            p.deck,
            p.set_start_beat + p.duration_beats,
            `stem.${s}`,
            '0%',
            true,
          );
        }
      }
      if (prev !== curSnap.script_text) this.pushUndo(prev);
      await this.applySnapshot(curSnap);
    } catch (e) {
      this.error = String(e);
      await this.adoptPartial(prev, snap, curSnap);
    }
  }

  async setDeckCount(count: number) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setDeckCount(count);
      if (prev !== snap.script_text) this.pushUndo(prev);
      this.mutedDecks = this.mutedDecks.filter((d) => snap.compiled.decks.includes(d));
      if (this.soloDeck && !snap.compiled.decks.includes(this.soloDeck)) {
        this.soloDeck = null;
      }
      await this.applySnapshot(snap);
      this.statusMessage = `Decks: ${snap.compiled.decks.join(', ')}`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setFxDefault(key: string, value: number, label: string) {
    if (!this.snapshot || !Number.isFinite(value)) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setFxDefault(key, value);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Set ${label} to ${Number(value.toFixed(3))}`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setEchoTime(beats: number) {
    if (!this.snapshot || !Number.isFinite(beats)) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setEchoTime(beats);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Set default echo time to ${beats}b`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async toggleSoloDeck(deck: string | null) {
    this.soloDeck = deck === null || this.soloDeck === deck ? null : deck;
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  async toggleMuteDeck(deck: string) {
    if (this.mutedDecks.includes(deck)) {
      this.mutedDecks = this.mutedDecks.filter((d) => d !== deck);
    } else {
      this.mutedDecks = [...this.mutedDecks, deck];
    }
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  async toggleClickTrack() {
    this.clickTrack = !this.clickTrack;
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  setInPointAtCursor() {
    const b = Math.max(0, this.cursorBeat);
    this.inBeat = b;
    if (this.outBeat === null || this.outBeat <= b) {
      this.outBeat = b + 16;
    }
    this.statusMessage = `Set In–Out range: ${this.inBeat.toFixed(2)}b – ${this.outBeat.toFixed(2)}b`;
  }

  setOutPointAtCursor() {
    const b = Math.max(0.25, this.cursorBeat);
    if (this.inBeat === null || this.inBeat >= b) {
      this.inBeat = Math.max(0, b - 16);
    }
    this.outBeat = b;
    this.statusMessage = `Set In–Out range: ${this.inBeat.toFixed(2)}b – ${this.outBeat.toFixed(2)}b`;
  }

  clearInOutRange() {
    this.inBeat = null;
    this.outBeat = null;
    this.statusMessage = 'Cleared In–Out range';
  }

  async addSongToDeck(
    flacPath: string,
    deck: string,
    startBeat: number | null = null,
    bpmOverride: number | null = null,
    downbeatOverride: number | null = null,
  ) {
    if (!this.snapshot) return;
    this.error = null;
    this.statusMessage = `Analyzing & importing song to Deck ${deck}...`;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.addSongToDeck(
        flacPath,
        deck,
        startBeat,
        bpmOverride,
        downbeatOverride,
      );
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Added song to Deck ${deck}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Add song failed';
    }
  }

  /**
   * Inserts (`insert`: right after the song, later songs moving back) or swaps in (`replace`) a
   * library song for song `placementId`, and selects it.
   */
  async insertOrReplaceSong(
    kind: 'insert' | 'replace',
    placementId: number,
    flacPath: string,
    bpmOverride: number | null = null,
    downbeatOverride: number | null = null,
  ) {
    if (!this.snapshot) return;
    const target = this.snapshot.compiled.placements.find((p) => p.id === placementId);
    if (!target) return;
    const prev = this.snapshot.script_text;
    const oldTracks = new Set(Object.keys(this.snapshot.compiled.tracks));
    this.error = null;
    this.statusMessage =
      kind === 'insert'
        ? `Analyzing & inserting song after ${target.track_id}…`
        : `Analyzing & replacing ${target.track_id}…`;
    try {
      const snap =
        kind === 'insert'
          ? await backendIpc.insertSongAfter(placementId, flacPath, bpmOverride, downbeatOverride)
          : await backendIpc.replaceSong(placementId, flacPath, bpmOverride, downbeatOverride);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      const added = snap.compiled.placements.find((p) => !oldTracks.has(p.track_id));
      this.selectedPlacementIds = added ? [added.id] : [];
      this.libraryAction = null;
      this.statusMessage =
        kind === 'insert'
          ? `Inserted ${added?.track_id ?? 'song'} after ${target.track_id}`
          : `Replaced ${target.track_id} with ${added?.track_id ?? 'song'}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = kind === 'insert' ? 'Insert failed' : 'Replace failed';
    }
  }

  /** Copies the selected songs, with their effects. */
  async copySelectedPlacements(): Promise<boolean> {
    const ids = [...this.selectedPlacementIds];
    if (!this.snapshot || ids.length === 0) return false;
    this.error = null;
    try {
      this.clipboard = await backendIpc.copySongs(ids);
      const n = this.clipboard.length;
      this.statusMessage = `Copied ${n} song${n === 1 ? '' : 's'}`;
      return true;
    } catch (e) {
      this.error = String(e);
      return false;
    }
  }

  /** Copies the selected songs, then removes them. */
  async cutSelectedPlacements() {
    const ids = [...this.selectedPlacementIds];
    if (!(await this.copySelectedPlacements())) return;
    await this.removePlacements(ids);
    const n = this.clipboard.length;
    this.statusMessage = `Cut ${n} song${n === 1 ? '' : 's'}`;
  }

  /**
   * Pastes the copied songs with the earliest at `atBeat`, on `deck` when given (the others
   * keep their decks relative to it), else on their own decks or wherever they all fit, and
   * selects them.
   */
  async pasteClipboard(atBeat: number, deck: string | null = null) {
    if (!this.snapshot || this.clipboard.length === 0) return;
    const key = (p: { track_id: string; deck: string; set_start_beat: number }) =>
      `${p.track_id}|${p.deck}|${p.set_start_beat.toFixed(3)}`;
    const before = new Set(this.snapshot.compiled.placements.map(key));
    const prev = this.snapshot.script_text;
    this.error = null;
    try {
      const snap = await backendIpc.pasteSongs(this.clipboard, Math.max(0, atBeat), deck);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.selectedPlacementIds = snap.compiled.placements
        .filter((p) => !before.has(key(p)))
        .map((p) => p.id);
      const n = this.clipboard.length;
      this.statusMessage = `Pasted ${n} song${n === 1 ? '' : 's'}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Paste failed';
    }
  }

  async movePlacement(placementId: number, newDeck: string, newStartBeat: number) {
    await this.movePlacements([{ placementId, newDeck, newStartBeat }]);
  }

  async movePlacements(moves: { placementId: number; newDeck: string; newStartBeat: number }[]) {
    if (!this.snapshot || moves.length === 0) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap =
        moves.length === 1
          ? await backendIpc.moveSongPlacement(
              moves[0].placementId,
              moves[0].newDeck,
              moves[0].newStartBeat,
            )
          : await backendIpc.moveSongPlacements(moves);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage =
        moves.length === 1
          ? `Moved song to Deck ${moves[0].newDeck} @ ${moves[0].newStartBeat.toFixed(2)}b`
          : `Moved ${moves.length} songs in sync`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async removePlacement(placementId: number) {
    await this.removePlacements([placementId]);
  }

  async removePlacements(placementIds: number[]) {
    if (!this.snapshot || placementIds.length === 0) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    const removedSet = new Set(placementIds);
    try {
      const snap =
        placementIds.length === 1
          ? await backendIpc.removeSongPlacement(placementIds[0])
          : await backendIpc.removeSongPlacements(placementIds);
      if (prev !== snap.script_text) this.pushUndo(prev);
      this.selectedPlacementIds = this.selectedPlacementIds.filter((id) => !removedSet.has(id));
      if (this.loopRegion && removedSet.has(this.loopRegion.placementId)) {
        this.loopRegion = null;
      }
      if (snap.compiled.placements.length === 0) {
        this.cursorBeat = 0;
      }
      await this.applySnapshot(snap);
      this.statusMessage =
        placementIds.length === 1
          ? 'Removed song from timeline'
          : `Removed ${placementIds.length} songs from timeline`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async trimPlacement(
    placementId: number,
    newStartBeat: number,
    newCueInBeat: number,
    newDurationBeats: number,
  ) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.trimSongPlacement(
        placementId,
        newStartBeat,
        newCueInBeat,
        newDurationBeats,
      );
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Trimmed song (${newDurationBeats.toFixed(2)}b)`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setPlacementPitchMode(placementId: number, pitchMode: 'KeyLock' | 'VinylWarp') {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setPlacementPitchMode(placementId, pitchMode);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Pitch mode: ${pitchMode === 'KeyLock' ? 'Key Lock' : 'Vinyl Warp'}`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async splitSelectedAtCursor() {
    if (!this.snapshot || this.selectedPlacementIds.length === 0) return;
    const selected = this.snapshot.compiled.placements.filter((p) =>
      this.selectedPlacementIds.includes(p.id),
    );
    const targets = findPlacementsStraddlingBeat(selected, this.cursorBeat);
    if (targets.length === 0) return;

    const splitBeat = this.cursorBeat;
    const pendingKeys = targets.map((p) => ({
      deck: p.deck,
      track_id: p.track_id,
      set_start_beat: p.set_start_beat,
      duration_beats: p.duration_beats,
    }));

    this.error = null;
    const prev = this.snapshot.script_text;
    const start = this.snapshot;
    let snap = start;
    try {
      for (const target of pendingKeys) {
        const match = snap.compiled.placements.find(
          (p) =>
            p.deck === target.deck &&
            p.track_id === target.track_id &&
            Math.abs(p.set_start_beat - target.set_start_beat) < 0.02 &&
            Math.abs(p.duration_beats - target.duration_beats) < 0.02,
        );
        if (!match) continue;
        snap = await backendIpc.splitSongPlacement(match.id, splitBeat);
      }
      if (prev !== snap.script_text) this.pushUndo(prev);
      this.selectedPlacementId = null;
      await this.applySnapshot(snap);
      this.statusMessage =
        pendingKeys.length > 1
          ? `Split ${pendingKeys.length} songs at ${splitBeat.toFixed(2)}b`
          : `Split song at ${splitBeat.toFixed(2)}b`;
    } catch (e) {
      this.error = String(e);
      await this.adoptPartial(prev, start, snap);
    }
  }

  /** True while songs are being rendered into a combined file. */
  bouncing = $state(false);
  /** Why rendering clips into a new file is not allowed here (set by the transition editor). */
  bounceBlockedReason: () => string | null = () => null;
  /** Songs copied with Copy/Cut, kept across projects until the app closes. */
  clipboard = $state<CopiedSong[]>([]);

  /**
   * Set while the Library is picking a song to insert after, or to replace, a song: its add
   * buttons do that instead of adding to a deck.
   */
  libraryAction = $state<{ kind: 'insert' | 'replace'; placementId: number; label: string } | null>(
    null,
  );

  /**
   * Combines the selected songs. When they are all touching parts of split songs they are
   * joined back losslessly, keeping their effects editable; any other selection of two or more
   * songs is rendered into one new file (`bounceSelectedPlacements`).
   */
  async combineSelectedPlacements() {
    if (!this.snapshot || this.selectedPlacementIds.length < 2) return;
    const selected = this.snapshot.compiled.placements.filter((p) =>
      this.selectedPlacementIds.includes(p.id),
    );
    const chains = findCombinableChains(selected);
    if (chains.reduce((n, chain) => n + chain.length, 0) < selected.length) {
      await this.bounceSelectedPlacements();
      return;
    }

    const chainSpecs = chains.map((chain) => ({
      deck: chain[0].deck,
      track_id: chain[0].track_id,
      leftStart: chain[0].set_start_beat,
      rightStarts: chain.slice(1).map((p) => p.set_start_beat),
    }));

    this.error = null;
    const prev = this.snapshot.script_text;
    const start = this.snapshot;
    let snap = start;
    try {
      let mergedCount = 0;
      for (const spec of chainSpecs) {
        for (const rightStart of spec.rightStarts) {
          const left = snap.compiled.placements.find(
            (p) =>
              p.deck === spec.deck &&
              p.track_id === spec.track_id &&
              Math.abs(p.set_start_beat - spec.leftStart) < 0.02,
          );
          const right = snap.compiled.placements.find(
            (p) =>
              p.deck === spec.deck &&
              p.track_id === spec.track_id &&
              Math.abs(p.set_start_beat - rightStart) < 0.02,
          );
          if (!left || !right) break;
          snap = await backendIpc.combineSplitPlacements(left.id, right.id);
          mergedCount++;
        }
      }
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      const nextSelected: number[] = [];
      for (const spec of chainSpecs) {
        const merged = snap.compiled.placements.find(
          (p) =>
            p.deck === spec.deck &&
            p.track_id === spec.track_id &&
            Math.abs(p.set_start_beat - spec.leftStart) < 0.02,
        );
        if (merged) nextSelected.push(merged.id);
      }
      this.selectedPlacementIds = nextSelected;
      this.statusMessage =
        mergedCount > 0 ? 'Combined selected split clips' : 'No combinable split clips found';
    } catch (e) {
      this.error = String(e);
      await this.adoptPartial(prev, start, snap);
    }
  }

  /** Renders the selected songs into one new file that takes their place (a mashup). */
  async bounceSelectedPlacements() {
    if (!this.snapshot || this.bouncing || this.selectedPlacementIds.length < 2) return;
    const blocked = this.bounceBlockedReason();
    if (blocked) {
      this.error = blocked;
      return;
    }
    const ids = [...this.selectedPlacementIds];
    const prev = this.snapshot.script_text;
    const oldTracks = new Set(Object.keys(this.snapshot.compiled.tracks));
    this.error = null;
    this.bouncing = true;
    this.statusMessage = `Rendering ${ids.length} songs into one file…`;
    try {
      const snap = await backendIpc.bouncePlacements(ids);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      // The new song is the one playing a track the mix did not have before.
      const added = snap.compiled.placements.find((p) => !oldTracks.has(p.track_id));
      this.selectedPlacementIds = added ? [added.id] : [];
      this.statusMessage = `Combined ${ids.length} songs into ${added?.track_id ?? 'a new file'}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Combine failed';
    } finally {
      this.bouncing = false;
    }
  }

  async combineSplitPlacements(leftId: number, rightId: number) {
    if (!this.snapshot) return;
    const left = this.snapshot.compiled.placements.find((p) => p.id === leftId);
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.combineSplitPlacements(leftId, rightId);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      if (left) {
        const merged = snap.compiled.placements.find(
          (p) =>
            p.deck === left.deck &&
            p.track_id === left.track_id &&
            Math.abs(p.set_start_beat - left.set_start_beat) < 0.02,
        );
        this.selectedPlacementId = merged ? merged.id : null;
      }
      this.statusMessage = 'Combined split clips';
    } catch (e) {
      this.error = String(e);
    }
  }

  async applyLoopRegion() {
    if (!this.snapshot || !this.loopRegion) return;
    const { placementId, startBeat, endBeat } = this.loopRegion;
    const count = Math.max(2, Math.min(64, Math.round(this.loopCount || 2)));
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.loopSongRegion(placementId, startBeat, endBeat, count);
      if (prev !== snap.script_text) this.pushUndo(prev);
      this.loopRegion = null;
      this.loopSelectMode = false;
      this.selectedPlacementId = null;
      await this.applySnapshot(snap);
      this.statusMessage = `Looped ${(endBeat - startBeat).toFixed(2)}b region ×${count}`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setTrackBpm(trackId: string, bpm: number) {
    if (!this.snapshot || !Number.isFinite(bpm)) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setTrackBpm(trackId, bpm);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Set ${trackId} file BPM to ${bpm.toFixed(1)}`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async resetTrackBpm(trackId: string) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.resetTrackBpm(trackId);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      const bpm = snap.compiled.tracks[trackId]?.beatgrid.bpm;
      this.statusMessage = bpm
        ? `Restored ${trackId} detected file BPM (${bpm.toFixed(1)} BPM)`
        : `Restored ${trackId} detected file BPM`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setMasterBpm(bpm: number) {
    if (!this.snapshot || !Number.isFinite(bpm)) return;
    const clamped = Math.min(240, Math.max(40, bpm));
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setMasterBpm(clamped);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = `Master tempo set to ${clamped.toFixed(1)} BPM`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setPlacementTargetBpm(placementId: number, targetBpm: number | null) {
    if (!this.snapshot) return;
    if (targetBpm !== null && !Number.isFinite(targetBpm)) return;
    const clamped = targetBpm === null ? null : Math.min(240, Math.max(40, targetBpm));
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setPlacementTargetBpm(placementId, clamped);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage =
        clamped === null
          ? 'Song target BPM reset to Master default'
          : `Song target BPM set to ${clamped.toFixed(1)} BPM`;
    } catch (e) {
      this.error = String(e);
    }
  }

  async setTempoMode(manualBpm: number | null) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setTempoMode(manualBpm);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      const scripted = (text: string) => (text.match(/^\s*(ramp|set)\s+tempo\b/gm) ?? []).length;
      const dropped = scripted(prev) - scripted(snap.script_text);
      this.statusMessage =
        (manualBpm !== null
          ? `Manual tempo lock: ${manualBpm.toFixed(1)} BPM (auto crossfade off)`
          : 'Auto tempo crossfade enabled') +
        (dropped > 0 ? ` · removed ${dropped} scripted tempo change${dropped === 1 ? '' : 's'} (${modKey}Z to undo)` : '');
    } catch (e) {
      this.error = String(e);
    }
  }

  async updateScript(text: string, save: boolean) {
    this.error = null;
    const prev = this.snapshot?.script_text;
    try {
      const snap = await backendIpc.updateScriptText(text, save);
      if (prev !== undefined && prev !== snap.script_text) {
        this.pushUndo(prev);
      }
      await this.applySnapshot(snap);
      this.statusMessage = save ? 'Saved & compiled' : 'Compiled';
    } catch (e) {
      this.error = String(e);
    }
  }

  async patchAst(patch: AstPatchPayload) {
    this.error = null;
    const prev = this.snapshot?.script_text;
    const before = this.snapshot?.compiled;
    try {
      let snap = await backendIpc.applyAstPatch(patch);
      this.isolationNote = null;
      if (before) snap = await this.isolateStems(before, snap);
      if (prev !== undefined && prev !== snap.script_text) {
        this.pushUndo(prev);
      }
      await this.applySnapshot(snap);
      this.statusMessage = this.isolationNote ?? 'Updated mix timeline';
    } catch (e) {
      this.error = String(e);
    }
  }

  /** Adds an effect keyframe; it joins the song under it on that deck. */
  async addEffectKeyframe(
    deck: string,
    beat: number,
    path: string,
    value: string,
    connected = true,
  ) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    const before = this.snapshot.compiled;
    try {
      let snap = await backendIpc.addEffectKeyframe(deck, beat, path, value, connected);
      this.isolationNote = null;
      snap = await this.isolateStems(before, snap);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = this.isolationNote ?? `Added ${connected ? '' : 'unconnected '}${path} ${connected ? 'keyframe' : 'point'} @ ${beat.toFixed(2)}b`;
    } catch (e) {
      this.error = String(e);
    }
  }

  /**
   * After an effect edit, mutes the other stems of a song whose only stem effect is on one
   * stem, or lifts those mutes once a second stem has one (see `lib/stemIsolation`). Part of
   * the same undo step as the edit.
   */
  private async isolateStems(before: CompiledMix, snap: ProjectSnapshot): Promise<ProjectSnapshot> {
    const steps = stemIsolationSteps(before, snap.compiled);
    if (steps.length === 0) return snap;
    let muted = 0;
    try {
      // Delete first, in one patch: statement ids are renumbered after each edit.
      const ids = steps.flatMap((s) => s.deleteIds);
      if (ids.length > 0) snap = await backendIpc.applyAstPatch({ kind: 'DeleteStatements', ids });
      for (const step of steps) {
        if (!step.mute) continue;
        for (const stem of step.mute.stems) {
          for (const beat of [step.mute.from, step.mute.to]) {
            snap = await backendIpc.addEffectKeyframe(step.deck, beat, `stem.${stem}`, '0%', true);
          }
          muted++;
        }
      }
    } catch (e) {
      // The user's edit went in; keep it, and the mutes that did, and say what didn't.
      this.isolationNote = `The edit is in, but the other stems could not be muted: ${e}`;
      return snap;
    }
    this.isolationNote =
      muted > 0
        ? 'One stem has an effect: the other stems are muted under it'
        : 'Stem mutes lifted: with effects on two stems, set each stem yourself';
    return snap;
  }

  /** Deletes the script statements behind a range-clear selection. */
  async clearEffects(ids: number[], summary: string) {
    if (!this.snapshot || ids.length === 0) return;
    await this.patchAst({ kind: 'DeleteStatements', ids });
    if (!this.error) {
      this.statusMessage = this.isolationNote ? `${summary} · ${this.isolationNote}` : summary;
    }
  }

  /**
   * Deselects the effect picked in the Inspector, back to plain clicks: all curves stay
   * visible, but clicking a lane selects, moves or trims songs instead of adding points.
   * Returns false if no effect was selected.
   */
  deselectEffect(): boolean {
    if (this.activeManipulation === 'all') return false;
    this.activeManipulation = 'all';
    this.statusMessage = 'Effect deselected: clicks select and move songs';
    return true;
  }

  private historyBusy = false;

  private async stepHistory(direction: 'undo' | 'redo') {
    if (this.historyBusy || !this.snapshot) return;
    const source = direction === 'undo' ? this.undoStack : this.redoStack;
    if (source.length === 0) return;
    const targetText = source[source.length - 1];
    const currentText = this.snapshot.script_text;
    this.historyBusy = true;
    this.error = null;
    try {
      const snap = await backendIpc.updateScriptText(targetText, true);
      if (direction === 'undo') {
        this.undoStack = this.undoStack.slice(0, -1);
        this.redoStack = [...this.redoStack, currentText];
        this.statusMessage = 'Undid last edit';
      } else {
        this.redoStack = this.redoStack.slice(0, -1);
        this.undoStack = [...this.undoStack, currentText];
        this.statusMessage = 'Redid edit';
      }
      await this.applySnapshot(snap);
    } catch (e) {
      this.error = String(e);
    } finally {
      this.historyBusy = false;
    }
  }

  async undo() {
    await this.stepHistory('undo');
  }

  async redo() {
    await this.stepHistory('redo');
  }

  /** What the last effect edit's automatic stem isolation did, for the status line. */
  private isolationNote: string | null = null;

  private pushUndo(prevText: string) {
    this.undoStack = [...this.undoStack.slice(-99), prevText];
    this.redoStack = [];
  }

  /**
   * Plays from `startSec` (the cursor by default). With Loop on and an In–Out range, playback
   * stays inside the range: from its start when the cursor is outside it, and back to its start
   * at its end. With Loop on and no range, the whole mix loops. Passing `endSec` (even `null`)
   * plays straight through instead.
   */
  async play(startSec?: number, endSec?: number | null) {
    if (!this.snapshot) return;
    this.error = null;
    let from = startSec ?? this.cursorSec ?? 0;
    let to: number | null = endSec ?? null;
    const looping = this.loopRange && endSec === undefined;
    let loopStart: number | null = looping ? 0 : null;
    this.playingLoop = null;

    if (looping && this.hasValidInOut) {
      try {
        const pIn = await backendIpc.beatToSeconds(this.inBeat!);
        const pOut = await backendIpc.beatToSeconds(this.outBeat!);
        if (from < pIn.sec || from >= pOut.sec) {
          from = pIn.sec;
        }
        to = pOut.sec;
        loopStart = pIn.sec;
        this.playingLoop = { inSec: pIn.sec, outSec: pOut.sec };
      } catch {
        // fallback to full range
      }
    }

    this.statusMessage = `Starting live playback from ${from.toFixed(1)}s...`;
    try {
      await backendIpc.playRange(from, to, looping, this.renderOptions, loopStart);
      this.isPlaying = true;
      this.isPaused = false;
      this.statusMessage = looping ? 'Looping' : 'Playing';
      this.startCursorPolling();
    } catch (e) {
      this.error = String(e);
      this.statusMessage = `Playback error: ${this.error}`;
    }
  }

  /** Turns looping on or off; playing carries on, inside the range or past it. */
  async setLoop(on: boolean) {
    if (this.loopRange === on) return;
    this.loopRange = on;
    if (this.isPlaying) await this.play(this.cursorSec);
  }

  toggleLoop() {
    void this.setLoop(!this.loopRange);
  }

  /**
   * While looping, restarts playback when the range moved, or when an edit moved its timing
   * (a tempo change before or inside it), so the loop always covers the beats it shows.
   */
  async refreshLoop() {
    if (!this.isPlaying || !this.loopRange || !this.hasValidInOut) return;
    try {
      const pIn = await backendIpc.beatToSeconds(this.inBeat!);
      const pOut = await backendIpc.beatToSeconds(this.outBeat!);
      const was = this.playingLoop;
      if (was && Math.abs(was.inSec - pIn.sec) < 1e-4 && Math.abs(was.outSec - pOut.sec) < 1e-4) return;
      await this.play(this.cursorSec);
    } catch {
      // nothing playing to adjust
    }
  }

  async seekToBeat(beat: number) {
    if (!this.snapshot) return;
    const clampedBeat = Math.max(0, beat);
    this.cursorBeat = clampedBeat;
    try {
      const pos = await backendIpc.beatToSeconds(clampedBeat);
      this.cursorSec = pos.sec;
      this.currentBpm = pos.bpm;
      if (this.isPlaying) {
        await this.play(pos.sec);
      } else if (this.isPaused) {
        this.isPaused = false;
        await backendIpc.stopPlayback();
      }
    } catch (e) {
      this.error = String(e);
    }
  }

  async togglePlayPause() {
    if (!this.snapshot) return;
    this.error = null;
    try {
      if (this.isPlaying) {
        await backendIpc.pausePlayback(true);
        this.isPlaying = false;
        this.isPaused = true;
      } else if (this.isPaused) {
        await backendIpc.pausePlayback(false);
        this.isPlaying = true;
        this.isPaused = false;
        this.startCursorPolling();
      } else {
        await this.play();
      }
    } catch (e) {
      this.error = String(e);
    }
  }

  async stop() {
    await backendIpc.stopPlayback();
    this.isPlaying = false;
    this.isPaused = false;
    this.stopCursorPolling();
  }

  private songBoundaries(): number[] {
    const snap = this.snapshot;
    if (!snap) return [0];
    const pts = new Set<number>([0]);
    for (const p of snap.compiled.placements) {
      pts.add(p.set_start_beat);
      pts.add(p.set_start_beat + p.duration_beats);
    }
    return Array.from(pts).sort((a, b) => a - b);
  }

  async skipToMixStart() {
    await this.seekToBeat(0);
  }

  async skipToMixEnd() {
    const pts = this.songBoundaries();
    const end = pts[pts.length - 1] ?? 0;
    await this.seekToBeat(end);
  }

  async skipPrevSong() {
    const pts = this.songBoundaries();
    const cur = this.cursorBeat;
    const prev = [...pts].reverse().find((b) => b < cur - 0.5);
    await this.seekToBeat(prev ?? 0);
  }

  async skipNextSong() {
    const pts = this.songBoundaries();
    const cur = this.cursorBeat;
    const next = pts.find((b) => b > cur + 0.5);
    await this.seekToBeat(next ?? (pts[pts.length - 1] ?? 0));
  }

  async exportBundle(name: string, sliceOnly: boolean, exportCue = true) {
    if (!this.snapshot || this.isExporting) return;
    const cleanName = name.trim() || 'mix_export';
    this.error = null;
    this.isExporting = true;
    this.exportProgress = 0;
    this.lastExportDir = null;
    this.statusMessage = `Rendering 24-bit FLAC for "${cleanName}"...`;
    const unlisten = await backendIpc.onRenderProgress((f) => {
      if (this.isExporting) this.exportProgress = f;
    });
    try {
      let from: number | null = null;
      let to: number | null = null;
      if (sliceOnly && this.hasValidInOut) {
        const pIn = await backendIpc.beatToSeconds(this.inBeat!);
        const pOut = await backendIpc.beatToSeconds(this.outBeat!);
        from = pIn.sec;
        to = pOut.sec;
      }
      const dir = await backendIpc.renderBundle(
        cleanName,
        from,
        to,
        this.renderOptions,
        exportCue,
      );
      this.lastExportDir = dir;
      this.statusMessage = `Exported bundle to ${dir}`;
    } catch (e) {
      if (String(e).includes(EXPORT_CANCELLED)) {
        this.statusMessage = 'Export cancelled';
      } else {
        this.error = String(e);
        this.statusMessage = 'Export failed';
      }
    } finally {
      unlisten();
      this.isExporting = false;
      this.exportProgress = null;
    }
  }

  /** Stops the export that is rendering (the mix's or the setlist's). */
  async cancelExport() {
    try {
      await backendIpc.cancelExport();
    } catch (e) {
      this.error = String(e);
    }
  }

  async clearCache() {
    this.error = null;
    try {
      const removed = await backendIpc.clearAnalysisCache();
      this.statusMessage =
        removed === 0
          ? 'Track analysis cache is already empty'
          : `Cleared ${removed} cached track(s)`;
    } catch (e) {
      this.error = String(e);
    }
  }

  /**
   * Status text for where a loaded mix's songs came from, and an error naming the songs that
   * could not be found (they play silent until the library has them).
   */
  private trackLocationNote(snap: ProjectSnapshot): string {
    const missing = snap.missing_tracks ?? [];
    if (missing.length > 0) {
      const names = missing.slice(0, 3).map((m) => m.path.split(/[\\/]/).pop() ?? m.id);
      const more = missing.length > 3 ? ` and ${missing.length - 3} more` : '';
      this.error =
        `${missing.length} song${missing.length === 1 ? '' : 's'} not found on this computer ` +
        `or in the Library: ${names.join(', ')}${more}. Import the folder that has them in the ` +
        `Library tab and they will load.`;
    }
    const relocated = snap.relocated_tracks?.length ?? 0;
    return relocated > 0
      ? ` (${relocated} song${relocated === 1 ? '' : 's'} found through the Library)`
      : '';
  }

  /** Library files already tried for a missing song, so a mismatch is not retried forever. */
  private relinkTried = new Set<string>();

  /**
   * When the library gains a file named like one of the open mix's missing songs, recompiles
   * the mix (without saving) so the song is found there.
   */
  private async relinkMissingTracks() {
    const snap = this.snapshot;
    const missing = snap?.missing_tracks ?? [];
    if (!snap || missing.length === 0 || !this.library) return;
    const fileName = (p: string) => (p.split(/[\\/]/).pop() ?? '').toLowerCase();
    const wanted = new Set(missing.map((m) => fileName(m.path)));
    const fresh = this.library.tracks.filter(
      (t) => wanted.has(fileName(t.path)) && !this.relinkTried.has(t.path),
    );
    if (fresh.length === 0) return;
    for (const t of fresh) this.relinkTried.add(t.path);
    try {
      const next = await backendIpc.updateScriptText(snap.script_text, false);
      if (this.snapshot?.script_text !== snap.script_text) return;
      const before = missing.length;
      await this.applySnapshot(next);
      const after = next.missing_tracks?.length ?? 0;
      if (after < before) {
        if (after === 0) this.error = null;
        else this.trackLocationNote(next);
        this.statusMessage = `Found ${before - after} missing song${before - after === 1 ? '' : 's'} in the Library`;
      }
    } catch {
      // Leave the mix as it is; the next library change tries again with other files.
    }
  }

  /** Takes a snapshot the backend sent unasked (a playing setlist was edited), with waveforms
   * for any songs it adds. Clears the previous script's undo/redo history so undoing cannot
   * revert the timeline behind the regenerated setlist. */
  async adoptSnapshot(snap: ProjectSnapshot) {
    this.undoStack = [];
    this.redoStack = [];
    await this.applySnapshot(snap);
  }

  private async applySnapshot(snap: ProjectSnapshot) {
    this.snapshot = snap;
    void this.refreshLoop();
    if (this.selectedPlacementIds.length > 0) {
      const liveIds = new Set(snap.compiled.placements.map((p) => p.id));
      const pruned = this.selectedPlacementIds.filter((id) => liveIds.has(id));
      if (pruned.length !== this.selectedPlacementIds.length) {
        this.selectedPlacementIds = pruned;
      }
    }
    const nextPeaks: Record<string, PeakBucket[]> = {};
    const nextKeys: Record<string, string> = {};
    const fetches: Promise<void>[] = [];
    // A newer snapshot may arrive while these fetch: only the newest one's peaks are kept.
    const generation = ++this.peakGeneration;

    for (const [id, asset] of Object.entries(snap.compiled.tracks)) {
      const sourceKey = `${asset.path}:${asset.duration_samples}`;
      const existing = this.peaksByTrack[id];
      if (existing && existing.length > 0 && this.peakSourceKeys[id] === sourceKey) {
        nextPeaks[id] = existing;
        nextKeys[id] = sourceKey;
        continue;
      }

      const targetBuckets = Math.min(
        32768,
        Math.max(9600, Math.ceil(asset.duration_samples / 256)),
      );
      fetches.push(
        backendIpc
          .getWaveformPeaks(id, 0, asset.duration_samples, targetBuckets)
          .then((buckets) => {
            nextPeaks[id] = buckets;
            nextKeys[id] = sourceKey;
          })
          .catch(() => {
            nextPeaks[id] = [];
          }),
      );
    }

    if (fetches.length > 0) {
      await Promise.all(fetches);
    }
    if (generation !== this.peakGeneration) return;
    this.peakSourceKeys = nextKeys;
    this.peaksByTrack = nextPeaks;
    try {
      const pos = await backendIpc.beatToSeconds(this.cursorBeat);
      this.cursorSec = pos.sec;
      this.currentBpm = pos.bpm;
    } catch {
      // ignore if empty project
    }
  }

  private startCursorPolling() {
    this.stopCursorPolling();
    let inFlight = false;
    this.cursorTimer = window.setInterval(async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const c = await backendIpc.getCursor();
        this.cursorSec = c.sec;
        this.cursorBeat = c.beat;
        this.currentBpm = c.bpm;
        this.isPlaying = c.is_playing;
        if (c.error) {
          this.error = c.error;
          this.statusMessage = 'Playback error';
        }
        if (!c.is_playing) {
          this.stopCursorPolling();
        }
      } catch {
        this.stopCursorPolling();
      } finally {
        inFlight = false;
      }
    }, 33);
  }

  private stopCursorPolling() {
    if (this.cursorTimer !== null) {
      clearInterval(this.cursorTimer);
      this.cursorTimer = null;
    }
  }
}

export const projectStore = new ProjectStore();
