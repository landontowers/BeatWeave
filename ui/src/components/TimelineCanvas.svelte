<script lang="ts">
  import { onMount, untrack } from 'svelte';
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
    beatToX as pureBeatToX,
    distToCurve as pureDistToCurve,
    valToY,
    xToBeat as pureXToBeat,
    yToNorm,
  } from '../lib/timeline/geometry';
  import { drawHeaderPlayheadPass, drawHeaderStaticPass } from '../lib/timeline/draw/header';
  import { drawLanesPass } from '../lib/timeline/draw/lanes';
  import { drawOverlayPass } from '../lib/timeline/draw/overlay';
  import {
    CLIP_PAD_Y,
    CYCLE_BAND_H,
    HEADER_H,
    RULER_H,
    finishRulerDrag,
    hitCycleRange,
    placementHitAt,
    stepLoopRegionDrag,
    stepRulerDrag,
    stepTrimDrag,
    type BoxSelectDrag,
    type ClearRangeDrag,
    type DeckHeightDrag,
    type HoveredSplitSeam,
    type KeyframeDrag,
    type LoopRegionDrag,
    type PendingEffectAnchor,
    type PlacementDrag,
    type RulerDrag,
    type RulerReleaseIntent,
    type TrimDrag,
  } from '../lib/timeline/gestures';
  import { modKey } from '../lib/platform';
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
    findCombinableChains,
    findHitSplitSeam,
    findPlacementsStraddlingBeat,
  } from '../lib/clipSplitSeam';
  import { formatTrackDisplayName } from '../lib/trackLabel';
  import { projectStore } from '../stores/project.svelte';
  import { selectionStore } from '../stores/selection.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { libraryStore } from '../stores/library.svelte';
  import { setlistStore } from '../stores/setlist.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import type { TutorialId } from '../tutorials/index.ts';
  import { tutorial, tutorialRegions } from '../tutorials/tutorial.ts';
  import type { AstOrigin, AutomationTrack, Keyframe, TrackPlacement } from '../ipc/types';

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

  let hoveredSplitSeam = $state<HoveredSplitSeam | null>(null);
  let draggingDeckHeight = $state<DeckHeightDrag | null>(null);
  let draggingRuler = $state<RulerDrag | null>(null);
  let draggingLoop = $state<LoopRegionDrag | null>(null);
  let draggingPlacement = $state<PlacementDrag | null>(null);
  let draggingBox = $state<BoxSelectDrag | null>(null);

  /** Right-click menu for the selected song(s), or (`paste` set) on empty lane space to paste there. */
  let clipMenu = $state<{
    clientX: number;
    clientY: number;
    paste: { beat: number; deck: string } | null;
  } | null>(null);
  /** The song a Library drag will be inserted after (Ripple on, or Ctrl/Cmd held). */
  let dropInsertTarget = $state<TrackPlacement | null>(null);
  let clipMenuEl = $state<HTMLDivElement | null>(null);
  let clipMenuPos = $state<{ left: number; top: number }>({ left: 0, top: 0 });

  let draggingClear = $state<ClearRangeDrag | null>(null);
  let draggingTrim = $state<TrimDrag | null>(null);
  let draggingKf = $state<KeyframeDrag | null>(null);
  /** Two-click effect placement state: after click 1 places a point, tracks click 2 live. */
  let pendingAnchor = $state<PendingEffectAnchor | null>(null);

  function visibleSpecs(): ManipSpec[] {
    if (projectStore.activeManipulation === 'all') return MANIP_SPECS;
    return MANIP_SPECS.filter((s) => s.kind === projectStore.activeManipulation);
  }

  function beatToX(beat: number, pxPerBeat: number): number {
    return pureBeatToX(beat, uiStore.viewStartBeat, pxPerBeat);
  }

  function xToBeat(x: number, pxPerBeat: number): number {
    return pureXToBeat(x, uiStore.viewStartBeat, pxPerBeat);
  }

  /** The song whose `play` block owns a keyframe, if any. */
  function owningSong(kf: Keyframe): TrackPlacement | undefined {
    const id = kf.origin?.song;
    if (id === null || id === undefined) return undefined;
    return projectStore.snapshot?.compiled.placements.find((p) => p.id === id);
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
    return pureDistToCurve(px, py, spec, y0, laneH, k0, k1, uiStore.viewStartBeat, pxPerBeat);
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

    drawHeaderStaticPass(ctx, {
      width,
      dpr,
      viewStartBeat: uiStore.viewStartBeat,
      visibleBeats: uiStore.visibleBeats,
      totalBeats: uiStore.totalBeats(),
      hasValidInOut: transportStore.hasValidInOut,
      inBeat: transportStore.inBeat,
      outBeat: transportStore.outBeat,
      loopRange: transportStore.loopRange,
      compiled: projectStore.snapshot?.compiled ?? null,
      fallbackBpm: transportStore.currentBpm,
    });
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

    drawHeaderPlayheadPass(ctx, headerCacheEl, {
      width,
      dpr,
      viewStartBeat: uiStore.viewStartBeat,
      visibleBeats: uiStore.visibleBeats,
      cursorBeat: transportStore.cursorBeat,
    });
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
        const isSelected = selectionStore.isPlacementSelected(p.id);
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

    const specs = visibleSpecs();
    drawLanesPass(ctx, {
      width,
      height,
      dpr,
      usingGpu: glRenderer !== null,
      decks,
      laneH,
      viewStartBeat: uiStore.viewStartBeat,
      visibleBeats: uiStore.visibleBeats,
      totalBeats: uiStore.totalBeats(),
      beatMarkerStep: uiStore.currentBeatMarkerStep(),
      compiled: projectStore.snapshot?.compiled ?? null,
      peaksByTrack: projectStore.peaksByTrack,
      libraryTracks: untrack(() => libraryStore.snapshot.tracks),
      specs,
      activeSingleSpec: projectStore.activeManipulation === 'all' ? null : (specs[0] ?? null),
      dragMoves: activeDragMoves(),
      draggingTrim,
      draggingLoop,
      draggingKf,
      draggingPlacement,
      pendingAnchor,
      hoveredSplitSeam,
      clearSel: clearSelection(),
      selectedKeyframeOrigin: uiStore.selectedKeyframe?.origin ?? null,
      isPlacementSelected: (id) => selectionStore.isPlacementSelected(id),
      loopRegion: selectionStore.loopRegion,
      loopCount: selectionStore.loopCount,
      soloDeck: transportStore.soloDeck,
      mutedDecks: transportStore.mutedDecks,
      currentBpm: transportStore.currentBpm,
    });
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

    drawOverlayPass(ctx, {
      width,
      height,
      dpr,
      decks,
      laneH,
      viewStartBeat: uiStore.viewStartBeat,
      visibleBeats: uiStore.visibleBeats,
      cursorBeat: transportStore.cursorBeat,
      loopRange: transportStore.loopRange,
      hasValidInOut: transportStore.hasValidInOut,
      inBeat: transportStore.inBeat,
      outBeat: transportStore.outBeat,
      clearWindow: clearWindow(),
      clearSel: clearSelection(),
      draggingBox,
      dropInsertTarget,
      pendingAnchor,
      draggingKf,
      draggingTrim,
      draggingPlacement,
      hoveredSplitSeam,
    });
  }

  let lanesRaf = 0;
  let overlayRaf = 0;

  function scheduleLanesDraw() {
    if (lanesRaf) return;
    lanesRaf = requestAnimationFrame(() => {
      lanesRaf = 0;
      drawHeaderStatic();
      drawLanesCanvas();
    });
  }

  function scheduleOverlayDraw() {
    if (overlayRaf) return;
    overlayRaf = requestAnimationFrame(() => {
      overlayRaf = 0;
      drawHeaderPlayhead();
      drawOverlayCanvas();
    });
  }

  function drawAll() {
    if (lanesRaf) {
      cancelAnimationFrame(lanesRaf);
      lanesRaf = 0;
    }
    if (overlayRaf) {
      cancelAnimationFrame(overlayRaf);
      overlayRaf = 0;
    }
    drawHeaderStatic();
    drawGlWaveforms();
    drawLanesCanvas();
    drawHeaderPlayhead();
    drawOverlayCanvas();
  }

  // Follow Playhead (only when explicitly enabled by user; scrolling turns it off)
  $effect(() => {
    if (uiStore.followPlayhead && transportStore.isPlaying) {
      const b = transportStore.cursorBeat;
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
        selectionStore.replaceSelection(draggingBox.priorIds);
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
      selectionStore.loopSelectMode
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
    void selectionStore.selectedPlacementIds;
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
    void selectionStore.selectedPlacementIds;
    void transportStore.soloDeck;
    void transportStore.mutedDecks;
    void selectionStore.loopRegion;
    void selectionStore.loopCount;
    void transportStore.inBeat;
    void transportStore.outBeat;
    void transportStore.loopRange;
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
    scheduleLanesDraw();
  });

  // Lightweight 60fps overlay redraw (only playhead + drag tooltips/marquee)
  $effect(() => {
    void projectStore.snapshot;
    void transportStore.cursorBeat;
    void uiStore.viewStartBeat;
    void uiStore.visibleBeats;
    void uiStore.laneHeight;
    void draggingClear;
    void draggingBox;
    void draggingKf;
    void pendingAnchor;
    void hoveredSplitSeam;
    void dropInsertTarget;
    scheduleOverlayDraw();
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
      if (lanesRaf) cancelAnimationFrame(lanesRaf);
      if (overlayRaf) cancelAnimationFrame(overlayRaf);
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
    return hitCycleRange(
      x,
      y,
      transportStore.hasValidInOut,
      transportStore.inBeat,
      transportStore.outBeat,
      uiStore.viewStartBeat,
      pxPerBeat,
    );
  }

  /** Tutorial mode: names the part of the ruler or tempo line at (x, y). Changes nothing. */
  function headerRegionAt(x: number, y: number): TutorialId {
    const width = headerCanvasEl?.clientWidth ?? 0;
    if (width > 0 && projectStore.snapshot) {
      const pxPerBeat = width / uiStore.visibleBeats;
      const hit = y <= RULER_H ? cycleHit(x, y, pxPerBeat) : null;
      if (hit === 'in' || hit === 'out') return 'timeline.loop-range';
      if (Math.abs(x - beatToX(transportStore.cursorBeat, pxPerBeat)) <= 4) return 'timeline.playhead';
      if (
        y <= RULER_H &&
        transportStore.hasValidInOut &&
        x > beatToX(transportStore.inBeat!, pxPerBeat) &&
        x < beatToX(transportStore.outBeat!, pxPerBeat)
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
      draggingRuler = { mode: 'scrub' };
      await transportStore.seekToBeat(beat);
      return;
    }

    const hit = cycleHit(x, y, pxPerBeat);
    if (hit === 'in' || hit === 'out') {
      const click: RulerReleaseIntent = y <= CYCLE_BAND_H ? { kind: 'toggleLoop' } : { kind: 'seek', beat };
      draggingRuler = { mode: 'cycle-edge', edge: hit, x0: x, moved: false, click };
    } else if (hit === 'body') {
      draggingRuler = {
        mode: 'cycle-move',
        grabBeat: xToBeat(x, pxPerBeat),
        in0: transportStore.inBeat!,
        out0: transportStore.outBeat!,
        x0: x,
        moved: false,
      };
    } else if (e.shiftKey) {
      draggingRuler = { mode: 'inout', anchorBeat: beat };
      transportStore.setInOutRange(beat, beat + uiStore.currentSnapStep());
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
    const { nextDrag, intent } = stepRulerDrag(draggingRuler, {
      x,
      rawBeat: raw,
      snappedBeat: uiStore.snapBeat(raw, e.altKey),
      step: uiStore.currentSnapStep() || 0.25,
      totalBeats: uiStore.totalBeats(),
      inBeat: transportStore.inBeat,
      outBeat: transportStore.outBeat,
      snapShift: (b) => uiStore.snapBeat(b, e.altKey),
    });
    draggingRuler = nextDrag;
    if (intent.kind === 'previewCursor') {
      transportStore.setCursorPreview(intent.beat);
    } else if (intent.kind === 'setInOut') {
      transportStore.setInOutRange(intent.inBeat, intent.outBeat);
    }
  }

  async function handleHeaderPointerUp(e: PointerEvent) {
    if (!headerCanvasEl || !draggingRuler) return;
    if (headerCanvasEl.hasPointerCapture(e.pointerId)) {
      headerCanvasEl.releasePointerCapture(e.pointerId);
    }
    const drag = draggingRuler;
    draggingRuler = null;
    const intent = finishRulerDrag(
      drag,
      transportStore.cursorBeat,
      transportStore.hasValidInOut,
      transportStore.loopRange,
    );
    if (intent.kind === 'seek') await transportStore.seekToBeat(intent.beat);
    else if (intent.kind === 'toggleLoop') transportStore.toggleLoop();
    else if (intent.kind === 'setLoopTrue') await transportStore.setLoop(true);
    else if (intent.kind === 'refreshLoop') await transportStore.refreshLoop();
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
    if (pendingAnchor && !mod && !selectionStore.loopSelectMode) {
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
      const beatIsAfter = preview.previewBeat > preview.anchorBeat;
      const beat = preview.previewBeat;
      pendingAnchor = null;
      uiStore.selectedKeyframe = null;
      await projectStore.patchAst({
        kind: 'ExtendFromPoint',
        anchor: preview.anchorOrigin,
        value: valStr,
        beat,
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
      if (!mod && projectStore.activeManipulation !== 'all' && !selectionStore.loopSelectMode) {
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
            const wasSelected = selectionStore.isPlacementSelected(p.id);

            if (mod) {
              const clickBeat = xToBeat(x, pxPerBeat);
              draggingPlacement = {
                placement: p,
                selectedIds: wasSelected ? [...selectionStore.selectedPlacementIds] : [p.id],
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
            if (selectionStore.loopRegion && selectionStore.loopRegion.placementId === p.id) {
              selectionStore.selectPlacement(p.id, 'replace');
              const lx0 = beatToX(selectionStore.loopRegion.startBeat, pxPerBeat);
              const lx1 = beatToX(selectionStore.loopRegion.endBeat, pxPerBeat);
              if (Math.abs(x - lx0) < 8) {
                draggingLoop = {
                  placement: p,
                  anchorBeat: selectionStore.loopRegion.endBeat,
                  startBeat: selectionStore.loopRegion.startBeat,
                  endBeat: selectionStore.loopRegion.endBeat,
                };
                return;
              }
              if (Math.abs(x - lx1) < 8) {
                draggingLoop = {
                  placement: p,
                  anchorBeat: selectionStore.loopRegion.startBeat,
                  startBeat: selectionStore.loopRegion.startBeat,
                  endBeat: selectionStore.loopRegion.endBeat,
                };
                return;
              }
            }

            if (selectionStore.loopSelectMode) {
              selectionStore.selectPlacement(p.id, 'replace');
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
              selectionStore.selectPlacement(p.id, 'replace');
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
              selectionStore.selectPlacement(p.id, 'replace');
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
              selectionStore.selectPlacement(p.id, 'replace');
            }
            const clickBeat = xToBeat(x, pxPerBeat);
            draggingPlacement = {
              placement: p,
              selectedIds: [...selectionStore.selectedPlacementIds],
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
    if (projectStore.activeManipulation === 'all' && !selectionStore.loopSelectMode) {
      draggingBox = {
        anchorBeat: rawBeat,
        anchorY: y,
        x,
        y,
        priorIds: [...selectionStore.selectedPlacementIds],
        additive: mod,
        hasDragged: false,
      };
      return;
    }

    // Clicked empty lane background: deselect clip(s) & keyframe, seek playhead
    selectionStore.clearPlacementSelection();
    const beat = Math.max(0, Math.min(maxBeats, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey)));
    await transportStore.seekToBeat(beat);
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
        const current = selectionStore.selectedPlacementIds;
        if (ids.length !== current.length || ids.some((id, i) => id !== current[i])) {
          selectionStore.replaceSelection(ids);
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
      draggingLoop = stepLoopRegionDrag(draggingLoop, uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey));
      return;
    }

    if (draggingTrim) {
      const asset = projectStore.snapshot?.compiled.tracks[draggingTrim.placement.track_id];
      const totalTrackBeats =
        asset && asset.sample_rate > 0
          ? ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60
          : Infinity;
      const downbeatBeats =
        asset && asset.sample_rate > 0
          ? (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60
          : 0;
      const next = stepTrimDrag(
        draggingTrim,
        x,
        uiStore.snapBeat(xToBeat(x, pxPerBeat), e.altKey),
        totalTrackBeats,
        downbeatBeats,
      );
      if (next) draggingTrim = next;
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
        selectionStore.selectPlacement(draggingPlacement.placement.id, 'replace');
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
          !selectionStore.loopSelectMode &&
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
              if (selectionStore.loopSelectMode) {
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
        const n = selectionStore.selectedPlacementIds.length;
        projectStore.statusMessage =
          n === 0
            ? 'No songs lie wholly inside the box'
            : `Selected ${n} song${n === 1 ? '' : 's'}`;
        return;
      }
      selectionStore.clearPlacementSelection();
      await transportStore.seekToBeat(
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
        selectionStore.setLoopRegion({
          placementId: committed.placement.id,
          startBeat: committed.startBeat,
          endBeat: committed.endBeat,
        });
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
        selectionStore.selectPlacement(committed.placement.id, 'toggle');
      } else if (!committed.modPressed) {
        selectionStore.selectPlacement(committed.placement.id, 'replace');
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
          await transportStore.seekToBeat(beat);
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
        await projectStore.patchAst({
          kind: 'UpdateKeyframe',
          origin: committed.kf.origin,
          value: valStr,
          beat: committed.beat,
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
        await projectStore.patchAst({
          kind: 'InsertRampPoint',
          stmt_id: left.origin.stmt_id,
          after_node_id: left.origin.node_id,
          value: valStr,
          beat: committed.beat,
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
    return placementHitAt(
      x,
      y,
      projectStore.snapshot.compiled.placements,
      projectStore.snapshot.compiled.decks,
      uiStore.laneHeight,
      uiStore.viewStartBeat,
      pxPerBeat,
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
    if (Math.abs(x - beatToX(transportStore.cursorBeat, pxPerBeat)) <= 3) return 'timeline.playhead';

    const deckId = decks[idx];
    const rawBeat = xToBeat(x, pxPerBeat);
    // With an effect selected, a click where it can start draws it, even over a song.
    if (projectStore.activeManipulation !== 'all' && !selectionStore.loopSelectMode) {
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
    const loop = selectionStore.loopRegion;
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
      if (selectionStore.clipboard.length === 0 || !lanesCanvasEl) return;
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
    if (!selectionStore.isPlacementSelected(song.id)) {
      selectionStore.selectPlacement(song.id, 'replace');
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
    const ids = selectionStore.selectedPlacementIds;
    return projectStore.snapshot.compiled.placements.filter((p) => ids.includes(p.id));
  });
  const menuSplitCount = $derived(
    findPlacementsStraddlingBeat(menuSelection, transportStore.cursorBeat).length,
  );
  const menuCombineCount = $derived(
    findCombinableChains(menuSelection).reduce((n, chain) => n + chain.length, 0),
  );

  function closeClipMenu() {
    clipMenu = null;
  }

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
        libraryTracks: untrack(() => libraryStore.snapshot.tracks),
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
      await projectStore.pasteClipboard(uiStore.snapBeat(transportStore.cursorBeat));
    else if (action === 'paste-here' && paste)
      await projectStore.pasteClipboard(paste.beat, paste.deck);
    else if (action === 'split') await projectStore.splitSelectedAtCursor();
    else if (action === 'combine') await projectStore.combineSelectedPlacements();
    else await projectStore.removePlacements([...selectionStore.selectedPlacementIds]);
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
      onpointercancel={handleHeaderPointerUp}
      onpointerleave={() => (uiStore.hoverBeat = null)}
      ondblclick={() => transportStore.clearInOutRange()}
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
          <h2>{setlistStore.view === 'transition' ? 'No transition open' : 'No set loaded'}</h2>
          <p>
            {setlistStore.view === 'transition'
              ? 'Open a transition from the setlist: Edit on the transition between two songs.'
              : 'Open a setlist with songs in it, then choose Set to see the whole set here.'}
          </p>
          <div class="onboarding-actions">
            <button type="button" class="ui-btn primary" onclick={() => void setlistStore.show('setlist')}>
              Go to the setlist
            </button>
          </div>
        </div>
      {/if}
    </div>
  </div>

  <!-- Pinned 32px Overview Minimap + Logarithmic Zoom Bar -->
  <MinimapNavBar />

  {#if clipMenu?.paste}
    {@const n = selectionStore.clipboard.length}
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
        <span class="clip-menu-hint tabular">{formatBarBeat(transportStore.cursorBeat)}</span>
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
        disabled={selectionStore.clipboard.length === 0}
        title={selectionStore.clipboard.length === 0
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
