import type { CompiledMix, Keyframe, TempoCurveKind, TempoSegment, TrackPlacement } from '../../ipc/types';
import { curveShape } from '../curves.ts';
import type { ManipSpec } from '../manipSpecs.ts';

export function beatToX(beat: number, viewStartBeat: number, pxPerBeat: number): number {
  return (beat - viewStartBeat) * pxPerBeat;
}

export function xToBeat(x: number, viewStartBeat: number, pxPerBeat: number): number {
  return viewStartBeat + x / pxPerBeat;
}

export function valToY(laneTop: number, laneH: number, norm: number): number {
  const pad = 10;
  return laneTop + laneH - pad - norm * (laneH - pad * 2);
}

export function yToNorm(laneTop: number, laneH: number, y: number): number {
  const pad = 10;
  return Math.min(1, Math.max(0, (laneTop + laneH - pad - y) / Math.max(1, laneH - pad * 2)));
}

/** Mix beat of a song's beat 0 (its first downbeat): its effects are timed from here. */
export function songZeroBeat(p: Pick<TrackPlacement, 'set_start_beat' | 'track_cue_in_beat'>): number {
  return p.set_start_beat - p.track_cue_in_beat;
}

/** The script's beat notation: `150b`, `150.5b`, or `-1.5b` for pre-downbeat positions. */
export function fmtBeats(beat: number): string {
  const clean = Math.abs(beat) < 1e-4 ? 0 : beat;
  const str = clean.toFixed(4).replace(/0+$/, '').replace(/\.$/, '');
  return `${str === '-0' ? '0' : str}b`;
}

export function distToSegment(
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

/** Distance from `(px, py)` to the lane segment from `k0` to `k1`, in the shape it is drawn. */
export function distToCurve(
  px: number,
  py: number,
  spec: Pick<ManipSpec, 'toNorm'>,
  y0: number,
  laneH: number,
  k0: Keyframe,
  k1: Keyframe,
  viewStartBeat: number,
  pxPerBeat: number,
): number {
  const xa = beatToX(k0.time.beat, viewStartBeat, pxPerBeat);
  const xb = beatToX(k1.time.beat, viewStartBeat, pxPerBeat);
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

function evalTempoCurve(curve: TempoCurveKind, u: number): number {
  if (curve === 'Linear') return u;
  if (curve === 'SCurve') return 0.5 - 0.5 * Math.cos(Math.PI * u);
  return curveShape({ SCurveWeighted: { tension: curve.SCurveWeighted } }, u);
}

function bpmFromSegments(segments: TempoSegment[], beat: number): number {
  if (beat <= 0) return segments[0].start_bpm;
  for (const seg of segments) {
    if (seg.end_beat === null) return seg.start_bpm;
    if (beat < seg.end_beat) {
      const u = Math.min(1, Math.max(0, (beat - seg.start_beat) / (seg.end_beat - seg.start_beat)));
      return seg.start_bpm + (seg.end_bpm - seg.start_bpm) * evalTempoCurve(seg.curve, u);
    }
  }
  return segments[segments.length - 1].end_bpm;
}

/** Evaluates the mix's BPM at `beat` from the compiler's `tempo_map` segments (or fallback fields). */
export function evalMixBpmAtBeat(compiled: CompiledMix | null | undefined, beat: number, fallbackBpm = 128): number {
  if (!compiled) return fallbackBpm;
  const segments = compiled.tempo_map?.segments;
  if (segments && segments.length > 0) {
    return bpmFromSegments(segments, beat);
  }
  const tempoAuto = compiled.automations.find((a) => a.target === 'MasterTempoBpm');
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
    compiled.placements.length > 0
      ? compiled.placements.reduce((earliest, p) =>
          p.set_start_beat < earliest.set_start_beat ? p : earliest,
        )
      : undefined;
  if (compiled.tempo_mode === 'AutoCrossfade' && firstPlacement?.target_bpm != null) {
    return firstPlacement.target_bpm;
  }
  return compiled.initial_bpm ?? fallbackBpm;
}
