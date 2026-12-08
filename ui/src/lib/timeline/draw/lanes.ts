import type { CompiledMix, Keyframe, LibraryEntry, PeakTexels } from '../../../ipc/types';
import { curveShape, curveTypeForTension } from '../../curves.ts';
import { collectCombinableSplitSeams } from '../../clipSplitSeam.ts';
import type { EffectSelection } from '../../effectRange.ts';
import { isKeyframeUnconnected, isSegmentConnected } from '../../effectPlacement.ts';
import type { ManipSpec } from '../../manipSpecs.ts';
import type { SyncedMoveResult } from '../../placementSelection.ts';
import { buildSongColorMap, songColorByIndex } from '../../songColors.ts';
import { buildLibraryPathIndex, formatDeckClipLabel } from '../../trackLabel.ts';
import { PEAK_TEXEL, peakCount, peakValue } from '../../peakTexels.ts';
import { beatToX, evalMixBpmAtBeat, valToY } from '../geometry.ts';
import {
  CLIP_PAD_Y,
  rulerGridStep,
  type HoveredSplitSeam,
  type KeyframeDrag,
  type LoopRegionDrag,
  type PendingEffectAnchor,
  type PlacementDrag,
  type TrimDrag,
} from '../gestures.ts';

/** A track whose peaks have not arrived. */
const EMPTY_PEAKS: PeakTexels = new Uint8Array(0);

export interface LanesViewModel {
  width: number;
  height: number;
  dpr: number;
  usingGpu: boolean;
  decks: string[];
  laneH: number;
  viewStartBeat: number;
  visibleBeats: number;
  totalBeats: number;
  beatMarkerStep: number;
  compiled: CompiledMix | null;
  peaksByTrack: Record<string, PeakTexels>;
  libraryTracks: LibraryEntry[];
  specs: ManipSpec[];
  activeSingleSpec: ManipSpec | null;
  dragMoves: SyncedMoveResult | null;
  draggingTrim: TrimDrag | null;
  draggingLoop: LoopRegionDrag | null;
  draggingKf: KeyframeDrag | null;
  draggingPlacement: PlacementDrag | null;
  pendingAnchor: PendingEffectAnchor | null;
  hoveredSplitSeam: HoveredSplitSeam | null;
  clearSel: EffectSelection | null;
  selectedKeyframeOrigin: { byte_start: number; byte_end: number } | null;
  isPlacementSelected: (id: number) => boolean;
  loopRegion: { placementId: number; startBeat: number; endBeat: number } | null;
  loopCount: number;
  soloDeck: string | null;
  mutedDecks: string[];
  currentBpm: number;
}

/** Binary-searches sorted keyframes for the index range `[start, end)` overlapping `[viewStartBeat, viewEndBeat]`, keeping 1 neighbor on each side for connecting segments. */
export function visibleKeyframeRange(
  keyframes: readonly Keyframe[],
  viewStartBeat: number,
  viewEndBeat: number,
): { start: number; end: number } {
  const n = keyframes.length;
  if (n === 0) return { start: 0, end: 0 };
  let lo = 0;
  let hi = n;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (keyframes[mid].time.beat < viewStartBeat) lo = mid + 1;
    else hi = mid;
  }
  const start = Math.max(0, lo - 1);

  lo = start;
  hi = n;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (keyframes[mid].time.beat <= viewEndBeat) lo = mid + 1;
    else hi = mid;
  }
  const end = Math.min(n, lo + 1);
  return { start, end };
}

