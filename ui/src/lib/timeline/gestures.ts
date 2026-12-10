import type { AstOrigin, AutomationTrack, Keyframe, TrackPlacement } from '../../ipc/types';
import type { ConnectCandidate } from '../effectPlacement.ts';
import type { ManipSpec } from '../manipSpecs.ts';
import { beatToX } from './geometry.ts';

export const RULER_H = 26;
export const TEMPO_H = 22;
export const HEADER_H = RULER_H + TEMPO_H;
export const CLIP_PAD_Y = 4;
/** The top of the ruler where the loop (cycle) range sits: drag it to move the range. */
export const CYCLE_BAND_H = 10;
/** How near an edge of the loop range counts as grabbing it, in pixels. */
export const CYCLE_EDGE_PX = 5;

export interface DeckHeightDrag {
  boundaryIdx: number;
  startY: number;
  startHeight: number;
  wasCustom: boolean;
}

export type RulerDrag =
  | { mode: 'scrub' }
  | { mode: 'press'; anchorBeat: number; x0: number }
  | { mode: 'inout'; anchorBeat: number }
  /** `click` is what the press does if the pointer never moves: an edge is thin, so a click
   *  on it acts as a click beside it would (toggle looping in the band, else seek). */
  | { mode: 'cycle-edge'; edge: 'in' | 'out'; x0: number; moved: boolean; click: RulerReleaseIntent }
  | { mode: 'cycle-move'; grabBeat: number; in0: number; out0: number; x0: number; moved: boolean };

export type RulerMoveIntent =
  | { kind: 'none' }
  | { kind: 'previewCursor'; beat: number }
  | { kind: 'setInOut'; inBeat: number; outBeat: number };

export type RulerReleaseIntent =
  | { kind: 'none' }
  | { kind: 'seek'; beat: number }
  | { kind: 'toggleLoop' }
  | { kind: 'setLoopTrue' }
  | { kind: 'refreshLoop' };

export interface LoopRegionDrag {
  placement: TrackPlacement;
  anchorBeat: number;
  startBeat: number;
  endBeat: number;
}

export interface PlacementDrag {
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
}

export interface BoxSelectDrag {
  anchorBeat: number;
  anchorY: number;
  x: number;
  y: number;
  priorIds: number[];
  additive: boolean;
  hasDragged: boolean;
}

export interface ClearRangeDrag {
  anchorBeat: number;
  beat: number;
  anchorDeck: number;
  deck: number;
}

export interface TrimDrag {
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
}

export type KeyframeDrag =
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
    };

export interface PendingEffectAnchor {
  deckId: string;
  spec: ManipSpec;
  songId: number | null;
  minBeat: number;
  maxBeat: number;
  anchorOrigin: AstOrigin;
  anchorBeat: number;
  anchorValue: number;
  previewBeat: number;
  previewNorm: number;
  snapTarget: ConnectCandidate | null;
}

export interface HoveredSplitSeam {
  deckId: string;
  leftId: number;
  rightId: number;
  seamBeat: number;
}

export function rulerGridStep(visBeats: number): number {
  if (visBeats <= 4) return 0.25;
  if (visBeats <= 16) return 0.5;
  if (visBeats <= 32) return 1;
  if (visBeats <= 96) return 4;
  return 16;
}

export function hitCycleRange(
  x: number,
  y: number,
  hasValidInOut: boolean,
  inBeat: number | null,
  outBeat: number | null,
  viewStartBeat: number,
  pxPerBeat: number,
): 'in' | 'out' | 'body' | null {
  if (!hasValidInOut || inBeat === null || outBeat === null) return null;
  const ix0 = beatToX(inBeat, viewStartBeat, pxPerBeat);
  const ix1 = beatToX(outBeat, viewStartBeat, pxPerBeat);
  if (Math.abs(x - ix0) <= CYCLE_EDGE_PX) return 'in';
  if (Math.abs(x - ix1) <= CYCLE_EDGE_PX) return 'out';
  if (x > ix0 && x < ix1 && y <= CYCLE_BAND_H) return 'body';
  return null;
}

export function stepRulerDrag(
  drag: RulerDrag,
  params: {
    x: number;
    rawBeat: number;
    snappedBeat: number;
    step: number;
    totalBeats: number;
    inBeat: number | null;
    outBeat: number | null;
    snapShift: (beat: number) => number;
  },
): { nextDrag: RulerDrag; intent: RulerMoveIntent } {
  const { x, rawBeat, snappedBeat, step, totalBeats, inBeat, outBeat, snapShift } = params;
  if (drag.mode === 'scrub') {
    return { nextDrag: drag, intent: { kind: 'previewCursor', beat: snappedBeat } };
  }
  if (drag.mode === 'press') {
    if (Math.abs(x - drag.x0) > 4) {
      return {
        nextDrag: { mode: 'inout', anchorBeat: drag.anchorBeat },
        intent: dragRange(drag.anchorBeat, rawBeat, snappedBeat, step, totalBeats),
      };
    }
    return { nextDrag: drag, intent: { kind: 'none' } };
  }
  if (drag.mode === 'inout') {
    return { nextDrag: drag, intent: dragRange(drag.anchorBeat, rawBeat, snappedBeat, step, totalBeats) };
  }
  if (drag.mode === 'cycle-edge') {
    const moved = drag.moved || Math.abs(x - drag.x0) > 3;
    if (!moved) return { nextDrag: drag, intent: { kind: 'none' } };
    if (!drag.moved) drag = { ...drag, moved };
    const other = (drag.edge === 'in' ? outBeat : inBeat) ?? 0;
    const minStep = step || 0.25;
    if (drag.edge === 'in') {
      return { nextDrag: drag, intent: { kind: 'setInOut', inBeat: Math.min(snappedBeat, other - minStep), outBeat: other } };
    }
    return { nextDrag: drag, intent: { kind: 'setInOut', inBeat: other, outBeat: Math.max(snappedBeat, other + minStep) } };
  }
  // cycle-move
  const moved = drag.moved || Math.abs(x - drag.x0) > 3;
  const nextDrag: RulerDrag = { ...drag, moved };
  if (!moved) return { nextDrag, intent: { kind: 'none' } };
  const len = drag.out0 - drag.in0;
  const start = Math.max(0, Math.min(totalBeats - len, snapShift(drag.in0 + (rawBeat - drag.grabBeat))));
  return { nextDrag, intent: { kind: 'setInOut', inBeat: start, outBeat: start + len } };
}

