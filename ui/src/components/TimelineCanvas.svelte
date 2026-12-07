<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import { open, save } from '@tauri-apps/plugin-dialog';
  import DeckHeaderColumn from './DeckHeaderColumn.svelte';
  import MinimapNavBar from './MinimapNavBar.svelte';
  import { MANIP_SPECS, formatBarBeat, type ManipSpec } from '../lib/manipSpecs';
  import {
    curveShape,
    curveTypeForTension,
    draggedSCurveTension,
    formatDslCurveForTension,
    initialCurveTension,
    perpendicularDistToSegmentLine,
  } from '../lib/curves';
  import { draggedDeckHeight, hitDeckBoundary } from '../lib/deckLayout';
  import {
    canDrawInitialPoints,
    connectableNeighbors,
    effectPlacementBounds,
    findNearestKeyframeHit,
    isKeyframeUnconnected,
    isSegmentConnected,
    keyframeDragBounds,
    pendingPlacementBounds,
    type ConnectCandidate,
  } from '../lib/effectPlacement';
  import {
    computeSyncedMoves,
    selectPlacementsInBox,
    type SyncedMoveResult,
  } from '../lib/placementSelection';
  import { selectEffectsInRange, targetDeck, type EffectSelection } from '../lib/effectRange';
  import { WebGlWaveformRenderer, type GlClipDraw } from '../lib/glWaveform';
  import { buildSongColorMap, songColorByIndex } from '../lib/songColors';
  import {
    collectCombinableSplitSeams,
    findCombinableChains,
    findHitSplitSeam,
    findPlacementsStraddlingBeat,
  } from '../lib/clipSplitSeam';
  import { formatDeckClipLabel, formatTrackDisplayName } from '../lib/trackLabel';
  import { projectStore } from '../stores/project.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import type { TutorialId } from '../tutorials/index.ts';
  import { tutorial, tutorialRegions } from '../tutorials/tutorial.ts';
  import type { AstOrigin, AutomationTrack, Keyframe, TrackPlacement } from '../ipc/types';

  const RULER_H = 26;
  const TEMPO_H = 22;
  const HEADER_H = RULER_H + TEMPO_H;
  const CLIP_PAD_Y = 4;

  let headerCanvasEl = $state<HTMLCanvasElement | null>(null);
  let glCanvasEl = $state<HTMLCanvasElement | null>(null);
  let lanesCanvasEl = $state<HTMLCanvasElement | null>(null);
  let overlayCanvasEl = $state<HTMLCanvasElement | null>(null);
  let scrollWrapEl = $state<HTMLDivElement | null>(null);
  let lanesStageEl = $state<HTMLDivElement | null>(null);

  let headerCacheEl: HTMLCanvasElement | null = null;
  let glRenderer: WebGlWaveformRenderer | null = null;

  let hoverCursor = $state<
    | 'default'
    | 'crosshair'
    | 'grab'
    | 'pointer'
    | 'ns-resize'
    | 'move'
    | 'ew-resize'
    | 'col-resize'
    | 'row-resize'
  >('default');

  let hoveredSplitSeam = $state<{
    deckId: string;
    leftId: number;
    rightId: number;
    seamBeat: number;
  } | null>(null);

  let draggingDeckHeight = $state<{
    boundaryIdx: number;
    startY: number;
    startHeight: number;
    wasCustom: boolean;
  } | null>(null);

  /** The top of the ruler where the loop (cycle) range sits: drag it to move the range. */
  const CYCLE_BAND_H = 10;
  /** How near an edge of the loop range counts as grabbing it, in pixels. */
  const CYCLE_EDGE_PX = 5;

  let draggingRuler = $state<
    | { mode: 'scrub' }
    // Pressed on the ruler: a click moves the playhead, a drag makes a loop range.
    | { mode: 'press'; anchorBeat: number; x0: number }
    | { mode: 'inout'; anchorBeat: number }
    | { mode: 'cycle-edge'; edge: 'in' | 'out' }
    | { mode: 'cycle-move'; grabBeat: number; in0: number; out0: number; x0: number; moved: boolean }
    | null
  >(null);

  let draggingLoop = $state<{
    placement: TrackPlacement;
    anchorBeat: number;
    startBeat: number;
    endBeat: number;
  } | null>(null);

  let draggingPlacement = $state<{
    placement: TrackPlacement;
    selectedIds: number[];
    wasSelected: boolean;
    toggleOnRelease: boolean;
    modPressed: boolean;
    rippleKeyHeld: boolean;
    targetDeck: string;
    grabOffsetBeats: number;
    beat: number;
    startX: number;
    startY: number;
    hasDragged: boolean;
  } | null>(null);

  // Shift+drag on the lanes: a window; effects lying wholly inside it are cleared on release.
  /**
   * Box selection of songs, dragged from empty lane space while no effect is selected. The
   * anchor is kept in beats so the box stays put if the view pans during the drag.
   */
  let draggingBox = $state<{
    anchorBeat: number;
    anchorY: number;
    x: number;
    y: number;
    /** Selection before the drag, restored if it is cancelled. */
    priorIds: number[];
    /** Ctrl/Cmd+drag adds the boxed songs to the prior selection. */
    additive: boolean;
    hasDragged: boolean;
  } | null>(null);

  /** Right-click menu for the selected song(s), at the pointer's client position. */
  /** The right-click menu: on a song, or (`paste` set) on empty lane space to paste there. */
  let clipMenu = $state<{
    clientX: number;
    clientY: number;
    paste: { beat: number; deck: string } | null;
  } | null>(null);
  /** The song a Library drag will be inserted after (Ripple on, or Ctrl/Cmd held). */
  let dropInsertTarget = $state<TrackPlacement | null>(null);
  let clipMenuEl = $state<HTMLDivElement | null>(null);
  let clipMenuPos = $state<{ left: number; top: number }>({ left: 0, top: 0 });

  let draggingClear = $state<{
    anchorBeat: number;
    beat: number;
    anchorDeck: number;
    deck: number;
  } | null>(null);

  let draggingTrim = $state<{
    placement: TrackPlacement;
    side: 'left' | 'right';
    startBeat: number;
    cueInBeat: number;
    durationBeats: number;
    minFullBeat: number;
    maxFullBeat: number;
    startX: number;
    hasDragged: boolean;
    combineSeam: { leftId: number; rightId: number } | null;
  } | null>(null);

  let draggingKf = $state<
    | {
        mode: 'keyframe';
        deckId: string;
        spec: ManipSpec;
        track: AutomationTrack;
        kf: Keyframe;
        kfIndex: number;
        minBeat: number;
        maxBeat: number;
        beat: number;
        norm: number;
        startX: number;
        startY: number;
        hasDragged: boolean;
      }
    | {
        mode: 'line';
        deckId: string;
        spec: ManipSpec;
        minBeat: number;
        maxBeat: number;
        beat: number;
        norm: number;
        startX: number;
        startY: number;
        hasDragged: boolean;
        insertSegment: { left: Keyframe; right: Keyframe };
      }
    | {
        mode: 'curve';
        deckId: string;
        spec: ManipSpec;
        left: Keyframe;
        right: Keyframe;
        x0: number;
        yA: number;
        x1: number;
        yB: number;
        initialTension: number;
        startDistPx: number;
        tension: number;
        cursorX: number;
        cursorY: number;
        minBeat: number;
        maxBeat: number;
        beat: number;
        norm: number;
        startX: number;
        startY: number;
        hasDragged: boolean;
      }
    | null
  >(null);

  /** Two-click effect placement state: after click 1 places a point, tracks click 2 live. */
  let pendingAnchor = $state<{
    deckId: string;
    spec: ManipSpec;
    songId: number | null;
    songZeroBeat: number;
    minBeat: number;
    maxBeat: number;
    anchorOrigin: AstOrigin;
    anchorBeat: number;
    anchorValue: number;
    previewBeat: number;
    previewNorm: number;
    snapTarget: ConnectCandidate | null;
  } | null>(null);

  function visibleSpecs(): ManipSpec[] {
    if (projectStore.activeManipulation === 'all') return MANIP_SPECS;
    return MANIP_SPECS.filter((s) => s.kind === projectStore.activeManipulation);
  }

  function beatToX(beat: number, pxPerBeat: number): number {
    return (beat - uiStore.viewStartBeat) * pxPerBeat;
  }

  function xToBeat(x: number, pxPerBeat: number): number {
    return uiStore.viewStartBeat + x / pxPerBeat;
  }

  function valToY(laneTop: number, laneH: number, norm: number): number {
    const pad = 10;
    return laneTop + laneH - pad - norm * (laneH - pad * 2);
  }

  function yToNorm(laneTop: number, laneH: number, y: number): number {
    const pad = 10;
    return Math.min(1, Math.max(0, (laneTop + laneH - pad - y) / Math.max(1, laneH - pad * 2)));
  }

  /** Mix beat of a song's beat 0 (its first downbeat): its effects are timed from here. */
  function songZeroBeat(p: TrackPlacement): number {
    return p.set_start_beat - p.track_cue_in_beat;
  }

  /** The song whose `play` block owns a keyframe, if any. */
  function owningSong(kf: Keyframe): TrackPlacement | undefined {
    const id = kf.origin?.song;
    if (id === null || id === undefined) return undefined;
    return projectStore.snapshot?.compiled.placements.find((p) => p.id === id);
  }

  /** The script's beat notation: `150b`, `150.5b`, or `-1.5b` for pre-downbeat positions. */
  function fmtBeats(beat: number): string {
    const clean = Math.abs(beat) < 1e-4 ? 0 : beat;
    const str = clean.toFixed(4).replace(/0+$/, '').replace(/\.$/, '');
    return `${str === '-0' ? '0' : str}b`;
  }

  /** What the range-clear window currently covers. */
  function clearWindow() {
    if (!draggingClear) return null;
    return {
      lo: Math.min(draggingClear.anchorBeat, draggingClear.beat),
      hi: Math.max(draggingClear.anchorBeat, draggingClear.beat),
      firstDeck: Math.min(draggingClear.anchorDeck, draggingClear.deck),
      lastDeck: Math.max(draggingClear.anchorDeck, draggingClear.deck),
    };
  }

  /** The effects the range-clear window would remove (only those wholly inside it). */
  function clearSelection(): EffectSelection | null {
    const snap = projectStore.snapshot;
    const win = clearWindow();
    if (!snap || !win) return null;
    const decks = snap.compiled.decks.slice(win.firstDeck, win.lastDeck + 1);
    // With one parameter shown, only its lanes are cleared; with all shown, every effect lane.
    const specs = visibleSpecs();
    const include =
      projectStore.activeManipulation === 'all'
        ? () => true
        : (t: AutomationTrack) => specs.some((s) => s.matches(t.target, targetDeck(t.target) ?? ''));
    return selectEffectsInRange(snap.compiled, win.lo, win.hi, decks, include);
  }

  function distToSegment(
    px: number,
    py: number,
    x1: number,
    y1: number,
    x2: number,
    y2: number,
  ): number {
    const dx = x2 - x1;
    const dy = y2 - y1;
    const lenSq = dx * dx + dy * dy;
    if (lenSq === 0) return Math.hypot(px - x1, py - y1);
    const t = Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / lenSq));
    return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
  }

  /** Distance from (px, py) to the lane segment from `k0` to `k1`, in the shape it is drawn. */
  function distToCurve(
    px: number,
    py: number,
    spec: ManipSpec,
    y0: number,
    laneH: number,
    k0: Keyframe,
    k1: Keyframe,
    pxPerBeat: number,
  ): number {
    const xa = beatToX(k0.time.beat, pxPerBeat);
    const xb = beatToX(k1.time.beat, pxPerBeat);
    if (px < Math.min(xa, xb) - 12 || px > Math.max(xa, xb) + 12) return Infinity;
    const yOf = (v: number) => valToY(y0, laneH, spec.toNorm(v));
    if (k0.curve === 'Step') {
      return Math.min(
        distToSegment(px, py, xa, yOf(k0.value), xb, yOf(k0.value)),
        distToSegment(px, py, xb, yOf(k0.value), xb, yOf(k1.value)),
      );
    }
    const steps = Math.min(256, Math.max(1, Math.ceil(Math.abs(xb - xa) / 3)));
    let best = Number.POSITIVE_INFINITY;
    let lx = xa;
    let ly = yOf(k0.value);
    for (let k = 1; k <= steps; k++) {
      const u = k / steps;
      const nx = xa + (xb - xa) * u;
      const ny = yOf(k0.value + (k1.value - k0.value) * curveShape(k0.curve, u));
      best = Math.min(best, distToSegment(px, py, lx, ly, nx, ny));
      lx = nx;
      ly = ny;
    }
    return best;
  }

  function evalMixBpmAtBeat(beat: number): number {
    const snap = projectStore.snapshot;
    if (!snap) return 128;
    const tempoAuto = snap.compiled.automations.find((a) => a.target === 'MasterTempoBpm');
    if (tempoAuto && tempoAuto.keyframes.length > 0) {
      const kfs = tempoAuto.keyframes;
      if (beat <= kfs[0].time.beat) return kfs[0].value;
      if (beat >= kfs[kfs.length - 1].time.beat) return kfs[kfs.length - 1].value;
      for (let i = 0; i < kfs.length - 1; i++) {
        const k0 = kfs[i];
        const k1 = kfs[i + 1];
        if (beat >= k0.time.beat && beat <= k1.time.beat) {
          const span = Math.max(1e-6, k1.time.beat - k0.time.beat);
          const t = (beat - k0.time.beat) / span;
          return k0.value + (k1.value - k0.value) * curveShape(k0.curve, t);
        }
      }
    }
    const firstPlacement =
      snap.compiled.placements.length > 0
        ? snap.compiled.placements.reduce((earliest, p) =>
            p.set_start_beat < earliest.set_start_beat ? p : earliest,
          )
        : undefined;
    if (snap.compiled.tempo_mode === 'AutoCrossfade' && firstPlacement?.target_bpm != null) {
      return firstPlacement.target_bpm;
    }
    return snap.compiled.initial_bpm ?? projectStore.currentBpm;
  }

  function drawHeaderStatic() {
    if (!headerCanvasEl) return;
    const width = headerCanvasEl.clientWidth;
    if (width <= 0) return;

    const dpr = window.devicePixelRatio || 1;
    const pxW = Math.round(width * dpr);
    const pxH = Math.round(HEADER_H * dpr);
    if (!headerCacheEl) headerCacheEl = document.createElement('canvas');
    if (headerCacheEl.width !== pxW || headerCacheEl.height !== pxH) {
      headerCacheEl.width = pxW;
      headerCacheEl.height = pxH;
    }

    const ctx = headerCacheEl.getContext('2d');
    if (!ctx) return;

    ctx.save();
    ctx.scale(dpr, dpr);

    // Ruler background
    ctx.fillStyle = '#18181b';
    ctx.fillRect(0, 0, width, RULER_H);
    // Tempo strip background
    ctx.fillStyle = '#101014';
    ctx.fillRect(0, RULER_H, width, TEMPO_H);

    const visBeats = uiStore.visibleBeats;
    const pxPerBeat = width / visBeats;
    const viewStart = uiStore.viewStartBeat;
    const viewEnd = viewStart + visBeats;
    const maxBeats = uiStore.totalBeats();

    // [In .. Out] loop range on the ruler: amber while looping, grey when not.
    if (projectStore.hasValidInOut) {
      const ix0 = Math.max(0, beatToX(projectStore.inBeat!, pxPerBeat));
      const ix1 = Math.min(width, beatToX(projectStore.outBeat!, pxPerBeat));
      if (ix1 > ix0) {
        const on = projectStore.loopRange;
        ctx.fillStyle = on ? 'rgba(245, 158, 11, 0.18)' : 'rgba(161, 161, 170, 0.12)';
        ctx.fillRect(ix0, 0, ix1 - ix0, RULER_H);
        ctx.fillStyle = on ? 'rgba(245, 158, 11, 0.85)' : 'rgba(161, 161, 170, 0.45)';
        ctx.fillRect(ix0, 0, ix1 - ix0, CYCLE_BAND_H);
        ctx.fillStyle = on ? '#f59e0b' : '#71717a';
        ctx.fillRect(ix0, 0, 2, RULER_H);
        ctx.fillRect(ix1 - 2, 0, 2, RULER_H);
      }
    }

    // Ruler ticks & bar labels
    ctx.font = '10px ui-monospace, monospace';
    const stepBeats =
      visBeats <= 4
        ? 0.25
        : visBeats <= 16
          ? 0.5
          : visBeats <= 32
            ? 1
            : visBeats <= 96
              ? 4
              : 16;
    const firstGrid = Math.floor(viewStart / stepBeats) * stepBeats;
    for (let b = firstGrid; b <= viewEnd; b += stepBeats) {
      if (b < 0 || b > maxBeats) continue;
      const x = beatToX(b, pxPerBeat);
      const isBar = Math.abs(b % 4) < 1e-6;
      const isBeat = Math.abs(b % 1) < 1e-6;
      const isPhrase = Math.abs(b % 16) < 1e-6;

      ctx.strokeStyle = isPhrase ? '#52525b' : isBar ? '#3f3f46' : '#27272a';
      ctx.beginPath();
      ctx.moveTo(x, isBar ? 4 : isBeat ? 14 : 19);
      ctx.lineTo(x, RULER_H);
      ctx.stroke();

      if (isBar && (visBeats <= 80 || isPhrase)) {
        ctx.fillStyle = '#a1a1aa';
        ctx.fillText(`bar ${Math.round(b / 4) + 1}`, x + 4, 16);
      } else if (!isBar && isBeat && visBeats <= 16) {
        const barNum = Math.floor(b / 4) + 1;
        const beatNum = Math.round(b % 4) + 1;
        ctx.fillStyle = '#71717a';
        ctx.fillText(`${barNum}.${beatNum}`, x + 3, 16);
      }
    }

    // Ruler bottom divider
    ctx.strokeStyle = '#27272a';
    ctx.beginPath();
    ctx.moveTo(0, RULER_H);
    ctx.lineTo(width, RULER_H);
    ctx.stroke();

    // Master Tempo Curve Strip (RULER_H .. HEADER_H)
    if (projectStore.snapshot) {
      const steps = Math.min(160, Math.max(32, Math.floor(width / 8)));
      let minBpm = Infinity;
      let maxBpm = -Infinity;
      const samples: { x: number; bpm: number }[] = [];
      for (let i = 0; i <= steps; i++) {
        const x = (i / steps) * width;
        const beat = xToBeat(x, pxPerBeat);
        const bpm = evalMixBpmAtBeat(beat);
        minBpm = Math.min(minBpm, bpm);
        maxBpm = Math.max(maxBpm, bpm);
        samples.push({ x, bpm });
      }
      const span = Math.max(4, maxBpm - minBpm);
      const mid = (minBpm + maxBpm) * 0.5;
      const lo = mid - span * 0.65;
      const hi = mid + span * 0.65;

      ctx.strokeStyle = '#e4e4e7';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      samples.forEach((pt, idx) => {
        const norm = (pt.bpm - lo) / Math.max(0.1, hi - lo);
        const y = RULER_H + TEMPO_H - 3 - norm * (TEMPO_H - 6);
        if (idx === 0) ctx.moveTo(pt.x, y);
        else ctx.lineTo(pt.x, y);
      });
      ctx.stroke();
      ctx.lineWidth = 1;

      ctx.fillStyle = '#71717a';
      const tempoText =
        Math.abs(maxBpm - minBpm) < 0.05
          ? `${minBpm.toFixed(1)} BPM`
          : `${minBpm.toFixed(1)}–${maxBpm.toFixed(1)} BPM`;
      ctx.fillText(tempoText, 6, RULER_H + 14);
    }

    ctx.restore();
  }

  function drawHeaderPlayhead() {
    if (!headerCanvasEl) return;
    const ctx = headerCanvasEl.getContext('2d');
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const width = headerCanvasEl.clientWidth;
    if (width <= 0) return;

    const pxW = Math.round(width * dpr);
    const pxH = Math.round(HEADER_H * dpr);
    if (headerCanvasEl.width !== pxW || headerCanvasEl.height !== pxH) {
      headerCanvasEl.width = pxW;
      headerCanvasEl.height = pxH;
      drawHeaderStatic();
    }

    ctx.save();
    if (headerCacheEl && headerCacheEl.width === pxW && headerCacheEl.height === pxH) {
      ctx.drawImage(headerCacheEl, 0, 0);
    } else {
      ctx.clearRect(0, 0, pxW, pxH);
    }
    ctx.scale(dpr, dpr);

    // Playhead cap & vertical line across Ruler + Tempo strip
    const pxPerBeat = width / uiStore.visibleBeats;
    const px = beatToX(projectStore.cursorBeat, pxPerBeat);
    if (px >= -6 && px <= width + 6) {
      ctx.fillStyle = '#ef4444';
      ctx.beginPath();
      ctx.moveTo(px - 5, 0);
      ctx.lineTo(px + 5, 0);
      ctx.lineTo(px, 7);
      ctx.closePath();
      ctx.fill();

      ctx.strokeStyle = '#ef4444';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(px, 0);
      ctx.lineTo(px, HEADER_H);
      ctx.stroke();
      ctx.lineWidth = 1;
    }

    ctx.restore();
  }

  function activeDragMoves(): SyncedMoveResult | null {
    const snap = projectStore.snapshot;
    if (!draggingPlacement || !snap) return null;
    return computeSyncedMoves(
      draggingPlacement.placement,
      draggingPlacement.beat,
      draggingPlacement.targetDeck,
      snap.compiled.placements,
      draggingPlacement.selectedIds,
      snap.compiled.decks,
      { rippleFollowing: uiStore.rippleActive || draggingPlacement.rippleKeyHeld },
    );
  }

  function collectGlClips(width: number, laneH: number, pxPerBeat: number): GlClipDraw[] {
    const snap = projectStore.snapshot;
    if (!snap) return [];
    const decks = snap.compiled.decks;
    const dragMoves = activeDragMoves();
    const songColors = buildSongColorMap(snap.compiled);
    const clipH = laneH - CLIP_PAD_Y * 2;
    const out: GlClipDraw[] = [];

    decks.forEach((deckId, idx) => {
      const y0 = idx * laneH;
      const clipTop = y0 + CLIP_PAD_Y;
      const placements = snap.compiled.placements.filter((p) => {
        const moved = dragMoves?.byId.get(p.id);
        return moved ? moved.newDeck === deckId : p.deck === deckId;
      });
      for (const p of placements) {
        const isTrimmed = draggingTrim && draggingTrim.placement.id === p.id;
        const moved = dragMoves?.byId.get(p.id);
        const startBeat = isTrimmed
          ? draggingTrim!.startBeat
          : moved
            ? moved.newStartBeat
            : p.set_start_beat;
        const durBeats = isTrimmed ? draggingTrim!.durationBeats : p.duration_beats;
        const cueInBeats = isTrimmed ? draggingTrim!.cueInBeat : p.track_cue_in_beat;
        const x0 = beatToX(startBeat, pxPerBeat);
        const w = durBeats * pxPerBeat;
        if (x0 + w < 0 || x0 > width || w <= 0) continue;

        const asset = snap.compiled.tracks[p.track_id];
        const totalTrackBeats =
          asset && asset.sample_rate > 0
            ? ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60
            : durBeats;
        const downbeatBeats =
          asset && asset.sample_rate > 0
            ? (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60
            : 0;
        const startFrac = Math.max(
          0,
          Math.min(1, (downbeatBeats + cueInBeats) / Math.max(1, totalTrackBeats)),
        );
        const endFrac = Math.max(
          startFrac,
          Math.min(1, (downbeatBeats + cueInBeats + durBeats) / Math.max(1, totalTrackBeats)),
        );
        const sc = songColors.get(p.track_id) ?? songColorByIndex(0);
        const isSelected = projectStore.isPlacementSelected(p.id);
        out.push({
          trackId: p.track_id,
          x0,
          y0: clipTop,
          w,
          h: clipH,
          startFrac,
          endFrac,
          fillRgba: [sc.rgbNorm[0], sc.rgbNorm[1], sc.rgbNorm[2], isSelected ? 0.25 : 0.13],
        });
      }
    });
    return out;
  }

  function drawGlWaveforms() {
    if (!glRenderer || !glCanvasEl || !lanesCanvasEl) return;
    glRenderer.syncTracks(projectStore.peaksByTrack);
    const width = lanesCanvasEl.clientWidth;
    const decks = projectStore.snapshot?.compiled.decks ?? ['A', 'B'];
    const laneH = uiStore.laneHeight;
    const height = decks.length * laneH;
    if (width <= 0 || height <= 0) return;
    const dpr = window.devicePixelRatio || 1;
    const pxPerBeat = width / uiStore.visibleBeats;
    const clips = collectGlClips(width, laneH, pxPerBeat);
    glRenderer.render(glCanvasEl, width, height, dpr, decks.length, laneH, clips);
  }

  function drawLanesCanvas() {
    if (!lanesCanvasEl) return;
    const ctx = lanesCanvasEl.getContext('2d');
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const width = lanesCanvasEl.clientWidth;
    uiStore.lanesWidthPx = width;
    const decks = projectStore.snapshot?.compiled.decks ?? ['A', 'B'];
    const laneH = uiStore.laneHeight;
    const height = decks.length * laneH;
    if (width <= 0 || height <= 0) return;

    const pxW = Math.round(width * dpr);
    const pxH = Math.round(height * dpr);
    if (lanesCanvasEl.width !== pxW || lanesCanvasEl.height !== pxH) {
      lanesCanvasEl.width = pxW;
      lanesCanvasEl.height = pxH;
      lanesCanvasEl.style.height = `${height}px`;
    }

    const usingGpu = glRenderer !== null;
    ctx.save();
    ctx.scale(dpr, dpr);
    if (usingGpu) {
      ctx.clearRect(0, 0, width, height);
    } else {
      ctx.fillStyle = '#09090b';
      ctx.fillRect(0, 0, width, height);
      decks.forEach((_, idx) => {
        if (idx % 2 === 1) {
          ctx.fillStyle = '#0d0d10';
          ctx.fillRect(0, idx * laneH, width, laneH);
        }
      });
    }

    const maxBeats = uiStore.totalBeats();
    const visBeats = uiStore.visibleBeats;
    const pxPerBeat = width / visBeats;
    const viewStart = uiStore.viewStartBeat;
    const viewEnd = viewStart + visBeats;
    const clearSel = clearSelection();

    // Vertical grid lines
    const stepBeats =
      visBeats <= 4
        ? 0.25
        : visBeats <= 16
          ? 0.5
          : visBeats <= 32
            ? 1
            : visBeats <= 96
              ? 4
              : 16;
    const firstGrid = Math.floor(viewStart / stepBeats) * stepBeats;
    for (let b = firstGrid; b <= viewEnd; b += stepBeats) {
      if (b < 0 || b > maxBeats) continue;
      const x = beatToX(b, pxPerBeat);
      const isBar = Math.abs(b % 4) < 1e-6;
      const isPhrase = Math.abs(b % 16) < 1e-6;
      ctx.strokeStyle = isPhrase ? '#323238' : isBar ? '#222227' : '#18181c';
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, height);
      ctx.stroke();
    }

    const snap = projectStore.snapshot;
    const specs = visibleSpecs();
    const activeSingleSpec =
      projectStore.activeManipulation === 'all' ? null : specs[0] ?? null;

    if (snap) {
      const songColors = buildSongColorMap(snap.compiled);
      ctx.font = '10px ui-monospace, monospace';
      decks.forEach((deckId, idx) => {
        const y0 = idx * laneH;
        const clipTop = y0 + CLIP_PAD_Y;
        const clipH = laneH - CLIP_PAD_Y * 2;
        const clipBottom = clipTop + clipH;

        // Bottom lane divider
        ctx.strokeStyle = '#27272a';
        ctx.beginPath();
        ctx.moveTo(0, y0 + laneH);
        ctx.lineTo(width, y0 + laneH);
        ctx.stroke();

        // Neutral "no-effect" reference line when a specific parameter is selected
        if (activeSingleSpec) {
          const defVal =
            activeSingleSpec.kind === 'echo.time'
              ? snap.compiled.default_echo_beats
              : activeSingleSpec.defaultPhysical;
          const defNorm = activeSingleSpec.toNorm(defVal);
          const defY = valToY(y0, laneH, defNorm);
          ctx.save();
          ctx.strokeStyle = 'rgba(255, 255, 255, 0.11)';
          ctx.setLineDash([4, 4]);
          ctx.beginPath();
          ctx.moveTo(0, defY);
          ctx.lineTo(width, defY);
          ctx.stroke();
          ctx.restore();
        }

        const dragMoves = activeDragMoves();
        const placements = snap.compiled.placements.filter((p) => {
          const moved = dragMoves?.byId.get(p.id);
          return moved ? moved.newDeck === deckId : p.deck === deckId;
        });

        if (placements.length === 0) {
          ctx.fillStyle = '#52525b';
          ctx.fillText(
            `Deck ${deckId} — Empty • Click "+" on the Deck ${deckId} header to import FLAC`,
            14,
            y0 + laneH * 0.5 + 3,
          );
        }

        for (const p of placements) {
          const isTrimmed = draggingTrim && draggingTrim.placement.id === p.id;
          const moved = dragMoves?.byId.get(p.id);
          const startBeat = isTrimmed
            ? draggingTrim!.startBeat
            : moved
              ? moved.newStartBeat
              : p.set_start_beat;
          const durBeats = isTrimmed ? draggingTrim!.durationBeats : p.duration_beats;
          const cueInBeats = isTrimmed ? draggingTrim!.cueInBeat : p.track_cue_in_beat;
          const isSelected = projectStore.isPlacementSelected(p.id);

          // Trim re-expansion ghost outline showing full uncropped recording bounds
          if (isTrimmed) {
            const gx0 = beatToX(draggingTrim!.minFullBeat, pxPerBeat);
            const gx1 = beatToX(draggingTrim!.maxFullBeat, pxPerBeat);
            if (gx1 > gx0) {
              ctx.save();
              ctx.strokeStyle = 'rgba(56, 189, 248, 0.45)';
              ctx.setLineDash([5, 4]);
              ctx.strokeRect(gx0, clipTop + 1, gx1 - gx0, clipH - 2);
              ctx.restore();
            }
          }

          const x0 = beatToX(startBeat, pxPerBeat);
          const w = durBeats * pxPerBeat;
          if (x0 + w < 0 || x0 > width) continue;

          const drawX0 = Math.max(0, x0);
          const drawX1 = Math.min(width, x0 + w);
          const sc = songColors.get(p.track_id) ?? songColorByIndex(0);
          if (!usingGpu) {
            ctx.fillStyle = isSelected ? sc.selectedFill : sc.fill;
            ctx.fillRect(drawX0, clipTop, drawX1 - drawX0, clipH);
          }
          if (x0 <= width && x0 + w >= 0 && w >= 6) {
            const stripeW = Math.min(3, Math.max(1, drawX1 - drawX0));
            if (x0 >= -3) {
              ctx.fillStyle = sc.hex;
              ctx.fillRect(Math.max(0, x0), clipTop, stripeW, clipH);
            }
          }
          ctx.strokeStyle = sc.hex;
          ctx.lineWidth = isSelected ? 2 : 1.25;
          ctx.strokeRect(x0, clipTop, w, clipH);
          if (isSelected && w > 6 && clipH > 6) {
            ctx.strokeStyle = 'rgba(248, 250, 252, 0.85)';
            ctx.lineWidth = 1;
            ctx.strokeRect(x0 + 2, clipTop + 2, w - 4, clipH - 4);
          }
          ctx.lineWidth = 1;

          const peaks = projectStore.peaksByTrack[p.track_id] ?? [];
          const asset = snap.compiled.tracks[p.track_id];
          if (!usingGpu && peaks.length > 0 && w > 0) {
            const totalTrackBeats =
              asset && asset.sample_rate > 0
                ? ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60
                : durBeats;
            const downbeatBeats =
              asset && asset.sample_rate > 0
                ? (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60
                : 0;
            const startFrac = Math.max(
              0,
              Math.min(1, (downbeatBeats + cueInBeats) / Math.max(1, totalTrackBeats)),
            );
            const endFrac = Math.max(
              startFrac,
              Math.min(1, (downbeatBeats + cueInBeats + durBeats) / Math.max(1, totalTrackBeats)),
            );

            const midY = clipTop + clipH * 0.5;
            const amp = (clipH - 6) * 0.5;
            const barStep = 0.5; // 2x horizontal bar density (sub-pixel / retina-native columns)
            const startPx = Math.max(0, Math.floor((drawX0 - x0) / barStep) * barStep);
            const endPx = Math.min(w, Math.ceil((drawX1 - x0) / barStep) * barStep);
            const nPeaks = peaks.length;

            for (let px = startPx; px < endPx; px += barStep) {
              const frac0 = startFrac + (px / w) * (endFrac - startFrac);
              const frac1 = startFrac + ((px + barStep) / w) * (endFrac - startFrac);
              const b0 = Math.min(nPeaks - 1, Math.max(0, Math.floor(frac0 * nPeaks)));
              const b1 = Math.min(nPeaks, Math.max(b0 + 1, Math.ceil(frac1 * nPeaks)));

              let lowPeak = 0;
              let mhPeak = 0;
              let fallbackPeak = 0;
              for (let bi = b0; bi < b1; bi++) {
                const bk = peaks[bi];
                if (bk.low > lowPeak) lowPeak = bk.low;
                if (bk.mid_high > mhPeak) mhPeak = bk.mid_high;
                const env = Math.max(Math.abs(bk.max), Math.abs(bk.min));
                if (env > fallbackPeak) fallbackPeak = env;
              }

              if (lowPeak === 0 && mhPeak === 0 && fallbackPeak > 0) {
                mhPeak = fallbackPeak;
              }

              const lowH = Math.min(amp, lowPeak * amp);
              const mhH = Math.min(amp, mhPeak * amp);

              if (lowH >= mhH) {
                const outerH = Math.max(1, lowH * 2);
                ctx.fillStyle = 'rgba(249, 115, 22, 0.84)'; // Low end (< 250 Hz): warm bass orange
                ctx.fillRect(x0 + px, midY - outerH * 0.5, barStep, outerH);

                if (mhH > 0.25) {
                  const innerH = Math.max(1, Math.min(mhH, lowH * 0.72) * 2);
                  ctx.fillStyle = 'rgba(125, 211, 252, 0.90)'; // Mids & highs (>= 250 Hz): sky cyan
                  ctx.fillRect(x0 + px, midY - innerH * 0.5, barStep, innerH);
                }
              } else {
                const outerH = Math.max(1, mhH * 2);
                ctx.fillStyle = 'rgba(56, 189, 248, 0.82)'; // Mids & highs (>= 250 Hz): sky cyan
                ctx.fillRect(x0 + px, midY - outerH * 0.5, barStep, outerH);

                if (lowH > 0.25) {
                  const innerH = Math.max(1, Math.min(lowH, mhH * 0.72) * 2);
                  ctx.fillStyle = 'rgba(251, 146, 60, 0.90)'; // Low end (< 250 Hz): warm bass orange
                  ctx.fillRect(x0 + px, midY - innerH * 0.5, barStep, innerH);
                }
              }
            }
          }

          // Zoom-scaled beatmarker ticks on waveform
          if (w > 0) {
            const beatMarkerStep = uiStore.currentBeatMarkerStep();
            const customBeats = asset?.beatgrid.custom_beats_sec;

            const drawTick = (mx: number, isBar: boolean) => {
              if (mx < drawX0 || mx > drawX1) return;
              const tickH = isBar ? 6 : 3;
              ctx.strokeStyle = isBar ? 'rgba(255, 255, 255, 0.18)' : 'rgba(255, 255, 255, 0.09)';
              ctx.beginPath();
              ctx.moveTo(mx, clipTop);
              ctx.lineTo(mx, clipTop + tickH);
              ctx.moveTo(mx, clipBottom);
              ctx.lineTo(mx, clipBottom - tickH);
              ctx.stroke();
            };

            if (customBeats && customBeats.length > 0 && asset) {
              const bpm = asset.beatgrid.bpm > 0 ? asset.beatgrid.bpm : 120;
              const downbeatSec = asset.beatgrid.first_downbeat_sec;
              const subdivs = beatMarkerStep < 1 ? Math.round(1 / beatMarkerStep) : 1;
              for (let i = 0; i < customBeats.length; i++) {
                const t0 = customBeats[i];
                const sb0 = ((t0 - downbeatSec) * bpm) / 60;
                if (subdivs === 1) {
                  if (sb0 < cueInBeats || sb0 > cueInBeats + durBeats) continue;
                  const beatIdx = Math.round(sb0);
                  if (Math.abs(beatIdx) % beatMarkerStep !== 0) continue;
                  const mx = beatToX(startBeat + (sb0 - cueInBeats), pxPerBeat);
                  drawTick(mx, Math.abs(beatIdx) % 4 === 0);
                } else {
                  const tNext = i + 1 < customBeats.length ? customBeats[i + 1] : t0 + 60 / bpm;
                  const sbNext = ((tNext - downbeatSec) * bpm) / 60;
                  for (let k = 0; k < subdivs; k++) {
                    const sb = sb0 + (k / subdivs) * (sbNext - sb0);
                    if (sb < cueInBeats || sb > cueInBeats + durBeats) continue;
                    const mx = beatToX(startBeat + (sb - cueInBeats), pxPerBeat);
                    drawTick(mx, k === 0 && Math.abs(Math.round(sb0)) % 4 === 0);
                  }
                }
              }
            } else {
              const firstBeat = Math.ceil(cueInBeats / beatMarkerStep) * beatMarkerStep;
              for (let b = firstBeat; b <= cueInBeats + durBeats; b += beatMarkerStep) {
                const mx = beatToX(startBeat + (b - cueInBeats), pxPerBeat);
                drawTick(mx, Math.abs(b - Math.round(b / 4) * 4) < 1e-4);
              }
            }
          }

          // Clip title pill badge: <song_name> - <artist_name> - <bpm> - <key>
          const clipPlayBpm =
            p.sync_mode === 'FreeRun'
              ? (asset?.beatgrid.bpm ?? evalMixBpmAtBeat(startBeat))
              : snap.compiled.tempo_mode === 'Manual'
                ? (snap.compiled.initial_bpm ?? projectStore.currentBpm)
                : (p.target_bpm ?? evalMixBpmAtBeat(startBeat));
          const clipInfo = formatDeckClipLabel({
            trackId: p.track_id,
            asset,
            mixBpm: clipPlayBpm,
            libraryTracks: projectStore.library?.tracks,
          });
          const pillX = Math.max(6, x0 + 6);
          const maxPillW = x0 + w - pillX + 2;
          if (pillX < x0 + w - 24 && maxPillW > 18) {
            const prefixText = clipInfo.keyLabel ? `${clipInfo.prefixText} - ` : clipInfo.prefixText;
            const prefixW = ctx.measureText(prefixText).width;
            const keyPadX = 5;
            const keyGap = 2;
            const keyW = clipInfo.keyLabel ? ctx.measureText(clipInfo.keyLabel).width + keyPadX * 2 : 0;
            const totalW = 11 + prefixW + (clipInfo.keyLabel ? keyW + keyGap : 0) + 5;
            const pillW = Math.min(totalW, maxPillW);

            ctx.save();
            ctx.beginPath();
            ctx.rect(pillX - 3, clipTop + 4, pillW, 15);
            ctx.clip();

            ctx.fillStyle = 'rgba(9, 9, 11, 0.84)';
            ctx.fillRect(pillX - 3, clipTop + 4, pillW, 15);
            ctx.fillStyle = sc.hex;
            ctx.fillRect(pillX, clipTop + 8, 7, 7);
            ctx.fillStyle = '#f4f4f5';
            ctx.fillText(prefixText, pillX + 11, clipTop + 15);

            if (clipInfo.keyLabel) {
              const keyX = pillX + 11 + prefixW + keyGap;
              ctx.fillStyle = 'rgba(16, 185, 129, 0.22)';
              ctx.fillRect(keyX, clipTop + 5, keyW, 13);
              ctx.strokeStyle = 'rgba(52, 211, 153, 0.48)';
              ctx.lineWidth = 1;
              ctx.strokeRect(keyX + 0.5, clipTop + 5.5, keyW - 1, 12);
              ctx.fillStyle = '#34d399';
              ctx.fillText(clipInfo.keyLabel, keyX + keyPadX, clipTop + 15);
            }

            ctx.restore();
          }

          // Active Loop Region Amber Overlay
          const activeLoop =
            draggingLoop && draggingLoop.placement.id === p.id
              ? draggingLoop
              : projectStore.loopRegion && projectStore.loopRegion.placementId === p.id
                ? projectStore.loopRegion
                : null;
          if (activeLoop && activeLoop.endBeat > activeLoop.startBeat) {
            const lx0 = Math.max(0, beatToX(activeLoop.startBeat, pxPerBeat));
            const lx1 = Math.min(width, beatToX(activeLoop.endBeat, pxPerBeat));
            if (lx1 > lx0) {
              ctx.fillStyle = 'rgba(245, 158, 11, 0.25)';
              ctx.fillRect(lx0, clipTop, lx1 - lx0, clipH);
              ctx.strokeStyle = '#f59e0b';
              ctx.lineWidth = 2;
              ctx.strokeRect(lx0, clipTop, lx1 - lx0, clipH);
              ctx.lineWidth = 1;
              const loopLbl = `Loop ${(activeLoop.endBeat - activeLoop.startBeat).toFixed(2)}b ×${projectStore.loopCount}`;
              ctx.fillStyle = 'rgba(9, 9, 11, 0.82)';
              ctx.fillRect(lx0 + 3, clipBottom - 18, ctx.measureText(loopLbl).width + 8, 15);
              ctx.fillStyle = '#fde68a';
              ctx.fillText(loopLbl, lx0 + 7, clipBottom - 7);
            }
          }
        }

        // Combinable split seam markers (click to rejoin two split parts)
        if (!dragMoves && !draggingTrim) {
          for (const seam of collectCombinableSplitSeams(snap.compiled.placements, deckId)) {
            const sx = beatToX(seam.seamBeat, pxPerBeat);
            if (sx < -6 || sx > width + 6) continue;
            const isHovered =
              hoveredSplitSeam &&
              hoveredSplitSeam.deckId === deckId &&
              hoveredSplitSeam.leftId === seam.left.id &&
              hoveredSplitSeam.rightId === seam.right.id;
            ctx.save();
            ctx.strokeStyle = isHovered ? '#fbbf24' : 'rgba(251, 191, 36, 0.55)';
            ctx.lineWidth = isHovered ? 2 : 1.25;
            ctx.setLineDash([4, 3]);
            ctx.beginPath();
            ctx.moveTo(sx, clipTop + 3);
            ctx.lineTo(sx, clipBottom - 3);
            ctx.stroke();
            ctx.setLineDash([]);
            ctx.fillStyle = isHovered ? '#fbbf24' : 'rgba(251, 191, 36, 0.78)';
            ctx.fillRect(sx - 4, clipTop, 8, 3);
            ctx.fillRect(sx - 4, clipBottom - 3, 8, 3);
            ctx.restore();
          }
        }

        // Draw visible manipulation curves & keyframes
        for (const spec of specs) {
          const track = snap.compiled.automations.find((a) => spec.matches(a.target, deckId));
          if (!track || track.keyframes.length === 0) continue;

          // Connected curve segments only (disconnected points/gaps leave no line and no effect).
          const activeCurveDrag =
            draggingKf?.mode === 'curve' &&
            draggingKf.deckId === deckId &&
            draggingKf.spec.kind === spec.kind &&
            draggingKf.hasDragged
              ? draggingKf
              : null;
          const pts = track.keyframes.map((kf) => {
            const isDragged = draggingKf?.mode === 'keyframe' && draggingKf.kf === kf;
            const curveOverride =
              activeCurveDrag && activeCurveDrag.left === kf
                ? curveTypeForTension(activeCurveDrag.tension)
                : kf.curve;
            return {
              curve: curveOverride,
              beat: isDragged ? draggingKf!.beat : kf.time.beat,
              value: isDragged ? spec.fromNorm(draggingKf!.norm) : kf.value,
            };
          });
          const yOf = (value: number) => valToY(y0, laneH, spec.toNorm(value));
          if (activeCurveDrag) {
            ctx.save();
            ctx.strokeStyle = 'rgba(255, 255, 255, 0.28)';
            ctx.lineWidth = 1;
            ctx.setLineDash([4, 4]);
            ctx.beginPath();
            ctx.moveTo(activeCurveDrag.x0, activeCurveDrag.yA);
            ctx.lineTo(activeCurveDrag.x1, activeCurveDrag.yB);
            ctx.stroke();
            ctx.restore();
          }
          ctx.strokeStyle = spec.color;
          ctx.lineWidth = 2;
          ctx.beginPath();
          for (let i = 0; i + 1 < pts.length; i++) {
            if (!isSegmentConnected(track, i)) continue;
            const a = pts[i];
            const b = pts[i + 1];
            const xa = beatToX(a.beat, pxPerBeat);
            const xb = beatToX(b.beat, pxPerBeat);
            if (Math.max(xa, xb) < 0 || Math.min(xa, xb) > width) continue;
            ctx.moveTo(xa, yOf(a.value));
            if (a.curve === 'Step') {
              ctx.lineTo(xb, yOf(a.value));
              ctx.lineTo(xb, yOf(b.value));
              continue;
            }
            const steps = Math.min(256, Math.max(1, Math.ceil(Math.abs(xb - xa) / 3)));
            for (let k = 1; k <= steps; k++) {
              const u = k / steps;
              const v = a.value + (b.value - a.value) * curveShape(a.curve, u);
              ctx.lineTo(xa + (xb - xa) * u, yOf(v));
            }
          }
          ctx.stroke();

          // Keyframe nodes (unconnected points use a hollow ring; connected nodes are solid)
          for (let ki = 0; ki < track.keyframes.length; ki++) {
            const kf = track.keyframes[ki];
            const isDragged = draggingKf?.mode === 'keyframe' && draggingKf.kf === kf;
            const b = isDragged ? draggingKf!.beat : kf.time.beat;
            const norm = isDragged ? draggingKf!.norm : spec.toNorm(kf.value);
            const kx = beatToX(b, pxPerBeat);
            if (kx < -14 || kx > width + 14) continue;
            const ky = valToY(y0, laneH, norm);

            const isSelectedKf =
              uiStore.selectedKeyframe &&
              kf.origin &&
              uiStore.selectedKeyframe.origin.byte_start === kf.origin.byte_start &&
              uiStore.selectedKeyframe.origin.byte_end === kf.origin.byte_end;
            const isPendingSnap =
              pendingAnchor?.snapTarget?.kf === kf ||
              (pendingAnchor &&
                kf.origin &&
                pendingAnchor.anchorOrigin.byte_start === kf.origin.byte_start &&
                pendingAnchor.anchorOrigin.byte_end === kf.origin.byte_end);

            if (isSelectedKf || isDragged || isPendingSnap) {
              ctx.strokeStyle = '#ffffff';
              ctx.lineWidth = isPendingSnap ? 2 : 1.5;
              ctx.beginPath();
              ctx.arc(kx, ky, isPendingSnap ? 8.5 : 7.5, 0, Math.PI * 2);
              ctx.stroke();
              ctx.lineWidth = 1;
            }
            if (clearSel?.keyframes.has(kf)) {
              ctx.strokeStyle = '#fb7185';
              ctx.lineWidth = 2;
              ctx.beginPath();
              ctx.arc(kx, ky, 8, 0, Math.PI * 2);
              ctx.stroke();
              ctx.lineWidth = 1;
            }

            const unconnected = isKeyframeUnconnected(track, ki);
            if (unconnected) {
              ctx.fillStyle = '#18181b';
              ctx.beginPath();
              ctx.arc(kx, ky, 5, 0, Math.PI * 2);
              ctx.fill();
              ctx.strokeStyle = spec.pointColor;
              ctx.lineWidth = 2;
              ctx.stroke();
              ctx.lineWidth = 1;
            } else {
              ctx.fillStyle = spec.pointColor;
              ctx.beginPath();
              ctx.arc(kx, ky, 4.5, 0, Math.PI * 2);
              ctx.fill();
              ctx.strokeStyle = '#09090b';
              ctx.stroke();
            }
          }

          if (
            draggingKf?.mode === 'line' &&
            draggingKf.deckId === deckId &&
            draggingKf.spec.kind === spec.kind
          ) {
            const lx = beatToX(draggingKf.beat, pxPerBeat);
            const ly = valToY(y0, laneH, draggingKf.norm);
            ctx.fillStyle = '#ffffff';
            ctx.beginPath();
            ctx.arc(lx, ly, 5.5, 0, Math.PI * 2);
            ctx.fill();
          }
        }

        // Dim muted or non-soloed deck lanes
        const isMuted = projectStore.mutedDecks.includes(deckId);
        const isDimmedBySolo =
          projectStore.soloDeck !== null && projectStore.soloDeck !== deckId;
        if (isMuted || isDimmedBySolo) {
          ctx.fillStyle = 'rgba(9, 9, 11, 0.56)';
          ctx.fillRect(0, y0, width, laneH - 1);
        }
      });
    }

    // Dragged songs carry their own effects: ghost all selected songs' effects in sync.
    const dragMoves = activeDragMoves();
    if (draggingPlacement?.hasDragged && projectStore.snapshot && dragMoves) {
      for (const moved of dragMoves.moves) {
        const p = projectStore.snapshot.compiled.placements.find((x) => x.id === moved.placementId);
        if (!p) continue;
        const shift = moved.newStartBeat - p.set_start_beat;
        const row = Math.max(0, decks.indexOf(moved.newDeck));
        for (const spec of specs) {
          for (const track of projectStore.snapshot.compiled.automations) {
            if (!spec.matches(track.target, p.deck)) continue;
            for (const kf of track.keyframes) {
              if (kf.origin?.song !== p.id) continue;
              const gx = beatToX(kf.time.beat + shift, pxPerBeat);
              if (gx < -10 || gx > width + 10) continue;
              const gy = valToY(row * laneH, laneH, spec.toNorm(kf.value));
              ctx.strokeStyle = spec.pointColor;
              ctx.lineWidth = 1.5;
              ctx.beginPath();
              ctx.arc(gx, gy, 4.5, 0, Math.PI * 2);
              ctx.stroke();
              ctx.lineWidth = 1;
            }
          }
        }
      }
    }

    ctx.restore();
  }

  function drawOverlayCanvas() {
    if (!overlayCanvasEl || !lanesCanvasEl) return;
    const ctx = overlayCanvasEl.getContext('2d');
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const width = lanesCanvasEl.clientWidth;
    const decks = projectStore.snapshot?.compiled.decks ?? ['A', 'B'];
    const laneH = uiStore.laneHeight;
    const height = decks.length * laneH;
    if (width <= 0 || height <= 0) return;

    const pxW = Math.round(width * dpr);
    const pxH = Math.round(height * dpr);
    if (overlayCanvasEl.width !== pxW || overlayCanvasEl.height !== pxH) {
      overlayCanvasEl.width = pxW;
      overlayCanvasEl.height = pxH;
      overlayCanvasEl.style.height = `${height}px`;
    }

    ctx.save();
    ctx.clearRect(0, 0, pxW, pxH);
    ctx.scale(dpr, dpr);

    // Loop range boundaries down the lanes while looping.
    if (projectStore.loopRange && projectStore.hasValidInOut) {
      const ppb = width / uiStore.visibleBeats;
      ctx.fillStyle = 'rgba(245, 158, 11, 0.55)';
      for (const b of [projectStore.inBeat!, projectStore.outBeat!]) {
        const x = beatToX(b, ppb);
        if (x >= -1 && x <= width + 1) ctx.fillRect(Math.round(x) - 0.5, 0, 1, height);
      }
    }

    const pxPerBeat = width / uiStore.visibleBeats;
    const clearSel = clearSelection();

    // Range-clear window and what it will take
    const win = clearWindow();
    if (win) {
      const wx0 = beatToX(win.lo, pxPerBeat);
      const wx1 = beatToX(win.hi, pxPerBeat);
      const wy0 = win.firstDeck * laneH;
      const wy1 = (win.lastDeck + 1) * laneH;
      ctx.fillStyle = 'rgba(251, 113, 133, 0.10)';
      ctx.fillRect(wx0, wy0, wx1 - wx0, wy1 - wy0);
      ctx.save();
      ctx.strokeStyle = '#fb7185';
      ctx.setLineDash([5, 4]);
      ctx.strokeRect(wx0 + 0.5, wy0 + 0.5, Math.max(0, wx1 - wx0 - 1), wy1 - wy0 - 1);
      ctx.restore();
      const n = clearSel?.effects ?? 0;
      const label = n === 0 ? 'No effects wholly inside' : `Clear ${n} effect${n === 1 ? '' : 's'}`;
      ctx.font = '10px ui-monospace, monospace';
      const tw = ctx.measureText(label).width + 10;
      const lx = Math.max(4, Math.min(width - tw - 4, wx0 + 4));
      ctx.fillStyle = '#1e1e24';
      ctx.fillRect(lx, wy0 + 4, tw, 17);
      ctx.strokeStyle = '#fb7185';
      ctx.strokeRect(lx, wy0 + 4, tw, 17);
      ctx.fillStyle = '#f4f4f5';
      ctx.fillText(label, lx + 5, wy0 + 16);
    }

    // Box selection of songs
    if (draggingBox?.hasDragged) {
      const bx0 = beatToX(draggingBox.anchorBeat, pxPerBeat);
      const left = Math.min(bx0, draggingBox.x);
      const top = Math.min(draggingBox.anchorY, draggingBox.y);
      const w = Math.abs(draggingBox.x - bx0);
      const h = Math.abs(draggingBox.y - draggingBox.anchorY);
      ctx.fillStyle = 'rgba(56, 189, 248, 0.08)';
      ctx.fillRect(left, top, w, h);
      ctx.save();
      ctx.strokeStyle = '#38bdf8';
      ctx.setLineDash([4, 3]);
      ctx.strokeRect(left + 0.5, top + 0.5, Math.max(0, w - 1), Math.max(0, h - 1));
      ctx.restore();
    }

    // Library song about to be inserted after a song (later songs move back)
    if (dropInsertTarget) {
      const t = dropInsertTarget;
      const idx = Math.max(0, decks.indexOf(t.deck));
      const ex = beatToX(t.set_start_beat + t.duration_beats, pxPerBeat);
      const sx = beatToX(t.set_start_beat, pxPerBeat);
      ctx.fillStyle = 'rgba(56, 189, 248, 0.10)';
      ctx.fillRect(sx, idx * laneH, ex - sx, laneH);
      ctx.fillStyle = '#38bdf8';
      ctx.fillRect(ex - 1.5, 0, 3, height);
      const label = 'Insert after this song · later songs move back';
      ctx.font = '10px ui-monospace, monospace';
      const tw = ctx.measureText(label).width + 10;
      const lx = Math.max(4, Math.min(width - tw - 4, ex + 6));
      const ly = idx * laneH + 4;
      ctx.fillStyle = '#1e1e24';
      ctx.fillRect(lx, ly, tw, 17);
      ctx.strokeStyle = '#38bdf8';
      ctx.strokeRect(lx + 0.5, ly + 0.5, tw - 1, 16);
      ctx.fillStyle = '#f4f4f5';
      ctx.fillText(label, lx + 5, ly + 12);
    }

    // Two-click rubber-band line preview from Click 1 to live snapped pointer spot
    if (pendingAnchor) {
      const idx = Math.max(0, decks.indexOf(pendingAnchor.deckId));
      const y0 = idx * laneH;
      const ax = beatToX(pendingAnchor.anchorBeat, pxPerBeat);
      const ay = valToY(y0, laneH, pendingAnchor.spec.toNorm(pendingAnchor.anchorValue));
      const bx = beatToX(pendingAnchor.previewBeat, pxPerBeat);
      const by = valToY(y0, laneH, pendingAnchor.previewNorm);

      ctx.save();
      ctx.strokeStyle = pendingAnchor.spec.color;
      ctx.lineWidth = 2;
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
      ctx.stroke();

      // Anchor highlight ring & snapped 2nd point preview
      ctx.strokeStyle = '#ffffff';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.arc(ax, ay, 7.5, 0, Math.PI * 2);
      ctx.stroke();

      ctx.fillStyle = pendingAnchor.spec.pointColor;
      ctx.beginPath();
      ctx.arc(bx, by, 5, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = '#ffffff';
      ctx.lineWidth = 1.5;
      ctx.stroke();

      const valText = pendingAnchor.snapTarget
        ? `Connect ${pendingAnchor.anchorBeat.toFixed(2)}b ↔ ${pendingAnchor.snapTarget.kf.time.beat.toFixed(2)}b`
        : `${pendingAnchor.spec.formatDisplay(pendingAnchor.spec.fromNorm(pendingAnchor.previewNorm))} @ ${pendingAnchor.previewBeat.toFixed(2)}b`;
      ctx.font = '10px ui-monospace, monospace';
      const tw = ctx.measureText(valText).width + 10;
      const tipX = Math.max(4, Math.min(width - tw - 4, bx - tw * 0.5));
      const tipY = Math.max(y0 + 4, by - 24);
      ctx.fillStyle = '#1e1e24';
      ctx.strokeStyle = pendingAnchor.spec.color;
      ctx.lineWidth = 1;
      ctx.fillRect(tipX, tipY, tw, 17);
      ctx.strokeRect(tipX, tipY, tw, 17);
      ctx.fillStyle = '#f4f4f5';
      ctx.fillText(valText, tipX + 5, tipY + 12);
      ctx.restore();
    }

    // Floating value @ beat or S-curve tension tooltip during active drag
    if (draggingKf) {
      const idx = Math.max(0, decks.indexOf(draggingKf.deckId));
      const y0 = idx * laneH;
      const curveDrag = draggingKf.mode === 'curve' && draggingKf.hasDragged ? draggingKf : null;
      const tx = curveDrag ? curveDrag.cursorX : beatToX(draggingKf.beat, pxPerBeat);
      const ty = curveDrag ? curveDrag.cursorY : valToY(y0, laneH, draggingKf.norm);
      const valText = curveDrag
        ? curveDrag.tension <= 1.05
          ? 'Linear (center)'
          : `S-Curve ${curveDrag.tension.toFixed(2)}`
        : `${draggingKf.spec.formatDisplay(draggingKf.spec.fromNorm(draggingKf.norm))} @ ${draggingKf.beat.toFixed(2)}b`;
      ctx.font = '10px ui-monospace, monospace';
      const tw = ctx.measureText(valText).width + 10;
      const bx = Math.max(4, Math.min(width - tw - 4, tx - tw * 0.5));
      const by = Math.max(y0 + 4, ty - 24);
      ctx.fillStyle = '#1e1e24';
      ctx.strokeStyle = draggingKf.spec.color;
      ctx.fillRect(bx, by, tw, 17);
      ctx.strokeRect(bx, by, tw, 17);
      ctx.fillStyle = '#f4f4f5';
      ctx.fillText(valText, bx + 5, by + 12);
    }

    // Floating split-seam combine hint on hover
    if (hoveredSplitSeam && !draggingKf && !draggingTrim && !draggingPlacement && !pendingAnchor) {
      const idx = decks.indexOf(hoveredSplitSeam.deckId);
      if (idx >= 0) {
        const y0 = idx * laneH;
        const sx = beatToX(hoveredSplitSeam.seamBeat, pxPerBeat);
        if (sx >= 0 && sx <= width) {
          const tipText = 'Click to combine split';
          ctx.font = '10px ui-monospace, monospace';
          const tw = ctx.measureText(tipText).width + 10;
          const bx = Math.max(4, Math.min(width - tw - 4, sx - tw * 0.5));
          const by = y0 + CLIP_PAD_Y + 6;
          ctx.fillStyle = '#1e1e24';
          ctx.strokeStyle = '#fbbf24';
          ctx.fillRect(bx, by, tw, 17);
          ctx.strokeRect(bx, by, tw, 17);
          ctx.fillStyle = '#fde68a';
          ctx.fillText(tipText, bx + 5, by + 12);
        }
      }
    }

    // Playhead vertical line
    const px = beatToX(projectStore.cursorBeat, pxPerBeat);
    if (px >= 0 && px <= width) {
      ctx.strokeStyle = '#ef4444';
      ctx.lineWidth = 1.5;
      ctx.beginPath();
      ctx.moveTo(px, 0);
      ctx.lineTo(px, height);
      ctx.stroke();
      ctx.lineWidth = 1;
    }

    ctx.restore();
  }

  function drawAll() {
    drawHeaderStatic();
    drawGlWaveforms();
    drawLanesCanvas();
    drawHeaderPlayhead();
    drawOverlayCanvas();
  }

  // Follow Playhead (only when explicitly enabled by user; scrolling turns it off)
  $effect(() => {
    if (uiStore.followPlayhead && projectStore.isPlaying) {
      const b = projectStore.cursorBeat;
      if (b < uiStore.viewStartBeat || b > uiStore.viewStartBeat + uiStore.visibleBeats * 0.92) {
        uiStore.viewStartBeat = Math.max(0, b - uiStore.visibleBeats * 0.1);
        uiStore.clampViewport();
      }
    }
  });

  // Cancel any in-progress drag on Escape. Only the token is tracked: the token stays above zero
  // after the first Escape, so tracking the drag state too would cancel every later drag as it
  // starts.
  $effect(() => {
    if (uiStore.cancelDragToken === 0) return;
    untrack(() => {
      if (draggingDeckHeight) {
        uiStore.laneHeight = draggingDeckHeight.startHeight;
        uiStore.laneHeightCustom = draggingDeckHeight.wasCustom;
        uiStore.laneResizing = false;
      }
      draggingRuler = null;
      draggingLoop = null;
      draggingPlacement = null;
      draggingTrim = null;
      draggingKf = null;
      draggingClear = null;
      draggingDeckHeight = null;
      pendingAnchor = null;
      if (draggingBox) {
        projectStore.selectedPlacementIds = draggingBox.priorIds;
        draggingBox = null;
      }
      clipMenu = null;
    });
  });

  // Cancel pending placement if user changes effect, opens loop select tool, or removes anchor.
  $effect(() => {
    if (!pendingAnchor) return;
    if (
      !projectStore.snapshot ||
      projectStore.activeManipulation !== pendingAnchor.spec.kind ||
      projectStore.loopSelectMode
    ) {
      pendingAnchor = null;
      return;
    }
    const track = projectStore.snapshot.compiled.automations.find((a) =>
      pendingAnchor!.spec.matches(a.target, pendingAnchor!.deckId),
    );
    const stillExists = track?.keyframes.some(
      (k) =>
        k.origin &&
        k.origin.byte_start === pendingAnchor!.anchorOrigin.byte_start &&
        k.origin.byte_end === pendingAnchor!.anchorOrigin.byte_end,
    );
    if (!stillExists) {
      pendingAnchor = null;
    }
  });

  // Lets Escape cancel a drag or pending two-click placement first, before deselecting anything.
  $effect(() => {
    uiStore.canvasDragActive = !!(
      draggingRuler ||
      draggingLoop ||
      draggingPlacement ||
      draggingTrim ||
      draggingKf ||
      draggingClear ||
      draggingBox ||
      draggingDeckHeight ||
      pendingAnchor
    );
  });

  // Upload GPU peak textures once per changed track
  $effect(() => {
    const peaks = projectStore.peaksByTrack;
    glRenderer?.syncTracks(peaks);
  });

  // GPU waveform redraw (skipped on bare playhead ticks & keyframe edits)
  $effect(() => {
    void projectStore.snapshot;
    void projectStore.peaksByTrack;
    void projectStore.selectedPlacementIds;
    void uiStore.viewStartBeat;
    void uiStore.visibleBeats;
    void uiStore.laneHeight;
    void uiStore.rippleDrag;
    void uiStore.ctrlHeld;
    void draggingPlacement;
    void draggingTrim;
    drawGlWaveforms();
  });

  // Static lanes + header redraw (skipped on bare playhead ticks)
  $effect(() => {
    void projectStore.snapshot;
    void projectStore.peaksByTrack;
    void projectStore.activeManipulation;
    void projectStore.selectedPlacementIds;
    void projectStore.soloDeck;
    void projectStore.mutedDecks;
    void projectStore.loopRegion;
    void projectStore.loopCount;
    void projectStore.inBeat;
    void projectStore.outBeat;
    void projectStore.loopRange;
    void uiStore.viewStartBeat;
    void uiStore.visibleBeats;
    void uiStore.laneHeight;
    void uiStore.rippleDrag;
    void uiStore.ctrlHeld;
    void uiStore.selectedKeyframe;
    void draggingKf;
    void pendingAnchor;
    void draggingPlacement;
    void draggingTrim;
    void draggingLoop;
    void draggingClear;
    void draggingBox;
    void draggingDeckHeight;
    void hoveredSplitSeam;
    if (scrollWrapEl) {
      const deckCount = projectStore.snapshot?.compiled.decks.length ?? 2;
      uiStore.fitLaneHeight(scrollWrapEl.clientHeight, deckCount);
    }
    drawHeaderStatic();
    drawLanesCanvas();
  });

  // Lightweight 60fps overlay redraw (only playhead + drag tooltips/marquee)
  $effect(() => {
    void projectStore.snapshot;
    void projectStore.cursorBeat;
    void uiStore.viewStartBeat;
    void uiStore.visibleBeats;
    void uiStore.laneHeight;
    void draggingClear;
    void draggingBox;
    void draggingKf;
    void pendingAnchor;
    void hoveredSplitSeam;
    void dropInsertTarget;
    drawHeaderPlayhead();
    drawOverlayCanvas();
  });

  onMount(() => {
    if (glCanvasEl) {
      glRenderer = WebGlWaveformRenderer.create(glCanvasEl);
      if (glRenderer) {
        glRenderer.syncTracks(projectStore.peaksByTrack);
      }
    }
    const updateSizes = () => {
      if (scrollWrapEl) {
        const decks = projectStore.snapshot?.compiled.decks ?? ['A', 'B'];
        uiStore.fitLaneHeight(scrollWrapEl.clientHeight, decks.length);
      }
      drawAll();
    };
    const ro = new ResizeObserver(updateSizes);
    if (scrollWrapEl) ro.observe(scrollWrapEl);
    if (headerCanvasEl) ro.observe(headerCanvasEl);
    updateSizes();
    return () => {
      ro.disconnect();
      glRenderer?.dispose();
      glRenderer = null;
    };
  });

  /**
   * Wheel anywhere in the arrangement (lanes, the space below them, deck headers, ruler,
   * overview bar): horizontal input (side wheel, Shift+wheel, trackpad swipe) pans the decks;
   * Ctrl/Cmd+wheel zooms; a plain wheel zooms over the lanes and ruler and is otherwise left
   * alone, so it still scrolls the deck list.
   */
  function handleWheel(e: WheelEvent) {
    const lanes = lanesCanvasEl ?? headerCanvasEl;
    if (!lanes) return;
    const rect = lanes.getBoundingClientRect();
    uiStore.lanesWidthPx = rect.width;
    const modZoom = e.ctrlKey || e.metaKey;
    const horizontal = e.shiftKey || Math.abs(e.deltaX) > Math.abs(e.deltaY);

    if (horizontal && !modZoom) {
      e.preventDefault();
      uiStore.panByWheel(e);
      return;
    }
    const target = e.target as Node | null;
    const overTimeline =
      target !== null && (target === headerCanvasEl || (lanesStageEl?.contains(target) ?? false));
    if (!modZoom && !overTimeline) return;
    e.preventDefault();
    if (e.deltaY === 0) return;
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const x = Math.min(rect.width, Math.max(0, e.clientX - rect.left));
    uiStore.zoomBy(e.deltaY > 0 ? 1.18 : 0.85, xToBeat(x, pxPerBeat));
  }

  // Ruler & Master Tempo Strip Pointer Handlers
  //
  // Ruler: click moves the playhead; drag makes a loop range and turns looping on (like a
  // cycle range in a DAW). On an existing range, drag an edge to resize it or its top band to
  // move it; click the band to turn looping on or off. Double-click clears the range.
  // Tempo strip: click or drag scrubs.

  function rulerBeat(x: number, pxPerBeat: number, altKey: boolean): number {
    return Math.max(0, Math.min(uiStore.totalBeats(), uiStore.snapBeat(xToBeat(x, pxPerBeat), altKey)));
  }

  /** What pressing the ruler at (x, y) would grab of the loop range, if anything. */
  function cycleHit(x: number, y: number, pxPerBeat: number): 'in' | 'out' | 'body' | null {
    if (!projectStore.hasValidInOut) return null;
    const ix0 = beatToX(projectStore.inBeat!, pxPerBeat);
    const ix1 = beatToX(projectStore.outBeat!, pxPerBeat);
    if (Math.abs(x - ix0) <= CYCLE_EDGE_PX) return 'in';
    if (Math.abs(x - ix1) <= CYCLE_EDGE_PX) return 'out';
    if (x > ix0 && x < ix1 && y <= CYCLE_BAND_H) return 'body';
    return null;
  }

  /** Tutorial mode: names the part of the ruler or tempo line at (x, y). Changes nothing. */
  function headerRegionAt(x: number, y: number): TutorialId {
    const width = headerCanvasEl?.clientWidth ?? 0;
    if (width > 0 && projectStore.snapshot) {
      const pxPerBeat = width / uiStore.visibleBeats;
      const hit = y <= RULER_H ? cycleHit(x, y, pxPerBeat) : null;
      if (hit === 'in' || hit === 'out') return 'timeline.loop-range';
      if (Math.abs(x - beatToX(projectStore.cursorBeat, pxPerBeat)) <= 4) return 'timeline.playhead';
      if (
        y <= RULER_H &&
        projectStore.hasValidInOut &&
        x > beatToX(projectStore.inBeat!, pxPerBeat) &&
        x < beatToX(projectStore.outBeat!, pxPerBeat)
      ) {
        return 'timeline.loop-range';
      }
    }
    return y > RULER_H ? 'timeline.tempo-strip' : 'timeline.ruler';
  }

  let rulerCursor = $state('pointer');

  async function handleHeaderPointerDown(e: PointerEvent) {
    if (!headerCanvasEl || !projectStore.snapshot || e.button !== 0) return;
    const rect = headerCanvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const beat = rulerBeat(x, pxPerBeat, e.altKey);
    headerCanvasEl.setPointerCapture(e.pointerId);

    if (y > RULER_H) {
      // Master Tempo Strip visualizes auto/song BPM transitions; allow seeking along the beat.
      draggingRuler = { mode: 'scrub' };
      await projectStore.seekToBeat(beat);
      return;
    }

    const hit = cycleHit(x, y, pxPerBeat);
    if (hit === 'in' || hit === 'out') {
      draggingRuler = { mode: 'cycle-edge', edge: hit };
    } else if (hit === 'body') {
      draggingRuler = {
        mode: 'cycle-move',
        grabBeat: xToBeat(x, pxPerBeat),
        in0: projectStore.inBeat!,
        out0: projectStore.outBeat!,
        x0: x,
        moved: false,
      };
    } else if (e.shiftKey) {
      draggingRuler = { mode: 'inout', anchorBeat: beat };
      projectStore.inBeat = beat;
      projectStore.outBeat = beat + uiStore.currentSnapStep();
    } else {
      draggingRuler = { mode: 'press', anchorBeat: beat, x0: x };
    }
  }

  function handleHeaderPointerMove(e: PointerEvent) {
    if (!headerCanvasEl) return;
    const rect = headerCanvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const raw = Math.max(0, Math.min(uiStore.totalBeats(), xToBeat(x, pxPerBeat)));
    uiStore.hoverBeat = raw;

    if (!draggingRuler) {
      const hit = y <= RULER_H ? cycleHit(x, y, pxPerBeat) : null;
      rulerCursor = hit === 'in' || hit === 'out' ? 'ew-resize' : hit === 'body' ? 'grab' : 'pointer';
      return;
    }
    const snapped = uiStore.snapBeat(raw, e.altKey);
    const step = uiStore.currentSnapStep() || 0.25;
    const drag = draggingRuler;
    if (drag.mode === 'scrub') {
      projectStore.cursorBeat = snapped;
      projectStore.cursorSec = (snapped * 60) / (projectStore.currentBpm || 128);
    } else if (drag.mode === 'press') {
      if (Math.abs(x - drag.x0) > 4) {
        draggingRuler = { mode: 'inout', anchorBeat: drag.anchorBeat };
        projectStore.inBeat = Math.min(drag.anchorBeat, snapped);
        projectStore.outBeat = Math.max(drag.anchorBeat, snapped);
      }
    } else if (drag.mode === 'inout') {
      projectStore.inBeat = Math.min(drag.anchorBeat, snapped);
      projectStore.outBeat = Math.max(drag.anchorBeat, snapped);
    } else if (drag.mode === 'cycle-edge') {
      const other = drag.edge === 'in' ? projectStore.outBeat! : projectStore.inBeat!;
      if (drag.edge === 'in') projectStore.inBeat = Math.min(snapped, other - step);
      else projectStore.outBeat = Math.max(snapped, other + step);
    } else {
      if (Math.abs(x - drag.x0) > 3) drag.moved = true;
      if (!drag.moved) return;
      const len = drag.out0 - drag.in0;
      const shift = uiStore.snapBeat(drag.in0 + (raw - drag.grabBeat), e.altKey);
      const start = Math.max(0, Math.min(uiStore.totalBeats() - len, shift));
      projectStore.inBeat = start;
      projectStore.outBeat = start + len;
    }
  }

  async function handleHeaderPointerUp(e: PointerEvent) {
    if (!headerCanvasEl || !draggingRuler) return;
    if (headerCanvasEl.hasPointerCapture(e.pointerId)) {
      headerCanvasEl.releasePointerCapture(e.pointerId);
    }
    const drag = draggingRuler;
    draggingRuler = null;
    if (drag.mode === 'scrub') {
      await projectStore.seekToBeat(projectStore.cursorBeat);
    } else if (drag.mode === 'press') {
      await projectStore.seekToBeat(drag.anchorBeat);
    } else if (drag.mode === 'cycle-move' && !drag.moved) {
      projectStore.toggleLoop();
    } else if (drag.mode === 'inout') {
      if (!projectStore.hasValidInOut) return;
      // A new range is made to be looped.
      if (!projectStore.loopRange) await projectStore.setLoop(true);
      else await projectStore.refreshLoop();
    } else {
      await projectStore.refreshLoop();
    }
  }

  function resolvePendingPreview(
    anchor: NonNullable<typeof pendingAnchor>,
    x: number,
    y: number,
    pxPerBeat: number,
    altKey: boolean,
  ): NonNullable<typeof pendingAnchor> {
    const decks = projectStore.snapshot?.compiled.decks ?? [];
    const idx = Math.max(0, decks.indexOf(anchor.deckId));
    const laneH = uiStore.laneHeight;
    const y0 = idx * laneH;

    const track = projectStore.snapshot?.compiled.automations.find((a) =>
      anchor.spec.matches(a.target, anchor.deckId),
    );
    if (track) {
      const anchorIdx = track.keyframes.findIndex(
        (k) =>
          k.origin &&
          k.origin.byte_start === anchor.anchorOrigin.byte_start &&
          k.origin.byte_end === anchor.anchorOrigin.byte_end,
      );
      if (anchorIdx >= 0) {
        let hitTarget: ConnectCandidate | null = null;
        let bestDist = 16;
        for (const cand of connectableNeighbors(track, anchorIdx)) {
          const cx = beatToX(cand.kf.time.beat, pxPerBeat);
          const cy = valToY(y0, laneH, anchor.spec.toNorm(cand.kf.value));
          const d = Math.hypot(x - cx, y - cy);
          if (d < bestDist) {
            bestDist = d;
            hitTarget = cand;
          }
        }
        if (hitTarget) {
          return {
            ...anchor,
            snapTarget: hitTarget,
            previewBeat: hitTarget.kf.time.beat,
            previewNorm: anchor.spec.toNorm(hitTarget.kf.value),
          };
        }
      }
    }

    const raw = xToBeat(x, pxPerBeat);
    const snapped = uiStore.snapBeat(raw, altKey);
    let previewBeat = Math.max(anchor.minBeat, Math.min(anchor.maxBeat, snapped));
    const ax = beatToX(anchor.anchorBeat, pxPerBeat);
    const ay = valToY(y0, laneH, anchor.spec.toNorm(anchor.anchorValue));
    // When clicking/hovering away from the anchor, avoid snapping cleanly back onto anchorBeat.
    if (Math.hypot(x - ax, y - ay) >= 10 && Math.abs(previewBeat - anchor.anchorBeat) < 0.05) {
      const nudge = Math.max(0.05, uiStore.currentSnapStep());
      const altBeat = raw >= anchor.anchorBeat ? anchor.anchorBeat + nudge : anchor.anchorBeat - nudge;
      const clampedAlt = Math.max(anchor.minBeat, Math.min(anchor.maxBeat, altBeat));
      if (Math.abs(clampedAlt - anchor.anchorBeat) >= 0.05) {
        previewBeat = clampedAlt;
      }
    }
    return {
      ...anchor,
      snapTarget: null,
      previewBeat,
      previewNorm: yToNorm(y0, laneH, y),
    };
  }

  // Lanes Canvas Pointer Handlers
  async function handleLanesPointerDown(e: PointerEvent) {
    if (!lanesCanvasEl || !projectStore.snapshot || e.button !== 0) return;
    e.preventDefault();
    const rect = lanesCanvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const maxBeats = uiStore.totalBeats();
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const rawBeat = xToBeat(x, pxPerBeat);
    const decks = projectStore.snapshot.compiled.decks;
    const placements = projectStore.snapshot.compiled.placements;
    const specs = visibleSpecs();
    const laneH = uiStore.laneHeight;
    const mod = e.ctrlKey || e.metaKey;

    if (e.shiftKey) {
      pendingAnchor = null;
      lanesCanvasEl.setPointerCapture(e.pointerId);
      const deck = Math.max(0, Math.min(decks.length - 1, Math.floor(y / laneH)));
      const beat = Math.max(0, Math.min(maxBeats, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)));
      draggingClear = { anchorBeat: beat, beat, anchorDeck: deck, deck };
      return;
    }

    // Second click of two-click placement: connect anchor point to this snapped spot cleanly.
    if (pendingAnchor && !mod && !projectStore.loopSelectMode) {
      const preview = resolvePendingPreview(pendingAnchor, x, y, pxPerBeat, e.altKey);
      if (preview.snapTarget) {
        let leftOrigin = preview.snapTarget.left.origin;
        let rightOrigin = preview.snapTarget.right.origin;
        const targetTplId = preview.snapTarget.kf.origin?.template_call_id;
        pendingAnchor = null;
        if (targetTplId !== null && targetTplId !== undefined) {
          await projectStore.patchAst({ kind: 'UnrollTemplate', call_id: targetTplId });
          const refreshed = projectStore.snapshot?.compiled.automations.find((a) =>
            preview.spec.matches(a.target, preview.deckId),
          );
          leftOrigin =
            refreshed?.keyframes.find(
              (k) => Math.abs(k.time.beat - preview.snapTarget!.left.time.beat) < 1e-4,
            )?.origin ?? null;
          rightOrigin =
            refreshed?.keyframes.find(
              (k) => Math.abs(k.time.beat - preview.snapTarget!.right.time.beat) < 1e-4,
            )?.origin ?? null;
        }
        uiStore.selectedKeyframe = null;
        if (leftOrigin && rightOrigin) {
          await projectStore.patchAst({
            kind: 'ConnectKeyframes',
            left: leftOrigin,
            right: rightOrigin,
          });
        }
        return;
      }

      if (Math.abs(preview.previewBeat - preview.anchorBeat) < 0.05) {
        // Clicked essentially on the anchor itself; stay in placement mode until a new beat is picked.
        pendingAnchor = preview;
        return;
      }

      const valStr = preview.spec.formatDsl(preview.spec.fromNorm(preview.previewNorm));
      const time =
        preview.songId !== null
          ? fmtBeats(preview.previewBeat - preview.songZeroBeat)
          : `${preview.previewBeat.toFixed(4)}b`;
      const beatIsAfter = preview.previewBeat > preview.anchorBeat;
      pendingAnchor = null;
      uiStore.selectedKeyframe = null;
      await projectStore.patchAst({
        kind: 'ExtendFromPoint',
        anchor: preview.anchorOrigin,
        replacement: `${valStr} at ${time}`,
        beat_is_after: beatIsAfter,
      });
      return;
    }

    lanesCanvasEl.setPointerCapture(e.pointerId);

    for (let idx = 0; idx < decks.length; idx++) {
      const deckId = decks[idx];
      const y0 = idx * laneH;
      if (y < y0 || y > y0 + laneH) continue;

      // 1. Hit-test existing keyframe nodes (nearest node within radius: Click = Select, Drag = Move)
      const kfHit = !mod
        ? findNearestKeyframeHit(
            projectStore.snapshot.compiled.automations,
            specs,
            deckId,
            x,
            y,
            y0,
            laneH,
            (b) => beatToX(b, pxPerBeat),
            valToY,
          )
        : null;
      if (kfHit) {
        let track = kfHit.track;
        let activeKf = kfHit.kf;
        const i = kfHit.kfIndex;
        if (
          activeKf.origin?.template_call_id !== null &&
          activeKf.origin?.template_call_id !== undefined
        ) {
          await projectStore.patchAst({
            kind: 'UnrollTemplate',
            call_id: activeKf.origin.template_call_id,
          });
          track = projectStore.snapshot?.compiled.automations.find((a) =>
            kfHit.spec.matches(a.target, deckId),
          )!;
          if (!track || !track.keyframes[i]) return;
          activeKf = track.keyframes[i];
        }
        const song = owningSong(activeKf);
        const { minBeat, maxBeat } = keyframeDragBounds(
          song,
          i > 0 ? track.keyframes[i - 1].time.beat : undefined,
          i + 1 < track.keyframes.length ? track.keyframes[i + 1].time.beat : undefined,
          maxBeats,
        );

        draggingKf = {
          mode: 'keyframe',
          deckId,
          spec: kfHit.spec,
          track,
          kf: activeKf,
          kfIndex: i,
          minBeat,
          maxBeat,
          beat: activeKf.time.beat,
          norm: kfHit.spec.toNorm(activeKf.value),
          startX: x,
          startY: y,
          hasDragged: false,
        };
        return;
      }

      // 2. Hit-test connected curve segments: drag sloped line to bend S-curve (Alt+drag or click to insert point).
      for (const spec of !mod && projectStore.activeManipulation !== 'all' ? specs : []) {
        let track = projectStore.snapshot.compiled.automations.find((a) =>
          spec.matches(a.target, deckId),
        );
        if (!track || track.keyframes.length < 2) continue;

        for (let i = 0; i < track.keyframes.length - 1; i++) {
          if (!isSegmentConnected(track, i)) continue;
          let k0 = track.keyframes[i];
          let k1 = track.keyframes[i + 1];

          if (distToCurve(x, y, spec, y0, laneH, k0, k1, pxPerBeat) < 9) {
            const bounds = effectPlacementBounds(spec.kind, deckId, rawBeat, placements, maxBeats);
            if (!bounds) continue;
            const minBeat = Math.max(k0.time.beat + 0.05, bounds.minBeat);
            const maxBeat = Math.min(k1.time.beat - 0.05, bounds.maxBeat);
            if (minBeat > maxBeat) continue;
            const beat = Math.max(minBeat, Math.min(maxBeat, uiStore.snapBeat(rawBeat, e.altKey)));
            const norm = yToNorm(y0, laneH, y);
            const isSlopedRamp =
              Math.abs(spec.toNorm(k1.value) - spec.toNorm(k0.value)) >= 1e-3 &&
              k0.curve !== 'Step';

            if (!e.altKey && isSlopedRamp) {
              const tplCallId = k0.origin?.template_call_id ?? k1.origin?.template_call_id;
              if (tplCallId !== null && tplCallId !== undefined) {
                await projectStore.patchAst({
                  kind: 'UnrollTemplate',
                  call_id: tplCallId,
                });
                track = projectStore.snapshot?.compiled.automations.find((a) =>
                  spec.matches(a.target, deckId),
                );
                if (!track || !track.keyframes[i] || !track.keyframes[i + 1]) return;
                k0 = track.keyframes[i];
                k1 = track.keyframes[i + 1];
              }
              const x0 = beatToX(k0.time.beat, pxPerBeat);
              const yA = valToY(y0, laneH, spec.toNorm(k0.value));
              const x1 = beatToX(k1.time.beat, pxPerBeat);
              const yB = valToY(y0, laneH, spec.toNorm(k1.value));
              const initialTension = initialCurveTension(k0.curve);
              const startDistPx = perpendicularDistToSegmentLine(x, y, x0, yA, x1, yB);

              draggingKf = {
                mode: 'curve',
                deckId,
                spec,
                left: k0,
                right: k1,
                x0,
                yA,
                x1,
                yB,
                initialTension,
                startDistPx,
                tension: initialTension,
                cursorX: x,
                cursorY: y,
                minBeat,
                maxBeat,
                beat,
                norm,
                startX: x,
                startY: y,
                hasDragged: false,
              };
              return;
            }

            draggingKf = {
              mode: 'line',
              deckId,
              spec,
              minBeat,
              maxBeat,
              beat,
              norm,
              startX: x,
              startY: y,
              hasDragged: false,
              insertSegment: { left: k0, right: k1 },
            };
            return;
          }
        }
      }
    }

    // 2b. Resize all decks together when grabbing any deck's bottom border.
    const boundaryIdx = hitDeckBoundary(y, decks.length, laneH);
    if (boundaryIdx !== null) {
      draggingDeckHeight = {
        boundaryIdx,
        startY: e.clientY,
        startHeight: laneH,
        wasCustom: uiStore.laneHeightCustom,
      };
      uiStore.laneResizing = true;
      return;
    }

    for (let idx = 0; idx < decks.length; idx++) {
      const deckId = decks[idx];
      const y0 = idx * laneH;
      if (y < y0 || y > y0 + laneH) continue;

      // 3. Create 1st point on click where no effect covers `rawBeat`, then stay in two-click placement mode.
      if (!mod && projectStore.activeManipulation !== 'all' && !projectStore.loopSelectMode) {
        const spec = specs[0];
        const existing = spec
          ? projectStore.snapshot.compiled.automations.find((a) => spec.matches(a.target, deckId))
          : undefined;
        const bounds = spec
          ? canDrawInitialPoints(spec.kind, existing, placements, deckId, rawBeat, maxBeats)
          : null;
        if (spec && bounds) {
          if (lanesCanvasEl.hasPointerCapture(e.pointerId)) {
            lanesCanvasEl.releasePointerCapture(e.pointerId);
          }
          const beat = Math.max(
            bounds.minBeat,
            Math.min(bounds.maxBeat, uiStore.snapBeat(rawBeat, e.altKey)),
          );
          const norm = yToNorm(y0, laneH, y);
          const physicalVal = spec.fromNorm(norm);
          const valStr = spec.formatDsl(physicalVal);
          uiStore.selectedKeyframe = null;
          await projectStore.addEffectKeyframe(deckId, beat, spec.kind, valStr, false);
          if (!projectStore.error && projectStore.snapshot) {
            const refreshedTrack = projectStore.snapshot.compiled.automations.find((a) =>
              spec.matches(a.target, deckId),
            );
            const placed = refreshedTrack?.keyframes.find(
              (k) => k.origin && Math.abs(k.time.beat - beat) < 1e-4,
            );
            if (placed && placed.origin) {
              const spanBounds = pendingPlacementBounds(
                refreshedTrack,
                bounds.song,
                placed.time.beat,
                maxBeats,
              );
              pendingAnchor = {
                deckId,
                spec,
                songId: bounds.song?.id ?? null,
                songZeroBeat: bounds.song ? songZeroBeat(bounds.song) : 0,
                minBeat: spanBounds.minBeat,
                maxBeat: spanBounds.maxBeat,
                anchorOrigin: placed.origin,
                anchorBeat: placed.time.beat,
                anchorValue: placed.value,
                previewBeat: placed.time.beat,
                previewNorm: norm,
                snapTarget: null,
              };
            }
          }
          return;
        }
      }

      // 4. Hit-test song placements (Loop Region, Trim Edges, or Select/Move)
      const clipTop = y0 + CLIP_PAD_Y;
      const clipBottom = y0 + laneH - CLIP_PAD_Y;
      if (y >= clipTop && y <= clipBottom) {
        const deckPlacements = placements.filter((p) => p.deck === deckId);
        for (const p of deckPlacements) {
          const x0 = beatToX(p.set_start_beat, pxPerBeat);
          const w = p.duration_beats * pxPerBeat;
          if (x >= x0 && x <= x0 + w) {
            uiStore.selectedKeyframe = null;
            const wasSelected = projectStore.isPlacementSelected(p.id);

            if (mod) {
              const clickBeat = xToBeat(x, pxPerBeat);
              draggingPlacement = {
                placement: p,
                selectedIds: wasSelected ? [...projectStore.selectedPlacementIds] : [p.id],
                wasSelected,
                toggleOnRelease: true,
                modPressed: true,
                rippleKeyHeld: mod,
                targetDeck: p.deck,
                grabOffsetBeats: clickBeat - p.set_start_beat,
                beat: p.set_start_beat,
                startX: x,
                startY: y,
                hasDragged: false,
              };
              return;
            }

            // Drag existing Loop Region left/right handle if present on this clip
            if (projectStore.loopRegion && projectStore.loopRegion.placementId === p.id) {
              projectStore.selectPlacement(p.id, 'replace');
              const lx0 = beatToX(projectStore.loopRegion.startBeat, pxPerBeat);
              const lx1 = beatToX(projectStore.loopRegion.endBeat, pxPerBeat);
              if (Math.abs(x - lx0) < 8) {
                draggingLoop = {
                  placement: p,
                  anchorBeat: projectStore.loopRegion.endBeat,
                  startBeat: projectStore.loopRegion.startBeat,
                  endBeat: projectStore.loopRegion.endBeat,
                };
                return;
              }
              if (Math.abs(x - lx1) < 8) {
                draggingLoop = {
                  placement: p,
                  anchorBeat: projectStore.loopRegion.startBeat,
                  startBeat: projectStore.loopRegion.startBeat,
                  endBeat: projectStore.loopRegion.endBeat,
                };
                return;
              }
            }

            if (projectStore.loopSelectMode) {
              projectStore.selectPlacement(p.id, 'replace');
              const pEnd = p.set_start_beat + p.duration_beats;
              const anchor = Math.max(
                p.set_start_beat,
                Math.min(pEnd, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)),
              );
              draggingLoop = {
                placement: p,
                anchorBeat: anchor,
                startBeat: anchor,
                endBeat: anchor,
              };
              return;
            }

            const asset = projectStore.snapshot.compiled.tracks[p.track_id];
            const totalTrackBeats =
              asset && asset.sample_rate > 0
                ? ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60
                : p.track_cue_in_beat + p.duration_beats;
            const downbeatBeats =
              asset && asset.sample_rate > 0
                ? (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60
                : 0;
            const minFullBeat = Math.max(0, p.set_start_beat - (p.track_cue_in_beat + downbeatBeats));
            const maxFullBeat =
              p.set_start_beat + Math.max(p.duration_beats, totalTrackBeats - downbeatBeats - p.track_cue_in_beat);

            const hitSeam = findHitSplitSeam(placements, deckId, x, (b) => beatToX(b, pxPerBeat));
            const combineSeam = hitSeam
              ? { leftId: hitSeam.left.id, rightId: hitSeam.right.id }
              : null;

            if (Math.abs(x - x0) < 8) {
              projectStore.selectPlacement(p.id, 'replace');
              hoveredSplitSeam = null;
              draggingTrim = {
                placement: p,
                side: 'left',
                startBeat: p.set_start_beat,
                cueInBeat: p.track_cue_in_beat,
                durationBeats: p.duration_beats,
                minFullBeat,
                maxFullBeat,
                startX: x,
                hasDragged: false,
                combineSeam,
              };
              return;
            }
            if (Math.abs(x - (x0 + w)) < 8) {
              projectStore.selectPlacement(p.id, 'replace');
              hoveredSplitSeam = null;
              draggingTrim = {
                placement: p,
                side: 'right',
                startBeat: p.set_start_beat,
                cueInBeat: p.track_cue_in_beat,
                durationBeats: p.duration_beats,
                minFullBeat,
                maxFullBeat,
                startX: x,
                hasDragged: false,
                combineSeam,
              };
              return;
            }

            if (!wasSelected) {
              projectStore.selectPlacement(p.id, 'replace');
            }
            const clickBeat = xToBeat(x, pxPerBeat);
            draggingPlacement = {
              placement: p,
              selectedIds: [...projectStore.selectedPlacementIds],
              wasSelected: true,
              toggleOnRelease: false,
              modPressed: false,
              rippleKeyHeld: false,
              targetDeck: p.deck,
              grabOffsetBeats: clickBeat - p.set_start_beat,
              beat: p.set_start_beat,
              startX: x,
              startY: y,
              hasDragged: false,
            };
            return;
          }
        }
      }
    }

    uiStore.selectedKeyframe = null;

    // Empty lane background with no effect selected: a drag boxes songs to select them; a plain
    // click deselects and seeks on release (handleLanesPointerUp).
    if (projectStore.activeManipulation === 'all' && !projectStore.loopSelectMode) {
      draggingBox = {
        anchorBeat: rawBeat,
        anchorY: y,
        x,
        y,
        priorIds: [...projectStore.selectedPlacementIds],
        additive: mod,
        hasDragged: false,
      };
      return;
    }

    // Clicked empty lane background: deselect clip(s) & keyframe, seek playhead
    projectStore.clearPlacementSelection();
    const beat = Math.max(0, Math.min(maxBeats, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)));
    await projectStore.seekToBeat(beat);
  }

  /** The songs a box selection drag currently takes, joined with the prior selection if additive. */
  function boxedPlacementIds(box: NonNullable<typeof draggingBox>, pxPerBeat: number): number[] {
    const snap = projectStore.snapshot;
    if (!snap) return [];
    const inBox = selectPlacementsInBox(
      snap.compiled.placements,
      snap.compiled.decks,
      { x0: beatToX(box.anchorBeat, pxPerBeat), y0: box.anchorY, x1: box.x, y1: box.y },
      (b) => beatToX(b, pxPerBeat),
      uiStore.laneHeight,
      CLIP_PAD_Y,
    );
    if (!box.additive) return inBox;
    return [...box.priorIds, ...inBox.filter((id) => !box.priorIds.includes(id))];
  }

  function handleLanesPointerMove(e: PointerEvent) {
    if (!lanesCanvasEl || !projectStore.snapshot) return;
    const rect = lanesCanvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const laneH = uiStore.laneHeight;
    uiStore.hoverBeat = Math.max(0, xToBeat(x, pxPerBeat));

    if (draggingBox) {
      const hasDragged =
        draggingBox.hasDragged ||
        Math.hypot(x - beatToX(draggingBox.anchorBeat, pxPerBeat), y - draggingBox.anchorY) >= 4;
      draggingBox = { ...draggingBox, x, y, hasDragged };
      if (hasDragged) {
        const ids = boxedPlacementIds(draggingBox, pxPerBeat);
        const current = projectStore.selectedPlacementIds;
        if (ids.length !== current.length || ids.some((id, i) => id !== current[i])) {
          projectStore.selectedPlacementIds = ids;
        }
      }
      return;
    }

    if (draggingClear) {
      const decks = projectStore.snapshot.compiled.decks;
      draggingClear = {
        ...draggingClear,
        beat: Math.max(0, Math.min(uiStore.totalBeats(), uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey))),
        deck: Math.max(0, Math.min(decks.length - 1, Math.floor(y / laneH))),
      };
      return;
    }

    if (draggingDeckHeight) {
      uiStore.setLaneHeight(
        draggedDeckHeight(
          draggingDeckHeight.startHeight,
          e.clientY - draggingDeckHeight.startY,
          draggingDeckHeight.boundaryIdx,
        ),
      );
      hoverCursor = 'row-resize';
      return;
    }

    if (draggingLoop) {
      const p = draggingLoop.placement;
      const pEnd = p.set_start_beat + p.duration_beats;
      const cur = Math.max(
        p.set_start_beat,
        Math.min(pEnd, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)),
      );
      draggingLoop = {
        ...draggingLoop,
        startBeat: Math.min(draggingLoop.anchorBeat, cur),
        endBeat: Math.max(draggingLoop.anchorBeat, cur),
      };
      return;
    }

    if (draggingTrim) {
      if (!draggingTrim.hasDragged && Math.abs(x - draggingTrim.startX) < 4) {
        return;
      }
      const p = draggingTrim.placement;
      const asset = projectStore.snapshot?.compiled.tracks[p.track_id];
      const totalTrackBeats =
        asset && asset.sample_rate > 0
          ? ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60
          : Infinity;
      const downbeatBeats =
        asset && asset.sample_rate > 0
          ? (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60
          : 0;
      const snappedBeat = uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey);
      if (draggingTrim.side === 'right') {
        const maxDur = Math.max(0.0625, totalTrackBeats - downbeatBeats - p.track_cue_in_beat);
        const nextDur = Math.min(maxDur, Math.max(0.0625, snappedBeat - p.set_start_beat));
        draggingTrim = { ...draggingTrim, durationBeats: nextDur, hasDragged: true };
      } else {
        const endBeat = p.set_start_beat + p.duration_beats;
        const clampedStart = Math.max(0, Math.min(endBeat - 0.0625, snappedBeat));
        const delta = clampedStart - p.set_start_beat;
        const nextCue = Math.max(-downbeatBeats, p.track_cue_in_beat + delta);
        const actualDelta = nextCue - p.track_cue_in_beat;
        draggingTrim = {
          ...draggingTrim,
          startBeat: p.set_start_beat + actualDelta,
          cueInBeat: nextCue,
          durationBeats: p.duration_beats - actualDelta,
          hasDragged: true,
        };
      }
      return;
    }

    if (draggingPlacement) {
      const decks = projectStore.snapshot.compiled.decks;
      const laneIdx = Math.max(0, Math.min(decks.length - 1, Math.floor(y / laneH)));
      const targetDeck = decks[laneIdx];
      const cueIn = draggingPlacement.placement.track_cue_in_beat;
      const rawBeat = Math.max(0, xToBeat(x, pxPerBeat) - draggingPlacement.grabOffsetBeats);
      // Snap the song's first downbeat (`set_start_beat - cue_in`) to the beat grid so intros stay aligned.
      const snappedZero = uiStore.snapBeat(rawBeat - cueIn, e.altKey);
      const beat = Math.max(0, snappedZero + cueIn);
      const moved = Math.hypot(x - draggingPlacement.startX, y - draggingPlacement.startY) >= 4;
      const rippleKeyHeld = e.ctrlKey || e.metaKey;
      uiStore.ctrlHeld = rippleKeyHeld;
      let selectedIds = draggingPlacement.selectedIds;
      if (!draggingPlacement.hasDragged && moved && draggingPlacement.modPressed && !draggingPlacement.wasSelected) {
        projectStore.selectPlacement(draggingPlacement.placement.id, 'replace');
        selectedIds = [draggingPlacement.placement.id];
      }
      draggingPlacement = {
        ...draggingPlacement,
        selectedIds,
        rippleKeyHeld,
        targetDeck,
        beat,
        hasDragged: draggingPlacement.hasDragged || moved,
      };
      return;
    }

    if (!draggingKf) {
      if (pendingAnchor) {
        pendingAnchor = resolvePendingPreview(pendingAnchor, x, y, pxPerBeat, e.altKey);
        hoverCursor = 'crosshair';
        return;
      }
      // A crosshair means a click draws (over a song for deck effects, anywhere for tempo).
      const effectSelected = projectStore.activeManipulation !== 'all';
      const base: typeof hoverCursor = 'default';
      let nextCursor: typeof hoverCursor = base;
      let nextHoveredSeam: typeof hoveredSplitSeam = null;
      const decks = projectStore.snapshot.compiled.decks;
      const placements = projectStore.snapshot.compiled.placements;
      const rawBeat = xToBeat(x, pxPerBeat);
      const maxBeats = uiStore.totalBeats();
      const specs = visibleSpecs();
      for (let idx = 0; idx < decks.length; idx++) {
        const y0 = idx * laneH;
        for (const spec of specs) {
          const track = projectStore.snapshot.compiled.automations.find((a) =>
            spec.matches(a.target, decks[idx]),
          );
          if (!track) continue;
          for (const kf of track.keyframes) {
            const kx = beatToX(kf.time.beat, pxPerBeat);
            const ky = valToY(y0, laneH, spec.toNorm(kf.value));
            if (Math.hypot(x - kx, y - ky) < 12) {
              nextCursor = 'grab';
              break;
            }
          }
          if (nextCursor !== base) break;
          for (let i = 0; effectSelected && i < track.keyframes.length - 1; i++) {
            if (!isSegmentConnected(track, i)) continue;
            const k0 = track.keyframes[i];
            const k1 = track.keyframes[i + 1];
            if (
              distToCurve(x, y, spec, y0, laneH, k0, k1, pxPerBeat) < 9 &&
              effectPlacementBounds(spec.kind, decks[idx], rawBeat, placements, maxBeats)
            ) {
              nextCursor = 'ns-resize';
              break;
            }
          }
          if (nextCursor !== base) break;
        }

        if (nextCursor === base && hitDeckBoundary(y, decks.length, laneH) !== null) {
          nextCursor = 'row-resize';
          break;
        }

        // A selected effect with fewer than 2 points on this target draws only where valid.
        const laneHit = y >= y0 && y <= y0 + laneH;
        const spec0 = specs[0];
        const track0 = spec0
          ? projectStore.snapshot.compiled.automations.find((a) => spec0.matches(a.target, decks[idx]))
          : undefined;
        const drawsHere =
          effectSelected &&
          !projectStore.loopSelectMode &&
          laneHit &&
          spec0 !== undefined &&
          canDrawInitialPoints(spec0.kind, track0, placements, decks[idx], rawBeat, maxBeats) !==
            null;

        if (nextCursor === base && drawsHere) {
          nextCursor = 'crosshair';
          break;
        }

        if (
          nextCursor === base &&
          !drawsHere &&
          y >= y0 + CLIP_PAD_Y &&
          y <= y0 + laneH - CLIP_PAD_Y
        ) {
          const deckPlacements = placements.filter((p) => p.deck === decks[idx]);
          for (const p of deckPlacements) {
            const x0 = beatToX(p.set_start_beat, pxPerBeat);
            const w = p.duration_beats * pxPerBeat;
            if (x >= x0 && x <= x0 + w) {
              if (projectStore.loopSelectMode) {
                nextCursor = 'col-resize';
              } else {
                const hitSeam = findHitSplitSeam(placements, decks[idx], x, (b) =>
                  beatToX(b, pxPerBeat),
                );
                if (hitSeam) {
                  nextHoveredSeam = {
                    deckId: decks[idx],
                    leftId: hitSeam.left.id,
                    rightId: hitSeam.right.id,
                    seamBeat: hitSeam.seamBeat,
                  };
                  nextCursor = 'pointer';
                } else {
                  nextCursor =
                    Math.abs(x - x0) < 8 || Math.abs(x - (x0 + w)) < 8 ? 'ew-resize' : 'move';
                }
              }
              break;
            }
          }
        }
      }
      hoverCursor = nextCursor;
      if (
        hoveredSplitSeam?.leftId !== nextHoveredSeam?.leftId ||
        hoveredSplitSeam?.rightId !== nextHoveredSeam?.rightId ||
        hoveredSplitSeam?.deckId !== nextHoveredSeam?.deckId
      ) {
        hoveredSplitSeam = nextHoveredSeam;
      }
      return;
    }

    const decks = projectStore.snapshot.compiled.decks;
    const idx = Math.max(0, decks.indexOf(draggingKf.deckId));
    const y0 = idx * laneH;
    const moved = Math.hypot(x - draggingKf.startX, y - draggingKf.startY) >= 4;
    const norm = yToNorm(y0, laneH, y);
    const beat = Math.max(
      draggingKf.minBeat,
      Math.min(draggingKf.maxBeat, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)),
    );

    if (draggingKf.mode === 'curve') {
      const currentDistPx = perpendicularDistToSegmentLine(
        x,
        y,
        draggingKf.x0,
        draggingKf.yA,
        draggingKf.x1,
        draggingKf.yB,
      );
      const tension = draggedSCurveTension({
        initialTension: draggingKf.initialTension,
        startDistPx: draggingKf.startDistPx,
        currentDistPx,
      });
      draggingKf = {
        ...draggingKf,
        beat,
        norm,
        tension,
        cursorX: x,
        cursorY: y,
        hasDragged: draggingKf.hasDragged || moved,
      };
      return;
    }

    draggingKf = {
      ...draggingKf,
      beat,
      norm,
      hasDragged: draggingKf.hasDragged || moved,
    };
  }

  async function handleLanesPointerUp(e: PointerEvent) {
    if (lanesCanvasEl && lanesCanvasEl.hasPointerCapture(e.pointerId)) {
      lanesCanvasEl.releasePointerCapture(e.pointerId);
    }

    if (draggingDeckHeight) {
      draggingDeckHeight = null;
      uiStore.laneResizing = false;
      uiStore.setLaneHeight(uiStore.laneHeight, true);
      return;
    }

    if (draggingBox) {
      const box = draggingBox;
      draggingBox = null;
      if (box.hasDragged) {
        const n = projectStore.selectedPlacementIds.length;
        projectStore.statusMessage =
          n === 0
            ? 'No songs lie wholly inside the box'
            : `Selected ${n} song${n === 1 ? '' : 's'}`;
        return;
      }
      projectStore.clearPlacementSelection();
      await projectStore.seekToBeat(
        Math.max(0, Math.min(uiStore.totalBeats(), uiStore.snapBeat(box.anchorBeat, e.altKey))),
      );
      return;
    }

    if (draggingClear) {
      const win = clearWindow();
      const sel = clearSelection();
      draggingClear = null;
      if (!win || win.hi - win.lo < 1e-6) return;
      const range = `${win.lo.toFixed(2)}b – ${win.hi.toFixed(2)}b`;
      if (!sel || sel.ids.length === 0) {
        projectStore.statusMessage = `No effects lie wholly inside ${range}`;
        return;
      }
      uiStore.selectedKeyframe = null;
      await projectStore.clearEffects(
        sel.ids,
        `Cleared ${sel.effects} effect${sel.effects === 1 ? '' : 's'} inside ${range}`,
      );
      return;
    }

    if (draggingLoop) {
      const committed = draggingLoop;
      draggingLoop = null;
      if (committed.endBeat - committed.startBeat >= 0.0625) {
        projectStore.loopRegion = {
          placementId: committed.placement.id,
          startBeat: committed.startBeat,
          endBeat: committed.endBeat,
        };
      }
      return;
    }

    if (draggingTrim) {
      const committed = draggingTrim;
      draggingTrim = null;
      if (committed.hasDragged) {
        await projectStore.trimPlacement(
          committed.placement.id,
          committed.startBeat,
          committed.cueInBeat,
          committed.durationBeats,
        );
      } else if (committed.combineSeam) {
        await projectStore.combineSplitPlacements(
          committed.combineSeam.leftId,
          committed.combineSeam.rightId,
        );
      }
      return;
    }

    if (draggingPlacement) {
      const committed = draggingPlacement;
      draggingPlacement = null;
      if (committed.hasDragged && projectStore.snapshot) {
        const synced = computeSyncedMoves(
          committed.placement,
          committed.beat,
          committed.targetDeck,
          projectStore.snapshot.compiled.placements,
          committed.selectedIds,
          projectStore.snapshot.compiled.decks,
          { rippleFollowing: uiStore.rippleDrag || uiStore.ctrlHeld || e.ctrlKey || e.metaKey },
        );
        await projectStore.movePlacements(synced.moves);
      } else if (committed.toggleOnRelease) {
        projectStore.selectPlacement(committed.placement.id, 'toggle');
      } else if (!committed.modPressed) {
        projectStore.selectPlacement(committed.placement.id, 'replace');
        if (lanesCanvasEl) {
          const rect = lanesCanvasEl.getBoundingClientRect();
          const beat = Math.max(
            0,
            Math.min(
              uiStore.totalBeats(),
              uiStore.snapBeat(
                xToBeat(e.clientX - rect.left, rect.width / uiStore.visibleBeats),
                e.altKey,
              ),
            ),
          );
          await projectStore.seekToBeat(beat);
        }
      }
      return;
    }

    if (!draggingKf) return;
    const committed = draggingKf;
    draggingKf = null;

    const physicalVal = committed.spec.fromNorm(committed.norm);
    const valStr = committed.spec.formatDsl(physicalVal);

    if (committed.mode === 'keyframe' && committed.kf.origin) {
      if (!committed.hasDragged) {
        // Safe single-click: Select keyframe for inspection instead of accidental deletion!
        uiStore.selectedKeyframe = {
          deckId: committed.deckId,
          specKind: committed.spec.kind,
          beat: committed.kf.time.beat,
          value: committed.kf.value,
          origin: committed.kf.origin,
        };
      } else {
        uiStore.selectedKeyframe = null;
        // A song's effects are timed on the song's own beat grid.
        const song = owningSong(committed.kf);
        const time = song
          ? fmtBeats(committed.beat - songZeroBeat(song))
          : `${committed.beat.toFixed(4)}b`;
        await projectStore.patchAst({
          kind: 'UpdateKeyframe',
          origin: committed.kf.origin,
          replacement: `${valStr} at ${time}`,
        });
      }
    } else if (
      (committed.mode === 'line' || (committed.mode === 'curve' && !committed.hasDragged)) &&
      projectStore.snapshot
    ) {
      const { left, right } =
        committed.mode === 'line'
          ? committed.insertSegment
          : { left: committed.left, right: committed.right };
      if (
        left.origin &&
        right.origin &&
        left.origin.stmt_id === right.origin.stmt_id &&
        left.origin.template_call_id === null
      ) {
        const song = owningSong(left);
        const time = song
          ? fmtBeats(committed.beat - songZeroBeat(song))
          : `${committed.beat.toFixed(4)}b`;
        await projectStore.patchAst({
          kind: 'InsertRampPoint',
          stmt_id: left.origin.stmt_id,
          after_node_id: left.origin.node_id,
          replacement: `${valStr} at ${time}`,
        });
      } else {
        await projectStore.addEffectKeyframe(
          committed.deckId,
          committed.beat,
          committed.spec.kind,
          valStr,
          true,
        );
      }
    } else if (committed.mode === 'curve' && committed.hasDragged && projectStore.snapshot) {
      const { left, right } = committed;
      if (left.origin && right.origin) {
        await projectStore.patchAst({
          kind: 'SetSegmentCurve',
          left: left.origin,
          right: right.origin,
          curve: formatDslCurveForTension(committed.tension),
        });
      }
    }
  }

  /** The nearest keyframe of a visible lane to (x, y) in lanes-canvas pixels, if any is close. */
  function keyframeHitAt(x: number, y: number, pxPerBeat: number) {
    if (!projectStore.snapshot) return null;
    const decks = projectStore.snapshot.compiled.decks;
    const laneH = uiStore.laneHeight;
    const idx = Math.floor(y / laneH);
    if (idx < 0 || idx >= decks.length) return null;
    return findNearestKeyframeHit(
      projectStore.snapshot.compiled.automations,
      visibleSpecs(),
      decks[idx],
      x,
      y,
      idx * laneH,
      laneH,
      (b) => beatToX(b, pxPerBeat),
      valToY,
    );
  }

  /** The keyframe of a visible lane under the pointer, if any. */
  function keyframeAtPointer(e: MouseEvent) {
    if (!lanesCanvasEl || !projectStore.snapshot) return null;
    const rect = lanesCanvasEl.getBoundingClientRect();
    const hit = keyframeHitAt(e.clientX - rect.left, e.clientY - rect.top, rect.width / uiStore.visibleBeats);
    return hit?.kf.origin ? hit : null;
  }

  /** The song clip at (x, y) in lanes-canvas pixels, if any. */
  function placementAt(x: number, y: number, pxPerBeat: number): TrackPlacement | null {
    if (!projectStore.snapshot) return null;
    const decks = projectStore.snapshot.compiled.decks;
    const laneH = uiStore.laneHeight;
    const idx = Math.floor(y / laneH);
    if (idx < 0 || idx >= decks.length) return null;
    if (y < idx * laneH + CLIP_PAD_Y || y > (idx + 1) * laneH - CLIP_PAD_Y) return null;
    return (
      projectStore.snapshot.compiled.placements.find((p) => {
        if (p.deck !== decks[idx]) return false;
        const x0 = beatToX(p.set_start_beat, pxPerBeat);
        return x >= x0 && x <= x0 + p.duration_beats * pxPerBeat;
      }) ?? null
    );
  }

  /** The song clip under the pointer, if any. */
  function placementAtPointer(e: MouseEvent): TrackPlacement | null {
    if (!lanesCanvasEl || !projectStore.snapshot) return null;
    const rect = lanesCanvasEl.getBoundingClientRect();
    return placementAt(e.clientX - rect.left, e.clientY - rect.top, rect.width / uiStore.visibleBeats);
  }

  /**
   * Tutorial mode: names the part of the lanes at (x, y), in lanes-canvas pixels. It asks the
   * same hit tests as the pointer handlers, in the same order as a press would, and changes
   * nothing, so hovering never affects dragging or selection.
   */
  function tutorialRegionAt(x: number, y: number): TutorialId | null {
    const snap = projectStore.snapshot;
    const width = lanesCanvasEl?.clientWidth ?? 0;
    if (!snap || width <= 0) return null;
    const pxPerBeat = width / uiStore.visibleBeats;
    const decks = snap.compiled.decks;
    const placements = snap.compiled.placements;
    const laneH = uiStore.laneHeight;
    const idx = Math.floor(y / laneH);
    const inLane = idx >= 0 && idx < decks.length;
    const specs = visibleSpecs();

    // Effect points and the lines between them sit on top of everything else.
    if (keyframeHitAt(x, y, pxPerBeat)) return 'timeline.keyframe';
    if (inLane) {
      for (const spec of specs) {
        const track = snap.compiled.automations.find((a) => spec.matches(a.target, decks[idx]));
        if (!track) continue;
        for (let i = 0; i + 1 < track.keyframes.length; i++) {
          if (!isSegmentConnected(track, i)) continue;
          const k0 = track.keyframes[i];
          const k1 = track.keyframes[i + 1];
          if (distToCurve(x, y, spec, idx * laneH, laneH, k0, k1, pxPerBeat) < 9) {
            return 'timeline.effect-curve';
          }
        }
      }
    }
    if (hitDeckBoundary(y, decks.length, laneH) !== null) return 'timeline.deck-resize';
    if (!inLane) return null;
    if (Math.abs(x - beatToX(projectStore.cursorBeat, pxPerBeat)) <= 3) return 'timeline.playhead';

    const deckId = decks[idx];
    const rawBeat = xToBeat(x, pxPerBeat);
    // With an effect selected, a click where it can start draws it, even over a song.
    if (projectStore.activeManipulation !== 'all' && !projectStore.loopSelectMode) {
      const spec = specs[0];
      const existing = spec
        ? snap.compiled.automations.find((a) => spec.matches(a.target, deckId))
        : undefined;
      if (
        spec &&
        canDrawInitialPoints(spec.kind, existing, placements, deckId, rawBeat, uiStore.totalBeats())
      ) {
        return 'timeline.effect-draw';
      }
    }

    const p = placementAt(x, y, pxPerBeat);
    if (!p) return 'timeline.lane';
    const loop = projectStore.loopRegion;
    if (
      loop &&
      loop.placementId === p.id &&
      x >= beatToX(loop.startBeat, pxPerBeat) - 8 &&
      x <= beatToX(loop.endBeat, pxPerBeat) + 8
    ) {
      return 'timeline.clip-loop';
    }
    if (findHitSplitSeam(placements, deckId, x, (b) => beatToX(b, pxPerBeat))) {
      return 'timeline.split-seam';
    }
    const x0 = beatToX(p.set_start_beat, pxPerBeat);
    const x1 = x0 + p.duration_beats * pxPerBeat;
    if (Math.abs(x - x0) < 8 || Math.abs(x - x1) < 8) return 'timeline.clip-edge';
    // Another deck's song playing at this beat too: the two songs' transition.
    const overlapped = placements.some(
      (q) =>
        q.deck !== p.deck &&
        rawBeat > q.set_start_beat &&
        rawBeat < q.set_start_beat + q.duration_beats,
    );
    return overlapped ? 'timeline.overlap' : 'timeline.clip';
  }

  async function deleteKeyframe(hit: NonNullable<ReturnType<typeof keyframeAtPointer>>) {
    const origin = hit.kf.origin!;
    if (uiStore.selectedKeyframe && uiStore.selectedKeyframe.origin.byte_start === origin.byte_start) {
      uiStore.selectedKeyframe = null;
    }
    await projectStore.patchAst({ kind: 'DeleteKeyframe', origin });
  }

  /**
   * Right-click: on a song, open the song menu (selecting the song first unless it is already
   * part of the selection). With an effect selected, right-clicking one of its points deletes
   * the point instead; with none selected, songs take priority so the menu is never a surprise
   * deletion.
   */
  function handleLanesContextMenu(e: MouseEvent) {
    // macOS turns Ctrl+click (multi-select) into a context menu event; ignore it, and any
    // right-click in the middle of a drag or two-click placement.
    if (pendingAnchor || draggingPlacement || draggingBox || e.ctrlKey) {
      e.preventDefault();
      pendingAnchor = null;
      return;
    }
    if (!projectStore.snapshot) return;
    const song = placementAtPointer(e);
    const effectSelected = projectStore.activeManipulation !== 'all';
    const kfHit = song && !effectSelected ? null : keyframeAtPointer(e);
    if (kfHit) {
      e.preventDefault();
      void deleteKeyframe(kfHit);
      return;
    }
    if (!song) {
      // Empty lane space: offer to paste there, when there is something to paste.
      if (projectStore.clipboard.length === 0 || !lanesCanvasEl) return;
      e.preventDefault();
      const rect = lanesCanvasEl.getBoundingClientRect();
      const decks = projectStore.snapshot.compiled.decks;
      const laneIdx = Math.floor((e.clientY - rect.top) / uiStore.laneHeight);
      if (laneIdx < 0 || laneIdx >= decks.length) return;
      const pxPerBeat = rect.width / uiStore.visibleBeats;
      const beat = Math.max(0, uiStore.snapBeat(xToBeat(e.clientX - rect.left, pxPerBeat), e.altKey));
      uiStore.selectedKeyframe = null;
      clipMenuPos = { left: e.clientX, top: e.clientY };
      clipMenu = { clientX: e.clientX, clientY: e.clientY, paste: { beat, deck: decks[laneIdx] } };
      return;
    }
    e.preventDefault();
    if (!projectStore.isPlacementSelected(song.id)) {
      projectStore.selectPlacement(song.id, 'replace');
    }
    uiStore.selectedKeyframe = null;
    hoveredSplitSeam = null;
    clipMenuPos = { left: e.clientX, top: e.clientY };
    clipMenu = { clientX: e.clientX, clientY: e.clientY, paste: null };
  }

  async function handleLanesDoubleClick(e: MouseEvent) {
    const kfHit = keyframeAtPointer(e);
    if (kfHit) {
      e.preventDefault();
      await deleteKeyframe(kfHit);
      return;
    }
    const decks = projectStore.snapshot?.compiled.decks;
    if (!lanesCanvasEl || !decks) return;
    const y = e.clientY - lanesCanvasEl.getBoundingClientRect().top;
    if (hitDeckBoundary(y, decks.length, uiStore.laneHeight) !== null) {
      e.preventDefault();
      uiStore.resetLaneHeight(scrollWrapEl?.clientHeight, decks.length);
    }
  }

  // What the song menu can do with the current selection.
  const menuSelection = $derived.by(() => {
    if (!clipMenu || !projectStore.snapshot) return [];
    const ids = projectStore.selectedPlacementIds;
    return projectStore.snapshot.compiled.placements.filter((p) => ids.includes(p.id));
  });
  const menuSplitCount = $derived(
    findPlacementsStraddlingBeat(menuSelection, projectStore.cursorBeat).length,
  );
  const menuCombineCount = $derived(
    findCombinableChains(menuSelection).reduce((n, chain) => n + chain.length, 0),
  );

  function closeClipMenu() {
    clipMenu = null;
  }

  const modKey = /Mac|iPhone|iPad/.test(navigator.platform) ? '⌘' : 'Ctrl+';

  /** Sends the user to the Library to pick the song to insert after, or swap in for, `p`. */
  function pickLibrarySongFor(kind: 'insert' | 'replace', p: TrackPlacement) {
    clipMenu = null;
    const snap = projectStore.snapshot;
    projectStore.libraryAction = {
      kind,
      placementId: p.id,
      label: formatTrackDisplayName({
        trackId: p.track_id,
        asset: snap?.compiled.tracks[p.track_id] ?? null,
        libraryTracks: projectStore.library?.tracks,
      }),
    };
    uiStore.dockCollapsed = false;
    uiStore.dockTab = 'library';
  }

  async function runClipMenu(
    action: 'split' | 'combine' | 'delete' | 'copy' | 'cut' | 'paste' | 'paste-here',
  ) {
    const paste = clipMenu?.paste ?? null;
    clipMenu = null;
    if (action === 'copy') await projectStore.copySelectedPlacements();
    else if (action === 'cut') await projectStore.cutSelectedPlacements();
    else if (action === 'paste')
      await projectStore.pasteClipboard(uiStore.snapBeat(projectStore.cursorBeat));
    else if (action === 'paste-here' && paste)
      await projectStore.pasteClipboard(paste.beat, paste.deck);
    else if (action === 'split') await projectStore.splitSelectedAtCursor();
    else if (action === 'combine') await projectStore.combineSelectedPlacements();
    else await projectStore.removePlacements([...projectStore.selectedPlacementIds]);
  }

  // Keep the menu on screen once its size is known.
  $effect(() => {
    if (!clipMenu || !clipMenuEl) return;
    const { clientX, clientY } = clipMenu;
    const w = clipMenuEl.offsetWidth;
    const h = clipMenuEl.offsetHeight;
    clipMenuPos = {
      left: Math.max(4, Math.min(clientX, window.innerWidth - w - 4)),
      top: Math.max(4, Math.min(clientY, window.innerHeight - h - 4)),
    };
  });

  // Close the menu on any press outside it, Escape (before the app's own Escape handling), wheel,
  // resize or losing focus.
  $effect(() => {
    if (!clipMenu) return;
    const onPointerDown = (e: PointerEvent) => {
      if (clipMenuEl && e.target instanceof Node && clipMenuEl.contains(e.target)) return;
      closeClipMenu();
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return;
      e.preventDefault();
      e.stopPropagation();
      closeClipMenu();
    };
    window.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('wheel', closeClipMenu, { capture: true, passive: true });
    window.addEventListener('resize', closeClipMenu);
    window.addEventListener('blur', closeClipMenu);
    return () => {
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('wheel', closeClipMenu, true);
      window.removeEventListener('resize', closeClipMenu);
      window.removeEventListener('blur', closeClipMenu);
    };
  });

  /** With Ripple on (or Ctrl/Cmd held), the song under a Library drag, to insert after. */
  function rippleDropTarget(e: DragEvent): TrackPlacement | null {
    if (!(uiStore.rippleDrag || e.ctrlKey || e.metaKey)) return null;
    return placementAtPointer(e);
  }

  function handleLibraryDragOver(e: DragEvent) {
    const types = e.dataTransfer ? Array.from(e.dataTransfer.types) : [];
    if (!types.includes('application/x-djmix-track-path') || !projectStore.snapshot) return;
    e.preventDefault();
    e.dataTransfer!.dropEffect = 'copy';
    const target = rippleDropTarget(e);
    if (target?.id !== dropInsertTarget?.id) dropInsertTarget = target;
  }

  function handleLibraryDrop(e: DragEvent) {
    dropInsertTarget = null;
    const flacPath = e.dataTransfer?.getData('application/x-djmix-track-path');
    if (!flacPath || !lanesCanvasEl || !projectStore.snapshot) return;
    e.preventDefault();
    const insertAfter = rippleDropTarget(e);
    const rect = lanesCanvasEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    const decks = projectStore.snapshot.compiled.decks;
    const laneIdx = Math.max(0, Math.min(decks.length - 1, Math.floor(y / uiStore.laneHeight)));
    const deck = decks[laneIdx];
    const pxPerBeat = rect.width / uiStore.visibleBeats;
    const beat = Math.max(0, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey));
    let bpmOverride: number | null = null;
    let downbeatOverride: number | null = null;
    const parentMeta = e.dataTransfer?.getData('application/x-djmix-stem-parent');
    if (parentMeta) {
      try {
        const parsed = JSON.parse(parentMeta);
        if (typeof parsed.bpm === 'number') bpmOverride = parsed.bpm;
        if (typeof parsed.first_downbeat_sec === 'number') {
          downbeatOverride = parsed.first_downbeat_sec;
        }
      } catch {
        // ignore malformed drag metadata
      }
    }
    if (insertAfter) {
      void projectStore.insertOrReplaceSong(
        'insert',
        insertAfter.id,
        flacPath,
        bpmOverride,
        downbeatOverride,
      );
      return;
    }
    void projectStore.addSongToDeck(flacPath, deck, beat, bpmOverride, downbeatOverride);
  }

  async function handleColdNew() {
    const selected = await save({
      filters: [{ name: 'Mix Script', extensions: ['mix'] }],
      defaultPath: 'new_set.mix',
    });
    if (typeof selected === 'string') {
      await projectStore.newProject(selected);
    }
  }

  async function handleColdOpen() {
    const selected = await open({
      multiple: false,
      filters: [{ name: 'Mix Script', extensions: ['mix'] }],
    });
    if (typeof selected === 'string') {
      await projectStore.openProject(selected);
    }
  }
