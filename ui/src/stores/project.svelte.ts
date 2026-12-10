import { EXPORT_CANCELLED, backendIpc } from '../ipc/client';
import { findCombinableChains, findPlacementsStraddlingBeat } from '../lib/clipSplitSeam';
import { modKey } from '../lib/platform';
import { isolationStatusNote } from '../lib/stemIsolation';
import type {
  AstPatchPayload,
  CompiledMix,
  ExportFormat,
  LibrarySnapshot,
  PeakTexels,
  ProjectSnapshot,
  StemKind,
} from '../ipc/types';
import { songsToJump } from '../lib/keyshift';
import { keyshiftStore } from './keyshift.svelte';
import { selectionStore } from './selection.svelte';
import { transportStore } from './transport.svelte';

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
  peaksByTrack = $state.raw<Record<string, PeakTexels>>({});
  error = $state<string | null>(null);
  statusMessage = $state<string>('');
  isExporting = $state(false);
  /** The mix export's progress, 0 to 1, while one renders. */
  exportProgress = $state<number | null>(null);
  lastExportDir = $state<string | null>(null);
  activeManipulation = $state<ManipulationKind>('all');
  undoStack = $state<string[]>([]);
  redoStack = $state<string[]>([]);

  private peakSourceKeys: Record<string, string> = {};
  private peakGeneration = 0;

  constructor() {
    transportStore.configure({
      onStatus: (message) => {
        this.statusMessage = message;
      },
      onError: (err) => {
        this.error = err;
      },
    });
  }

  selectAllPlacements() {
    if (!this.snapshot) return;
    selectionStore.replaceSelection(this.snapshot.compiled.placements.map((p) => p.id));
    if (selectionStore.selectedPlacementIds.length > 0) {
      this.statusMessage = `Selected all ${selectionStore.selectedPlacementIds.length} songs`;
    }
  }

  async openProject(path: string) {
    this.error = null;
    this.statusMessage = `Loading ${path}...`;
    try {
      const snap = await backendIpc.openProject(path);
      this.undoStack = [];
      this.redoStack = [];
      selectionStore.clearPlacementSelection();
      transportStore.setInOutRange(null, null);
      await this.applySnapshot(snap);
      this.statusMessage = `Loaded ${path}${this.trackLocationNote(snap)}`;
    } catch (e) {
      this.error = String(e);
      this.statusMessage = 'Load failed';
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
    this.error = null;
    const prev = snap.script_text;
    try {
      const next = await backendIpc.setClipStemMute(placementId, stem, mute);
      if (prev !== next.script_text) this.pushUndo(prev);
      await this.applySnapshot(next);
    } catch (e) {
      this.error = String(e);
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
    this.error = null;
    const prev = snap.script_text;
    try {
      const next = await backendIpc.toggleClipStemSolo(placementId, stem);
      if (prev !== next.script_text) this.pushUndo(prev);
      await this.applySnapshot(next);
    } catch (e) {
      this.error = String(e);
    }
  }

  async setDeckCount(count: number) {
    if (!this.snapshot) return;
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.setDeckCount(count);
      if (prev !== snap.script_text) this.pushUndo(prev);
      transportStore.pruneDecks(snap.compiled.decks);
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
      selectionStore.setSelectedPlacement(added ? added.id : null);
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
    const ids = [...selectionStore.selectedPlacementIds];
    if (!this.snapshot || ids.length === 0) return false;
    this.error = null;
    try {
      const copied = await backendIpc.copySongs(ids);
      selectionStore.setClipboard(copied);
      const n = copied.length;
      this.statusMessage = `Copied ${n} song${n === 1 ? '' : 's'}`;
      return true;
    } catch (e) {
      this.error = String(e);
      return false;
    }
  }

  /** Copies the selected songs, then removes them. */
  async cutSelectedPlacements() {
    const ids = [...selectionStore.selectedPlacementIds];
    if (!(await this.copySelectedPlacements())) return;
    await this.removePlacements(ids);
    const n = selectionStore.clipboard.length;
    this.statusMessage = `Cut ${n} song${n === 1 ? '' : 's'}`;
  }

  /**
   * Pastes the copied songs with the earliest at `atBeat`, on `deck` when given (the others
   * keep their decks relative to it), else on their own decks or wherever they all fit, and
   * selects them.
   */
  async pasteClipboard(atBeat: number, deck: string | null = null) {
    if (!this.snapshot || selectionStore.clipboard.length === 0) return;
    const key = (p: { track_id: string; deck: string; set_start_beat: number }) =>
      `${p.track_id}|${p.deck}|${p.set_start_beat.toFixed(3)}`;
    const before = new Set(this.snapshot.compiled.placements.map(key));
    const prev = this.snapshot.script_text;
    this.error = null;
    try {
      const snap = await backendIpc.pasteSongs(selectionStore.clipboard, Math.max(0, atBeat), deck);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      selectionStore.replaceSelection(
        snap.compiled.placements.filter((p) => !before.has(key(p))).map((p) => p.id),
      );
      const n = selectionStore.clipboard.length;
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
      selectionStore.replaceSelection(selectionStore.selectedPlacementIds.filter((id) => !removedSet.has(id)));
      if (selectionStore.loopRegion && removedSet.has(selectionStore.loopRegion.placementId)) {
        selectionStore.setLoopRegion(null);
      }
      if (snap.compiled.placements.length === 0) {
        transportStore.setCursorPreview(0);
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
    if (!this.snapshot || selectionStore.selectedPlacementIds.length === 0) return;
    const selected = this.snapshot.compiled.placements.filter((p) =>
      selectionStore.isPlacementSelected(p.id),
    );
    const targets = findPlacementsStraddlingBeat(selected, transportStore.cursorBeat);
    if (targets.length === 0) return;

    const splitBeat = transportStore.cursorBeat;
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
      selectionStore.setSelectedPlacement(null);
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
    if (!this.snapshot || selectionStore.selectedPlacementIds.length < 2) return;
    const selected = this.snapshot.compiled.placements.filter((p) =>
      selectionStore.isPlacementSelected(p.id),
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
    }));

    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.combineSplitChains(chains.map((chain) => chain.map((p) => p.id)));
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
      selectionStore.replaceSelection(nextSelected);
      this.statusMessage =
        chainSpecs.length > 0 ? 'Combined selected split clips' : 'No combinable split clips found';
    } catch (e) {
      this.error = String(e);
    }
  }

  /** Renders the selected songs into one new file that takes their place (a mashup). */
  async bounceSelectedPlacements() {
    if (!this.snapshot || this.bouncing || selectionStore.selectedPlacementIds.length < 2) return;
    if (this.snapshot.doc_kind === 'TransitionWorkspace') {
      const onSongDecks = this.snapshot.compiled.placements.some(
        (p) => selectionStore.isPlacementSelected(p.id) && (p.deck === 'A' || p.deck === 'B'),
      );
      if (onSongDecks) {
        this.error =
          "Can't combine the transition's songs (decks A and B) into a file: they must stay the two library songs. Copy them to deck C or D first to make a clip from them, or put split parts back end to end.";
        return;
      }
    }
    const ids = [...selectionStore.selectedPlacementIds];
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
      selectionStore.setSelectedPlacement(added ? added.id : null);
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
        selectionStore.setSelectedPlacement(merged ? merged.id : null);
      }
      this.statusMessage = 'Combined split clips';
    } catch (e) {
      this.error = String(e);
    }
  }

  async applyLoopRegion() {
    if (!this.snapshot || !selectionStore.loopRegion) return;
    const { placementId, startBeat, endBeat } = selectionStore.loopRegion;
    const count = Math.max(2, Math.min(64, Math.round(selectionStore.loopCount || 2)));
    this.error = null;
    const prev = this.snapshot.script_text;
    try {
      const snap = await backendIpc.loopSongRegion(placementId, startBeat, endBeat, count);
      if (prev !== snap.script_text) this.pushUndo(prev);
      selectionStore.setLoopSelectMode(false);
      selectionStore.setSelectedPlacement(null);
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
      const snap = await backendIpc.applyAstPatch(patch);
      this.isolationNote = before ? isolationStatusNote(before, snap.compiled) : null;
      if (prev !== undefined && prev !== snap.script_text) {
        this.pushUndo(prev);
      }
      await this.applySnapshot(snap);
      this.statusMessage = this.isolationNote ?? 'Updated mix timeline';
      await this.followKeyshiftMotion(before);
    } catch (e) {
      this.error = String(e);
    }
  }

  /**
   * In Jump mode, keyshift just drawn or moved on a song jumps between its points like the
   * rest of it. Part of the same edit: one undo takes back both.
   */
  private async followKeyshiftMotion(before: CompiledMix | undefined) {
    if (this.activeManipulation !== 'pitch.shift' || keyshiftStore.motion !== 'jump' || !this.snapshot) return;
    for (const song of songsToJump(before, this.snapshot.compiled)) {
      const snap = await backendIpc.applyAstPatch({ kind: 'SetSongKeyshiftMotion', song, jump: true });
      await this.applySnapshot(snap);
    }
  }

  /** Makes a song's keyshift jump between its points, or glide. */
  async setSongKeyshiftMotion(song: number, jump: boolean, label: string) {
    const prev = this.snapshot?.script_text;
    await this.patchAst({ kind: 'SetSongKeyshiftMotion', song, jump });
    if (!this.error && prev !== this.snapshot?.script_text) {
      this.statusMessage = `${label}: keyshift ${jump ? 'jumps' : 'glides'} between its points`;
    }
  }

  /** Shifts a whole song by `semitones`, replacing its keyshift (`0` removes it). */
  async setSongKeyshift(song: number, semitones: number, label: string) {
    await this.patchAst({ kind: 'SetSongKeyshift', song, semitones });
    if (!this.error) {
      const v = Number(semitones.toFixed(2)) + 0;
      this.statusMessage =
        v === 0 ? `${label}: back to its own key` : `${label}: shifted ${v > 0 ? '+' : ''}${v} semitones`;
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
      const snap = await backendIpc.addEffectKeyframe(deck, beat, path, value, connected);
      this.isolationNote = isolationStatusNote(before, snap.compiled);
      if (prev !== snap.script_text) this.pushUndo(prev);
      await this.applySnapshot(snap);
      this.statusMessage = this.isolationNote ?? `Added ${connected ? '' : 'unconnected '}${path} ${connected ? 'keyframe' : 'point'} @ ${beat.toFixed(2)}b`;
      await this.followKeyshiftMotion(before);
    } catch (e) {
      this.error = String(e);
    }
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

  async exportBundle(name: string, sliceOnly: boolean, exportCue = true, format: ExportFormat = 'flac') {
    if (!this.snapshot || this.isExporting) return;
    const cleanName = name.trim() || 'mix_export';
    this.error = null;
    this.isExporting = true;
    this.exportProgress = 0;
    this.lastExportDir = null;
    const fmtLabel = format === 'mp3' ? '320 kbps MP3' : '24-bit FLAC';
    this.statusMessage = `Rendering ${fmtLabel} for "${cleanName}"...`;
    const unlisten = await backendIpc.onRenderProgress((f) => {
      if (this.isExporting) this.exportProgress = f;
    });
    try {
      let from: number | null = null;
      let to: number | null = null;
      if (sliceOnly && transportStore.hasValidInOut) {
        const pIn = await backendIpc.beatToSeconds(transportStore.inBeat!);
        const pOut = await backendIpc.beatToSeconds(transportStore.outBeat!);
        from = pIn.sec;
        to = pOut.sec;
      }
      const dir = await backendIpc.renderBundle(
        cleanName,
        from,
        to,
        transportStore.renderOptions,
        exportCue,
        format,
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
  async relinkMissingTracks(libSnap: LibrarySnapshot) {
    const snap = this.snapshot;
    const missing = snap?.missing_tracks ?? [];
    if (!snap || missing.length === 0 || !libSnap) return;
    const fileName = (p: string) => (p.split(/[\\/]/).pop() ?? '').toLowerCase();
    const wanted = new Set(missing.map((m) => fileName(m.path)));
    const fresh = libSnap.tracks.filter(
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
   * for any songs it adds. Ignores events for a different document or older generation and
   * clears stale undo/redo history so undoing cannot revert behind the regenerated setlist. */
  async adoptSnapshot(snap: ProjectSnapshot) {
    if (this.snapshot) {
      if (this.snapshot.script_path !== snap.script_path) return;
      if ((snap.generation ?? 0) < (this.snapshot.generation ?? 0)) return;
    }
    this.undoStack = [];
    this.redoStack = [];
    await this.applySnapshot(snap);
  }

  private songBoundaries(snap: ProjectSnapshot): number[] {
    const pts = new Set<number>([0]);
    for (const p of snap.compiled.placements) {
      pts.add(p.set_start_beat);
      pts.add(p.set_start_beat + p.duration_beats);
    }
    return Array.from(pts).sort((a, b) => a - b);
  }

  private async applySnapshot(snap: ProjectSnapshot) {
    this.snapshot = snap;
    const boundaries = this.songBoundaries(snap);
    transportStore.bindDocument(true, boundaries);
    void transportStore.refreshLoop();
    selectionStore.prune(new Set(snap.compiled.placements.map((p) => p.id)));
    const nextPeaks: Record<string, PeakTexels> = {};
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
            nextPeaks[id] = new Uint8Array(0);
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
      const pos = await backendIpc.beatToSeconds(transportStore.cursorBeat);
      transportStore.bindDocument(true, boundaries, pos);
    } catch {
      // ignore if empty project
    }
  }
}

export const projectStore = new ProjectStore();