export function drawLanesPass(ctx: CanvasRenderingContext2D, vm: LanesViewModel) {
  const { width, height, dpr, usingGpu, decks, laneH, viewStartBeat, visibleBeats, totalBeats } = vm;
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

  const pxPerBeat = width / visibleBeats;
  const viewEnd = viewStartBeat + visibleBeats;

  // Vertical grid lines
  const stepBeats = rulerGridStep(visibleBeats);
  const firstGrid = Math.floor(viewStartBeat / stepBeats) * stepBeats;
  for (let b = firstGrid; b <= viewEnd; b += stepBeats) {
    if (b < 0 || b > totalBeats) continue;
    const x = beatToX(b, viewStartBeat, pxPerBeat);
    const isBar = Math.abs(b % 4) < 1e-6;
    const isPhrase = Math.abs(b % 16) < 1e-6;
    ctx.strokeStyle = isPhrase ? '#323238' : isBar ? '#222227' : '#18181c';
    ctx.beginPath();
    ctx.moveTo(x, 0);
    ctx.lineTo(x, height);
    ctx.stroke();
  }

  const snap = vm.compiled;
  if (snap) {
    const songColors = buildSongColorMap(snap);
    const libraryIndex = buildLibraryPathIndex(vm.libraryTracks);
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

      // Neutral reference line when a single manipulation is active
      if (vm.activeSingleSpec) {
        const defVal =
          vm.activeSingleSpec.kind === 'echo.time'
            ? snap.default_echo_beats
            : vm.activeSingleSpec.defaultPhysical;
        const defY = valToY(y0, laneH, vm.activeSingleSpec.toNorm(defVal));
        ctx.save();
        ctx.strokeStyle = 'rgba(255, 255, 255, 0.11)';
        ctx.setLineDash([4, 4]);
        ctx.beginPath();
        ctx.moveTo(0, defY);
        ctx.lineTo(width, defY);
        ctx.stroke();
        ctx.restore();
      }

      const placements = snap.placements.filter((p) => {
        const moved = vm.dragMoves?.byId.get(p.id);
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
        const isTrimmed = vm.draggingTrim !== null && vm.draggingTrim.placement.id === p.id;
        const moved = vm.dragMoves?.byId.get(p.id);
        const startBeat = isTrimmed
          ? vm.draggingTrim!.startBeat
          : moved
            ? moved.newStartBeat
            : p.set_start_beat;
        const durBeats = isTrimmed ? vm.draggingTrim!.durationBeats : p.duration_beats;
        const cueInBeats = isTrimmed ? vm.draggingTrim!.cueInBeat : p.track_cue_in_beat;
        const isSelected = vm.isPlacementSelected(p.id);

        if (isTrimmed) {
          const gx0 = beatToX(vm.draggingTrim!.minFullBeat, viewStartBeat, pxPerBeat);
          const gx1 = beatToX(vm.draggingTrim!.maxFullBeat, viewStartBeat, pxPerBeat);
          if (gx1 > gx0) {
            ctx.save();
            ctx.strokeStyle = 'rgba(56, 189, 248, 0.45)';
            ctx.setLineDash([5, 4]);
            ctx.strokeRect(gx0, clipTop + 1, gx1 - gx0, clipH - 2);
            ctx.restore();
          }
        }

        const x0 = beatToX(startBeat, viewStartBeat, pxPerBeat);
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

        const peaks = vm.peaksByTrack[p.track_id] ?? EMPTY_PEAKS;
        const asset = snap.tracks[p.track_id];
        if (!usingGpu && peakCount(peaks) > 0 && w > 0) {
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
          const barStep = 0.5;
          const startPx = Math.max(0, Math.floor((drawX0 - x0) / barStep) * barStep);
          const endPx = Math.min(w, Math.ceil((drawX1 - x0) / barStep) * barStep);
          const nPeaks = peakCount(peaks);

          for (let px = startPx; px < endPx; px += barStep) {
            const frac0 = startFrac + (px / w) * (endFrac - startFrac);
            const frac1 = startFrac + ((px + barStep) / w) * (endFrac - startFrac);
            const b0 = Math.min(nPeaks - 1, Math.max(0, Math.floor(frac0 * nPeaks)));
            const b1 = Math.min(nPeaks, Math.max(b0 + 1, Math.ceil(frac1 * nPeaks)));

            let lowPeak = 0;
            let mhPeak = 0;
            let fallbackPeak = 0;
            for (let bi = b0; bi < b1; bi++) {
              const low = peakValue(peaks, bi, PEAK_TEXEL.low);
              const midHigh = peakValue(peaks, bi, PEAK_TEXEL.midHigh);
              if (low > lowPeak) lowPeak = low;
              if (midHigh > mhPeak) mhPeak = midHigh;
              const env = peakValue(peaks, bi, PEAK_TEXEL.envelope);
              if (env > fallbackPeak) fallbackPeak = env;
            }

            if (lowPeak === 0 && mhPeak === 0 && fallbackPeak > 0) {
              mhPeak = fallbackPeak;
            }

            const lowH = Math.min(amp, lowPeak * amp);
            const mhH = Math.min(amp, mhPeak * amp);

            if (lowH >= mhH) {
              const outerH = Math.max(1, lowH * 2);
              ctx.fillStyle = 'rgba(249, 115, 22, 0.84)';
              ctx.fillRect(x0 + px, midY - outerH * 0.5, barStep, outerH);

              if (mhH > 0.25) {
                const innerH = Math.max(1, Math.min(mhH, lowH * 0.72) * 2);
                ctx.fillStyle = 'rgba(125, 211, 252, 0.90)';
                ctx.fillRect(x0 + px, midY - innerH * 0.5, barStep, innerH);
              }
            } else {
              const outerH = Math.max(1, mhH * 2);
              ctx.fillStyle = 'rgba(56, 189, 248, 0.82)';
              ctx.fillRect(x0 + px, midY - outerH * 0.5, barStep, outerH);

              if (lowH > 0.25) {
                const innerH = Math.max(1, Math.min(lowH, mhH * 0.72) * 2);
                ctx.fillStyle = 'rgba(251, 146, 60, 0.90)';
                ctx.fillRect(x0 + px, midY - innerH * 0.5, barStep, innerH);
              }
            }
          }
        }

        // Zoom-scaled beatmarker ticks on waveform
        if (w > 0) {
          const beatMarkerStep = vm.beatMarkerStep;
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
                const mx = beatToX(startBeat + (sb0 - cueInBeats), viewStartBeat, pxPerBeat);
                drawTick(mx, Math.abs(beatIdx) % 4 === 0);
              } else {
                const tNext = i + 1 < customBeats.length ? customBeats[i + 1] : t0 + 60 / bpm;
                const sbNext = ((tNext - downbeatSec) * bpm) / 60;
                for (let k = 0; k < subdivs; k++) {
                  const sb = sb0 + (k / subdivs) * (sbNext - sb0);
                  if (sb < cueInBeats || sb > cueInBeats + durBeats) continue;
                  const mx = beatToX(startBeat + (sb - cueInBeats), viewStartBeat, pxPerBeat);
                  drawTick(mx, k === 0 && Math.abs(Math.round(sb0)) % 4 === 0);
                }
              }
            }
          } else {
            const firstBeat = Math.ceil(cueInBeats / beatMarkerStep) * beatMarkerStep;
            for (let b = firstBeat; b <= cueInBeats + durBeats; b += beatMarkerStep) {
              const mx = beatToX(startBeat + (b - cueInBeats), viewStartBeat, pxPerBeat);
              drawTick(mx, Math.abs(b - Math.round(b / 4) * 4) < 1e-4);
            }
          }
        }

        // Clip title pill badge
        const clipPlayBpm =
          p.sync_mode === 'FreeRun'
            ? (asset?.beatgrid.bpm ?? evalMixBpmAtBeat(snap, startBeat, vm.currentBpm))
            : snap.tempo_mode === 'Manual'
              ? (snap.initial_bpm ?? vm.currentBpm)
              : (p.target_bpm ?? evalMixBpmAtBeat(snap, startBeat, vm.currentBpm));
        const clipInfo = formatDeckClipLabel({
          trackId: p.track_id,
          asset,
          mixBpm: clipPlayBpm,
          libraryIndex,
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
          vm.draggingLoop && vm.draggingLoop.placement.id === p.id
            ? vm.draggingLoop
            : vm.loopRegion && vm.loopRegion.placementId === p.id
              ? vm.loopRegion
              : null;
        if (activeLoop && activeLoop.endBeat > activeLoop.startBeat) {
          const lx0 = Math.max(0, beatToX(activeLoop.startBeat, viewStartBeat, pxPerBeat));
          const lx1 = Math.min(width, beatToX(activeLoop.endBeat, viewStartBeat, pxPerBeat));
          if (lx1 > lx0) {
            ctx.fillStyle = 'rgba(245, 158, 11, 0.25)';
            ctx.fillRect(lx0, clipTop, lx1 - lx0, clipH);
            ctx.strokeStyle = '#f59e0b';
            ctx.lineWidth = 2;
            ctx.strokeRect(lx0, clipTop, lx1 - lx0, clipH);
            ctx.lineWidth = 1;
            const loopLbl = `Loop ${(activeLoop.endBeat - activeLoop.startBeat).toFixed(2)}b ×${vm.loopCount}`;
            ctx.fillStyle = 'rgba(9, 9, 11, 0.82)';
            ctx.fillRect(lx0 + 3, clipBottom - 18, ctx.measureText(loopLbl).width + 8, 15);
            ctx.fillStyle = '#fde68a';
            ctx.fillText(loopLbl, lx0 + 7, clipBottom - 7);
          }
        }
      }

      // Combinable split seam markers
      if (!vm.dragMoves && !vm.draggingTrim) {
        for (const seam of collectCombinableSplitSeams(snap.placements, deckId)) {
          const sx = beatToX(seam.seamBeat, viewStartBeat, pxPerBeat);
          if (sx < -6 || sx > width + 6) continue;
          const isHovered =
            vm.hoveredSplitSeam &&
            vm.hoveredSplitSeam.deckId === deckId &&
            vm.hoveredSplitSeam.leftId === seam.left.id &&
            vm.hoveredSplitSeam.rightId === seam.right.id;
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
      for (const spec of vm.specs) {
        const track = snap.automations.find((a) => spec.matches(a.target, deckId));
        if (!track || track.keyframes.length === 0) continue;

        const activeCurveDrag =
          vm.draggingKf?.mode === 'curve' &&
          vm.draggingKf.deckId === deckId &&
          vm.draggingKf.spec.kind === spec.kind &&
          vm.draggingKf.hasDragged
            ? vm.draggingKf
            : null;
        const { start: visStart, end: visEnd } = visibleKeyframeRange(
          track.keyframes,
          viewStartBeat,
          viewEnd,
        );
        const yOf = (value: number) => valToY(y0, laneH, spec.toNorm(value));
        const evalPt = (ki: number) => {
          const kf = track.keyframes[ki];
          const isDragged = vm.draggingKf?.mode === 'keyframe' && vm.draggingKf.kf === kf;
          const curve =
            activeCurveDrag && activeCurveDrag.left === kf
              ? curveTypeForTension(activeCurveDrag.tension)
              : kf.curve;
          return {
            curve,
            beat: isDragged ? vm.draggingKf!.beat : kf.time.beat,
            value: isDragged ? spec.fromNorm(vm.draggingKf!.norm) : kf.value,
          };
        };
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
        for (let i = visStart; i + 1 < visEnd; i++) {
          if (!isSegmentConnected(track, i)) continue;
          const a = evalPt(i);
          const b = evalPt(i + 1);
          const xa = beatToX(a.beat, viewStartBeat, pxPerBeat);
          const xb = beatToX(b.beat, viewStartBeat, pxPerBeat);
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

        // Keyframe nodes (visible range; also include dragged keyframe if dragged off/into edge)
        for (let ki = visStart; ki < visEnd; ki++) {
          const kf: Keyframe = track.keyframes[ki];
          const isDragged = vm.draggingKf?.mode === 'keyframe' && vm.draggingKf.kf === kf;
          const b = isDragged ? vm.draggingKf!.beat : kf.time.beat;
          const norm = isDragged ? vm.draggingKf!.norm : spec.toNorm(kf.value);
          const kx = beatToX(b, viewStartBeat, pxPerBeat);
          if (kx < -14 || kx > width + 14) continue;
          const ky = valToY(y0, laneH, norm);

          const isSelectedKf =
            vm.selectedKeyframeOrigin &&
            kf.origin &&
            vm.selectedKeyframeOrigin.byte_start === kf.origin.byte_start &&
            vm.selectedKeyframeOrigin.byte_end === kf.origin.byte_end;
          const isPendingSnap =
            vm.pendingAnchor?.snapTarget?.kf === kf ||
            (vm.pendingAnchor &&
              kf.origin &&
              vm.pendingAnchor.anchorOrigin.byte_start === kf.origin.byte_start &&
              vm.pendingAnchor.anchorOrigin.byte_end === kf.origin.byte_end);

          if (isSelectedKf || isDragged || isPendingSnap) {
            ctx.strokeStyle = '#ffffff';
            ctx.lineWidth = isPendingSnap ? 2 : 1.5;
            ctx.beginPath();
            ctx.arc(kx, ky, isPendingSnap ? 8.5 : 7.5, 0, Math.PI * 2);
            ctx.stroke();
            ctx.lineWidth = 1;
          }
          if (vm.clearSel?.keyframes.has(kf)) {
            ctx.strokeStyle = '#fb7185';
            ctx.lineWidth = 2;
            ctx.beginPath();
            ctx.arc(kx, ky, 8, 0, Math.PI * 2);
            ctx.stroke();
            ctx.lineWidth = 1;
          }

          if (isKeyframeUnconnected(track, ki)) {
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
          vm.draggingKf?.mode === 'line' &&
          vm.draggingKf.deckId === deckId &&
          vm.draggingKf.spec.kind === spec.kind
        ) {
          const lx = beatToX(vm.draggingKf.beat, viewStartBeat, pxPerBeat);
          const ly = valToY(y0, laneH, vm.draggingKf.norm);
          ctx.fillStyle = '#ffffff';
          ctx.beginPath();
          ctx.arc(lx, ly, 5.5, 0, Math.PI * 2);
          ctx.fill();
        }
      }

      // Dim muted or non-soloed deck lanes
      const isMuted = vm.mutedDecks.includes(deckId);
      const isDimmedBySolo = vm.soloDeck !== null && vm.soloDeck !== deckId;
      if (isMuted || isDimmedBySolo) {
        ctx.fillStyle = 'rgba(9, 9, 11, 0.56)';
        ctx.fillRect(0, y0, width, laneH - 1);
      }
    });
  }

  // Dragged songs carry their own effects: ghost all selected songs' effects in sync.
  if (vm.draggingPlacement?.hasDragged && snap && vm.dragMoves) {
    for (const moved of vm.dragMoves.moves) {
      const p = snap.placements.find((x) => x.id === moved.placementId);
      if (!p) continue;
      const shift = moved.newStartBeat - p.set_start_beat;
      const row = Math.max(0, decks.indexOf(moved.newDeck));
      for (const spec of vm.specs) {
        for (const track of snap.automations) {
          if (!spec.matches(track.target, p.deck)) continue;
          for (const kf of track.keyframes) {
            if (kf.origin?.song !== p.id) continue;
            const gx = beatToX(kf.time.beat + shift, viewStartBeat, pxPerBeat);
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