</script>

<div class="arrangement" onwheel={handleWheel}>
  <!-- Pinned 48px Header Strip: 104px Gutter + Sticky Ruler (26px) + Master Tempo Strip (22px) -->
  <div class="header-strip">
    <div class="gutter-stack tabular">
      <div class="gutter-ruler" use:tutorial={'timeline.ruler'}>BAR.BEAT</div>
      <div class="gutter-tempo" use:tutorial={'timeline.tempo-strip'}>
        <span>BPM</span>
        <span class="mode-tag">
          {projectStore.snapshot?.compiled.tempo_mode === 'Manual' ? 'Man' : 'Auto'}
        </span>
      </div>
    </div>
    <canvas
      bind:this={headerCanvasEl}
      class="header-canvas"
      height={HEADER_H}
      style:cursor={rulerCursor}
      title="Click to move the playhead. Drag to set a loop range. Drag its edges to resize it, its top band to move it; click the band to turn looping on or off. Double-click to clear."
      onpointerdown={handleHeaderPointerDown}
      onpointermove={handleHeaderPointerMove}
      onpointerup={handleHeaderPointerUp}
      onpointerleave={() => (uiStore.hoverBeat = null)}
      ondblclick={() => projectStore.clearInOutRange()}
      use:tutorialRegions={headerRegionAt}
    ></canvas>
  </div>

  <!-- Multi-Deck Scroll Area: Pinned 104px Deck Headers + Full-Height Waveform Canvas -->
  <div bind:this={scrollWrapEl} class="decks-scroll scroller">
    <DeckHeaderColumn />
    <div bind:this={lanesStageEl} class="lanes-stage">
      <canvas bind:this={glCanvasEl} class="lanes-gl-canvas" aria-hidden="true"></canvas>
      <canvas
        bind:this={lanesCanvasEl}
        class="lanes-canvas"
        style:cursor={hoverCursor}
        onpointerdown={handleLanesPointerDown}
        onpointermove={handleLanesPointerMove}
        onpointerup={handleLanesPointerUp}
        onpointercancel={handleLanesPointerUp}
        onpointerleave={() => {
          uiStore.hoverBeat = null;
          hoveredSplitSeam = null;
        }}
        oncontextmenu={handleLanesContextMenu}
        ondblclick={handleLanesDoubleClick}
        ondragover={handleLibraryDragOver}
        ondragleave={() => (dropInsertTarget = null)}
        ondrop={handleLibraryDrop}
        use:tutorialRegions={tutorialRegionAt}
      ></canvas>
      <canvas bind:this={overlayCanvasEl} class="lanes-overlay-canvas" aria-hidden="true"></canvas>

      {#if !projectStore.snapshot}
        <div class="onboarding-card">
          <h2>DjMixScripter</h2>
          <p>Create a new mix script or open an existing <code>.mix</code> file to begin arranging.</p>
          <div class="onboarding-actions">
            <button type="button" class="ui-btn primary" use:tutorial={'timeline.new'} onclick={handleColdNew}>
              Create New .mix
            </button>
            <button type="button" class="ui-btn" use:tutorial={'timeline.open'} onclick={handleColdOpen}>
              Open Existing .mix
            </button>
          </div>
        </div>
      {/if}
    </div>
  </div>

  <!-- Pinned 32px Overview Minimap + Logarithmic Zoom Bar -->
  <MinimapNavBar />

  {#if clipMenu?.paste}
    {@const n = projectStore.clipboard.length}
    <div
      bind:this={clipMenuEl}
      class="clip-menu"
      role="menu"
      tabindex="-1"
      aria-label="Paste"
      style:left="{clipMenuPos.left}px"
      style:top="{clipMenuPos.top}px"
      oncontextmenu={(e) => e.preventDefault()}
    >
      <div class="clip-menu-title">{n === 1 ? '1 song copied' : `${n} songs copied`}</div>
      <button
        type="button"
        role="menuitem"
        title={n === 1
          ? `Paste the copied song on Deck ${clipMenu.paste.deck} here`
          : `Paste the copied songs here, the first on Deck ${clipMenu.paste.deck}; the others keep their spacing and decks relative to it`}
        use:tutorial={'timeline.menu-clipboard'}
        onclick={() => runClipMenu('paste-here')}
      >
        <span>Paste here</span>
        <span class="clip-menu-hint tabular">{clipMenu.paste.deck} · {formatBarBeat(clipMenu.paste.beat)}</span>
      </button>
    </div>
  {:else if clipMenu}
    {@const count = menuSelection.length}
    {@const joinsSplits = count >= 2 && menuCombineCount === count}
    <div
      bind:this={clipMenuEl}
      class="clip-menu"
      role="menu"
      tabindex="-1"
      aria-label={count === 1 ? 'Song' : `${count} songs`}
      style:left="{clipMenuPos.left}px"
      style:top="{clipMenuPos.top}px"
      oncontextmenu={(e) => e.preventDefault()}
    >
      <div class="clip-menu-title">{count === 1 ? '1 song selected' : `${count} songs selected`}</div>
      <button
        type="button"
        role="menuitem"
        disabled={menuSplitCount === 0}
        title={menuSplitCount === 0
          ? 'Move the playhead inside a selected song to split it there'
          : 'Split the selected song(s) under the playhead; effects go with their part'}
        use:tutorial={'timeline.menu-split'}
        onclick={() => runClipMenu('split')}
      >
        <span>{menuSplitCount > 1 ? `Split ${menuSplitCount} songs at playhead` : 'Split at playhead'}</span>
        <span class="clip-menu-hint tabular">{formatBarBeat(projectStore.cursorBeat)}</span>
      </button>
      <button
        type="button"
        role="menuitem"
        disabled={count < 2 || projectStore.bouncing}
        title={count < 2
          ? 'Select two or more songs to combine them'
          : joinsSplits
            ? 'Join the touching parts of a split song back into one clip, keeping its effects editable'
            : 'Render the selected songs, as they sound with their effects, into one new file that replaces them'}
        use:tutorial={'timeline.menu-combine'}
        onclick={() => runClipMenu('combine')}
      >
        <span>{count > 2 ? `Combine ${count} clips` : 'Combine clips'}</span>
        {#if count >= 2}
          <span class="clip-menu-hint">{joinsSplits ? 'rejoin split' : 'into new file'}</span>
        {/if}
      </button>
      <div class="clip-menu-sep" role="separator"></div>
      <button
        type="button"
        role="menuitem"
        title="Copy the selected song(s) with their effects"
        use:tutorial={'timeline.menu-clipboard'}
        onclick={() => runClipMenu('copy')}
      >
        <span>{count === 1 ? 'Copy' : `Copy ${count} songs`}</span>
        <span class="clip-menu-hint">{modKey}C</span>
      </button>
      <button
        type="button"
        role="menuitem"
        title="Copy the selected song(s) with their effects, then remove them"
        use:tutorial={'timeline.menu-clipboard'}
        onclick={() => runClipMenu('cut')}
      >
        <span>{count === 1 ? 'Cut' : `Cut ${count} songs`}</span>
        <span class="clip-menu-hint">{modKey}X</span>
      </button>
      <button
        type="button"
        role="menuitem"
        disabled={projectStore.clipboard.length === 0}
        title={projectStore.clipboard.length === 0
          ? 'Copy a song first'
          : 'Paste the copied song(s) at the playhead, on their own decks where free'}
        use:tutorial={'timeline.menu-clipboard'}
        onclick={() => runClipMenu('paste')}
      >
        <span>Paste at playhead</span>
        <span class="clip-menu-hint">{modKey}V</span>
      </button>
      {#if count === 1}
        {@const only = menuSelection[0]}
        <div class="clip-menu-sep" role="separator"></div>
        <button
          type="button"
          role="menuitem"
          title="Pick a Library song to play right after this one; later songs move back to make room"
          use:tutorial={'timeline.menu-insert'}
          onclick={() => pickLibrarySongFor('insert', only)}
        >
          <span>Insert song after…</span>
          <span class="clip-menu-hint">Library</span>
        </button>
        <button
          type="button"
          role="menuitem"
          disabled={(only.origin?.template_call_id ?? null) !== null}
          title={(only.origin?.template_call_id ?? null) !== null
            ? 'This song is played from a template: unroll the template first'
            : "Pick a Library song to take this song's place; this song's effects are removed"}
          use:tutorial={'timeline.menu-replace'}
          onclick={() => pickLibrarySongFor('replace', only)}
        >
          <span>Replace with…</span>
          <span class="clip-menu-hint">Library</span>
        </button>
      {/if}
      <div class="clip-menu-sep" role="separator"></div>
      <button
        type="button"
        role="menuitem"
        class="danger"
        use:tutorial={'timeline.menu-delete'}
        onclick={() => runClipMenu('delete')}
      >
        <span>{count === 1 ? 'Delete song' : `Delete ${count} songs`}</span>
        <span class="clip-menu-hint">Del</span>
      </button>
    </div>
  {/if}
</div>

<style>
  .clip-menu {
    position: fixed;
    z-index: 50;
    min-width: 210px;
    padding: 4px;
    display: flex;
    flex-direction: column;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
    font-family: var(--font-sans);
    font-size: 12px;
    color: var(--text-primary);
  }

  .clip-menu-title {
    padding: 4px 8px 6px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .clip-menu button {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 6px 8px;
    border: none;
    border-radius: 4px;
    background: transparent;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .clip-menu button:hover:not(:disabled),
  .clip-menu button:focus-visible {
    background: var(--bg-control-hover);
    outline: none;
  }

  .clip-menu button:disabled {
    color: var(--text-disabled);
    cursor: default;
  }

  .clip-menu button.danger:hover {
    color: var(--accent-danger);
  }

  .clip-menu-hint {
    color: var(--text-muted);
    font-size: 11px;
  }

  .clip-menu button:disabled .clip-menu-hint {
    color: var(--text-disabled);
  }

  .clip-menu-sep {
    height: 1px;
    margin: 4px 2px;
    background: var(--border-subtle);
  }

  .arrangement {
    flex: 1;
    min-width: 0;
    min-height: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-canvas);
  }

  .header-strip {
    height: 48px;
    flex-shrink: 0;
    display: flex;
    border-bottom: 1px solid var(--border-subtle);
    user-select: none;
  }

  .gutter-stack {
    width: 104px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-panel);
    border-right: 1px solid var(--border-subtle);
    font-size: 10px;
    color: var(--text-muted);
  }

  .gutter-ruler {
    height: 26px;
    padding: 0 8px;
    display: flex;
    align-items: center;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
  }

  .gutter-tempo {
    height: 22px;
    padding: 0 8px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: #101014;
  }

  .mode-tag {
    color: var(--accent-bright);
    font-weight: 600;
  }

  .header-canvas {
    flex: 1;
    min-width: 0;
    height: 48px;
    display: block;
    cursor: ew-resize;
  }

  .decks-scroll {
    flex: 1;
    min-height: 0;
    display: flex;
    overflow-y: auto;
    overflow-x: hidden;
    position: relative;
  }

  .lanes-stage {
    flex: 1;
    min-width: 0;
    height: max-content;
    min-height: 100%;
    position: relative;
  }

  .lanes-gl-canvas,
  .lanes-overlay-canvas {
    position: absolute;
    top: 0;
    left: 0;
    width: 100%;
    display: block;
    pointer-events: none;
  }

  .lanes-gl-canvas {
    z-index: 0;
  }

  .lanes-canvas {
    position: relative;
    width: 100%;
    display: block;
    z-index: 1;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    -webkit-user-drag: none;
  }

  .lanes-overlay-canvas {
    z-index: 2;
  }

  .onboarding-card {
    position: absolute;
    z-index: 3;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    padding: 18px 22px;
    max-width: 360px;
    text-align: center;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .onboarding-card h2 {
    margin: 0;
    font-size: 15px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .onboarding-card p {
    margin: 0;
    font-size: 12px;
    color: var(--text-secondary);
    line-height: 1.4;
  }

  .onboarding-actions {
    display: flex;
    justify-content: center;
    gap: 8px;
    margin-top: 4px;
  }
</style>