/**
 * The range a drag from `anchor` makes: at least one snap step long, toward the pointer, so a
 * short drag never snaps both ends onto the same grid line (and leaves no range at all).
 */
function dragRange(anchor: number, rawBeat: number, snappedBeat: number, step: number, totalBeats: number): RulerMoveIntent {
  const minStep = step || 0.25;
  let lo = Math.min(anchor, snappedBeat);
  let hi = Math.max(anchor, snappedBeat);
  if (hi - lo < minStep) {
    if (rawBeat >= anchor) {
      lo = anchor;
      hi = anchor + minStep;
    } else {
      lo = anchor - minStep;
      hi = anchor;
    }
  }
  if (lo < 0) [lo, hi] = [0, Math.max(hi, minStep)];
  if (totalBeats > minStep && hi > totalBeats) [lo, hi] = [Math.min(lo, totalBeats - minStep), totalBeats];
  return { kind: 'setInOut', inBeat: lo, outBeat: hi };
}

export function finishRulerDrag(
  drag: RulerDrag,
  cursorBeat: number,
  hasValidInOut: boolean,
  loopRange: boolean,
): RulerReleaseIntent {
  if (drag.mode === 'scrub') return { kind: 'seek', beat: cursorBeat };
  if (drag.mode === 'press') return { kind: 'seek', beat: drag.anchorBeat };
  if (drag.mode === 'cycle-move' && !drag.moved) return { kind: 'toggleLoop' };
  if (drag.mode === 'cycle-edge' && !drag.moved) return drag.click;
  if (drag.mode === 'inout') {
    if (!hasValidInOut) return { kind: 'none' };
    return loopRange ? { kind: 'refreshLoop' } : { kind: 'setLoopTrue' };
  }
  return { kind: 'refreshLoop' };
}

export function stepLoopRegionDrag(drag: LoopRegionDrag, snappedBeat: number): LoopRegionDrag {
  const p = drag.placement;
  const cur = Math.max(p.set_start_beat, Math.min(p.set_start_beat + p.duration_beats, snappedBeat));
  return {
    ...drag,
    startBeat: Math.min(drag.anchorBeat, cur),
    endBeat: Math.max(drag.anchorBeat, cur),
  };
}

export function stepTrimDrag(
  drag: TrimDrag,
  x: number,
  snappedBeat: number,
  totalTrackBeats: number,
  downbeatBeats: number,
): TrimDrag | null {
  if (!drag.hasDragged && Math.abs(x - drag.startX) < 4) return null;
  const p = drag.placement;
  if (drag.side === 'right') {
    const maxDur = Math.max(0.0625, totalTrackBeats - downbeatBeats - p.track_cue_in_beat);
    const nextDur = Math.min(maxDur, Math.max(0.0625, snappedBeat - p.set_start_beat));
    return { ...drag, durationBeats: nextDur, hasDragged: true };
  }
  const endBeat = p.set_start_beat + p.duration_beats;
  const clampedStart = Math.max(0, Math.min(endBeat - 0.0625, snappedBeat));
  const delta = clampedStart - p.set_start_beat;
  const nextCue = Math.max(-downbeatBeats, p.track_cue_in_beat + delta);
  const actualDelta = nextCue - p.track_cue_in_beat;
  return {
    ...drag,
    startBeat: p.set_start_beat + actualDelta,
    cueInBeat: nextCue,
    durationBeats: p.duration_beats - actualDelta,
    hasDragged: true,
  };
}

export function placementHitAt(
  x: number,
  y: number,
  placements: TrackPlacement[],
  decks: string[],
  laneH: number,
  viewStartBeat: number,
  pxPerBeat: number,
): TrackPlacement | null {
  const idx = Math.floor(y / laneH);
  if (idx < 0 || idx >= decks.length) return null;
  if (y < idx * laneH + CLIP_PAD_Y || y > (idx + 1) * laneH - CLIP_PAD_Y) return null;
  return (
    placements.find((p) => {
      if (p.deck !== decks[idx]) return false;
      const x0 = beatToX(p.set_start_beat, viewStartBeat, pxPerBeat);
      return x >= x0 && x <= x0 + p.duration_beats * pxPerBeat;
    }) ?? null
  );
}
