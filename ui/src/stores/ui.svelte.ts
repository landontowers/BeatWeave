import { projectStore, type ManipulationKind } from './project.svelte';
import type { AstOrigin } from '../ipc/types';
import {
  DECK_DEFAULT_HEIGHT,
  DECK_MAX_HEIGHT,
  DECK_MIN_HEIGHT,
  autoDeckHeight,
  clampDeckHeight,
} from '../lib/deckLayout';
import { WheelPanner, wheelDeltaPx } from '../lib/wheel';

export { DECK_DEFAULT_HEIGHT, DECK_MAX_HEIGHT, DECK_MIN_HEIGHT };

/** Console Dock width limits (px); the window also caps it at 60% (CSS). */
export const DOCK_MIN_WIDTH = 200;
export const DOCK_MAX_WIDTH = 640;
export const DOCK_DEFAULT_WIDTH = 240;
const DOCK_WIDTH_KEY = 'djmix.dockWidth';
const DECK_HEIGHT_KEY = 'djmix.laneHeight';

function savedDockWidth(): number {
  const saved = Number(globalThis.localStorage?.getItem(DOCK_WIDTH_KEY));
  return Number.isFinite(saved) && saved > 0
    ? Math.min(DOCK_MAX_WIDTH, Math.max(DOCK_MIN_WIDTH, saved))
    : DOCK_DEFAULT_WIDTH;
}

function savedLaneHeight(): number | null {
  const saved = Number(globalThis.localStorage?.getItem(DECK_HEIGHT_KEY));
  return Number.isFinite(saved) && saved > 0 ? clampDeckHeight(saved) : null;
}

export interface SelectedKeyframe {
  deckId: string;
  specKind: Exclude<ManipulationKind, 'all'>;
  beat: number;
  value: number;
  origin: AstOrigin;
}

const TUTORIALS_KEY = 'djmix.tutorials';

/** Tutorial mode: on the first launch, then as last chosen. */
function savedTutorialMode(): { on: boolean; firstRun: boolean } {
  const saved = globalThis.localStorage?.getItem(TUTORIALS_KEY);
  return saved === 'on' || saved === 'off' ? { on: saved === 'on', firstRun: false } : { on: true, firstRun: true };
}

const tutorialStart = savedTutorialMode();

class UiStore {
  /** Tutorial mode: pointing at a feature shows a card explaining it. */
  tutorialMode = $state(tutorialStart.on);
  /** First launch: the status bar says how to turn tutorials off, until they are toggled or the hint closed. */
  tutorialHint = $state(tutorialStart.firstRun);
  viewStartBeat = $state(0);
  visibleBeats = $state(64); // Default 16-bar window
  followPlayhead = $state(false);
  rippleDrag = $state(false);
  dockCollapsed = $state(false);
  dockTab = $state<'inspector' | 'library'>('inspector');
  libraryTargetDeck = $state<string>('A');
  dockWidth = $state(savedDockWidth());
  dockResizing = $state(false);
  laneHeight = $state(savedLaneHeight() ?? DECK_DEFAULT_HEIGHT);
  laneHeightCustom = $state(savedLaneHeight() !== null);
  laneResizing = $state(false);
  hoverBeat = $state<number | null>(null);
  altHeld = $state(false);
  ctrlHeld = $state(false);
  selectedKeyframe = $state<SelectedKeyframe | null>(null);
  cancelDragToken = $state(0);
  /** Whether a pointer drag is in progress on the timeline, kept current by the canvas. */
  canvasDragActive = false;
  /** Width of the waveform lanes in CSS px, kept current by the timeline canvas. */
  lanesWidthPx = 1000;
  private wheelPanner = new WheelPanner();

  setTutorialMode(on: boolean) {
    this.tutorialMode = on;
    this.tutorialHint = false;
    globalThis.localStorage?.setItem(TUTORIALS_KEY, on ? 'on' : 'off');
  }

  /** Closes the first-launch hint, keeping tutorials on. */
  dismissTutorialHint() {
    this.setTutorialMode(this.tutorialMode);
  }

  totalBeats(): number {
    const placements = projectStore.snapshot?.compiled.placements ?? [];
    let maxB = 64;
    for (const p of placements) {
      maxB = Math.max(maxB, p.set_start_beat + p.duration_beats);
    }
    return maxB;
  }

  currentBeatMarkerStep(): number {
    const v = this.visibleBeats;
    return v <= 4
      ? 0.125
      : v <= 16
        ? 0.25
        : v <= 32
          ? 0.5
          : v <= 64
            ? 1
            : v <= 160
              ? 2
              : v <= 320
                ? 4
                : 8;
  }

  currentSnapStep(): number {
    return Math.max(0.0625, this.currentBeatMarkerStep() / 4);
  }

  get rippleActive(): boolean {
    return this.rippleDrag || this.ctrlHeld;
  }

  snapBeat(rawBeat: number, altOverride = false): number {
    if (altOverride || this.altHeld) return rawBeat;
    const step = this.currentSnapStep();
    return Math.round(rawBeat / step) * step;
  }

  clampViewport() {
    const maxB = this.totalBeats();
    this.visibleBeats = Math.max(1, Math.min(maxB, this.visibleBeats));
    this.viewStartBeat = Math.max(
      0,
      Math.min(Math.max(0, maxB - this.visibleBeats), this.viewStartBeat),
    );
  }

  /** Pans for horizontal wheel input: a side or tilt wheel, Shift+wheel, a trackpad swipe. */
  panByWheel(e: WheelEvent) {
    const width = Math.max(1, this.lanesWidthPx);
    const horizontal = Math.abs(e.deltaX) > Math.abs(e.deltaY);
    const along = wheelDeltaPx(horizontal ? e.deltaX : e.deltaY, e.deltaMode, width);
    const across = wheelDeltaPx(horizontal ? e.deltaY : e.deltaX, e.deltaMode, width);
    const px = this.wheelPanner.panPx(along, across, e.timeStamp);
    if (px === 0) return;
    this.followPlayhead = false;
    this.viewStartBeat += (px / width) * this.visibleBeats;
    this.clampViewport();
  }

  zoomBy(factor: number, anchorBeat?: number) {
    const maxB = this.totalBeats();
    const oldVis = this.visibleBeats;
    const newVis = Math.max(1, Math.min(maxB, oldVis * factor));
    const anchor = anchorBeat ?? this.viewStartBeat + oldVis * 0.5;
    const ratio = (anchor - this.viewStartBeat) / Math.max(1e-6, oldVis);
    this.visibleBeats = newVis;
    this.viewStartBeat = anchor - ratio * newVis;
    this.clampViewport();
  }

  setVisibleBeatsLog(normZeroToOne: number) {
    // normZeroToOne: 0 = widest (totalBeats), 1 = tightest (1 beat)
    const maxB = Math.max(1, this.totalBeats());
    const t = Math.min(1, Math.max(0, normZeroToOne));
    const nextVis = Math.max(1, Math.min(maxB, Math.pow(maxB, 1 - t)));
    const center = this.viewStartBeat + this.visibleBeats * 0.5;
    this.visibleBeats = nextVis;
    this.viewStartBeat = center - nextVis * 0.5;
    this.clampViewport();
  }

  getZoomLogNorm(): number {
    const maxB = Math.max(1.0001, this.totalBeats());
    const clampedVis = Math.max(1, Math.min(maxB, this.visibleBeats));
    return Math.min(1, Math.max(0, 1 - Math.log(clampedVis) / Math.log(maxB)));
  }

  zoomToFit() {
    this.visibleBeats = this.totalBeats();
    this.viewStartBeat = 0;
  }

  /** Sets the Console Dock width, clamped; `persist` remembers it for next launch. */
  setDockWidth(px: number, persist = false) {
    this.dockWidth = Math.round(Math.min(DOCK_MAX_WIDTH, Math.max(DOCK_MIN_WIDTH, px)));
    if (persist) globalThis.localStorage?.setItem(DOCK_WIDTH_KEY, String(this.dockWidth));
  }

  /** Auto-sizes decks to fill viewport height unless a custom deck height is set. */
  fitLaneHeight(availHeightPx: number, deckCount: number) {
    if (this.laneHeightCustom || availHeightPx <= 0) return;
    this.laneHeight = autoDeckHeight(availHeightPx, deckCount);
  }

  /** Sets a uniform height for all decks; `persist` remembers it for next launch. */
  setLaneHeight(px: number, persist = false) {
    this.laneHeightCustom = true;
    this.laneHeight = clampDeckHeight(px);
    if (persist) globalThis.localStorage?.setItem(DECK_HEIGHT_KEY, String(this.laneHeight));
  }

  /** Clears the custom height so all decks return to auto-fitting the viewport height. */
  resetLaneHeight(availHeightPx?: number, deckCount?: number) {
    this.laneHeightCustom = false;
    globalThis.localStorage?.removeItem(DECK_HEIGHT_KEY);
    if (availHeightPx && availHeightPx > 0 && deckCount) {
      this.fitLaneHeight(availHeightPx, deckCount);
    } else {
      this.laneHeight = DECK_DEFAULT_HEIGHT;
    }
  }

  triggerCancelDrag() {
    this.cancelDragToken += 1;
  }

  openLibraryForDeck(deck: string) {
    this.dockCollapsed = false;
    this.dockTab = 'library';
    this.libraryTargetDeck = deck;
  }

  diagnosticsTab = $state<'feedback' | 'logs' | null>(null);

  openDiagnostics(tab: 'feedback' | 'logs') {
    this.diagnosticsTab = tab;
  }

  closeDiagnostics() {
    this.diagnosticsTab = null;
  }
}

export const uiStore = new UiStore();
