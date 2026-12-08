import type { TrackPlacement } from '../../../ipc/types';
import type { EffectSelection } from '../../effectRange.ts';
import { beatToX, valToY } from '../geometry.ts';
import {
  CLIP_PAD_Y,
  type BoxSelectDrag,
  type HoveredSplitSeam,
  type KeyframeDrag,
  type PendingEffectAnchor,
  type PlacementDrag,
  type TrimDrag,
} from '../gestures.ts';

export interface OverlayViewModel {
  width: number;
  height: number;
  dpr: number;
  decks: string[];
  laneH: number;
  viewStartBeat: number;
  visibleBeats: number;
  cursorBeat: number;
  loopRange: boolean;
  hasValidInOut: boolean;
  inBeat: number | null;
  outBeat: number | null;
  clearWindow: { lo: number; hi: number; firstDeck: number; lastDeck: number } | null;
  clearSel: EffectSelection | null;
  draggingBox: BoxSelectDrag | null;
  dropInsertTarget: TrackPlacement | null;
  pendingAnchor: PendingEffectAnchor | null;
  draggingKf: KeyframeDrag | null;
  draggingTrim: TrimDrag | null;
  draggingPlacement: PlacementDrag | null;
  hoveredSplitSeam: HoveredSplitSeam | null;
}

export function drawOverlayPass(ctx: CanvasRenderingContext2D, vm: OverlayViewModel) {
  const { width, height, dpr, decks, laneH, viewStartBeat, visibleBeats } = vm;
  const pxW = Math.round(width * dpr);
  const pxH = Math.round(height * dpr);

  ctx.save();
  ctx.clearRect(0, 0, pxW, pxH);
  ctx.scale(dpr, dpr);

  const pxPerBeat = width / visibleBeats;

  // Loop range boundaries down the lanes while looping.
  if (vm.loopRange && vm.hasValidInOut && vm.inBeat !== null && vm.outBeat !== null) {
    ctx.fillStyle = 'rgba(245, 158, 11, 0.55)';
    for (const b of [vm.inBeat, vm.outBeat]) {
      const x = beatToX(b, viewStartBeat, pxPerBeat);
      if (x >= -1 && x <= width + 1) ctx.fillRect(Math.round(x) - 0.5, 0, 1, height);
    }
  }

  // Range-clear window and what it will take
  if (vm.clearWindow) {
    const win = vm.clearWindow;
    const wx0 = beatToX(win.lo, viewStartBeat, pxPerBeat);
    const wx1 = beatToX(win.hi, viewStartBeat, pxPerBeat);
    const wy0 = win.firstDeck * laneH;
    const wy1 = (win.lastDeck + 1) * laneH;
    ctx.fillStyle = 'rgba(251, 113, 133, 0.10)';
    ctx.fillRect(wx0, wy0, wx1 - wx0, wy1 - wy0);
    ctx.save();
    ctx.strokeStyle = '#fb7185';
    ctx.setLineDash([5, 4]);
    ctx.strokeRect(wx0 + 0.5, wy0 + 0.5, Math.max(0, wx1 - wx0 - 1), wy1 - wy0 - 1);
    ctx.restore();
    const n = vm.clearSel?.effects ?? 0;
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
  if (vm.draggingBox?.hasDragged) {
    const bx0 = beatToX(vm.draggingBox.anchorBeat, viewStartBeat, pxPerBeat);
    const left = Math.min(bx0, vm.draggingBox.x);
    const top = Math.min(vm.draggingBox.anchorY, vm.draggingBox.y);
    const w = Math.abs(vm.draggingBox.x - bx0);
    const h = Math.abs(vm.draggingBox.y - vm.draggingBox.anchorY);
    ctx.fillStyle = 'rgba(56, 189, 248, 0.08)';
    ctx.fillRect(left, top, w, h);
    ctx.save();
    ctx.strokeStyle = '#38bdf8';
    ctx.setLineDash([4, 3]);
    ctx.strokeRect(left + 0.5, top + 0.5, Math.max(0, w - 1), Math.max(0, h - 1));
    ctx.restore();
  }

  // Library song about to be inserted after a song (later songs move back)
  if (vm.dropInsertTarget) {
    const t = vm.dropInsertTarget;
    const idx = Math.max(0, decks.indexOf(t.deck));
    const ex = beatToX(t.set_start_beat + t.duration_beats, viewStartBeat, pxPerBeat);
    const sx = beatToX(t.set_start_beat, viewStartBeat, pxPerBeat);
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
  if (vm.pendingAnchor) {
    const pa = vm.pendingAnchor;
    const idx = Math.max(0, decks.indexOf(pa.deckId));
    const y0 = idx * laneH;
    const ax = beatToX(pa.anchorBeat, viewStartBeat, pxPerBeat);
    const ay = valToY(y0, laneH, pa.spec.toNorm(pa.anchorValue));
    const bx = beatToX(pa.previewBeat, viewStartBeat, pxPerBeat);
    const by = valToY(y0, laneH, pa.previewNorm);

    ctx.save();
    ctx.strokeStyle = pa.spec.color;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.moveTo(ax, ay);
    ctx.lineTo(bx, by);
    ctx.stroke();

    ctx.strokeStyle = '#ffffff';
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    ctx.arc(ax, ay, 7.5, 0, Math.PI * 2);
    ctx.stroke();

    ctx.fillStyle = pa.spec.pointColor;
    ctx.beginPath();
    ctx.arc(bx, by, 5, 0, Math.PI * 2);
    ctx.fill();
    ctx.strokeStyle = '#ffffff';
    ctx.lineWidth = 1.5;
    ctx.stroke();

    const valText = pa.snapTarget
      ? `Connect ${pa.anchorBeat.toFixed(2)}b ↔ ${pa.snapTarget.kf.time.beat.toFixed(2)}b`
      : `${pa.spec.formatDisplay(pa.spec.fromNorm(pa.previewNorm))} @ ${pa.previewBeat.toFixed(2)}b`;
    ctx.font = '10px ui-monospace, monospace';
    const tw = ctx.measureText(valText).width + 10;
    const tipX = Math.max(4, Math.min(width - tw - 4, bx - tw * 0.5));
    const tipY = Math.max(y0 + 4, by - 24);
    ctx.fillStyle = '#1e1e24';
    ctx.strokeStyle = pa.spec.color;
    ctx.lineWidth = 1;
    ctx.fillRect(tipX, tipY, tw, 17);
    ctx.strokeRect(tipX, tipY, tw, 17);
    ctx.fillStyle = '#f4f4f5';
    ctx.fillText(valText, tipX + 5, tipY + 12);
    ctx.restore();
  }

  // Floating value @ beat or S-curve tension tooltip during active drag
  if (vm.draggingKf) {
    const dk = vm.draggingKf;
    const idx = Math.max(0, decks.indexOf(dk.deckId));
    const y0 = idx * laneH;
    const curveDrag = dk.mode === 'curve' && dk.hasDragged ? dk : null;
    const tx = curveDrag ? curveDrag.cursorX : beatToX(dk.beat, viewStartBeat, pxPerBeat);
    const ty = curveDrag ? curveDrag.cursorY : valToY(y0, laneH, dk.norm);
    const valText = curveDrag
      ? curveDrag.tension <= 1.05
        ? 'Linear (center)'
        : `S-Curve ${curveDrag.tension.toFixed(2)}`
      : `${dk.spec.formatDisplay(dk.spec.fromNorm(dk.norm))} @ ${dk.beat.toFixed(2)}b`;
    ctx.font = '10px ui-monospace, monospace';
    const tw = ctx.measureText(valText).width + 10;
    const bx = Math.max(4, Math.min(width - tw - 4, tx - tw * 0.5));
    const by = Math.max(y0 + 4, ty - 24);
    ctx.fillStyle = '#1e1e24';
    ctx.strokeStyle = dk.spec.color;
    ctx.fillRect(bx, by, tw, 17);
    ctx.strokeRect(bx, by, tw, 17);
    ctx.fillStyle = '#f4f4f5';
    ctx.fillText(valText, bx + 5, by + 12);
  }

  // Floating split-seam combine hint on hover
  if (vm.hoveredSplitSeam && !vm.draggingKf && !vm.draggingTrim && !vm.draggingPlacement && !vm.pendingAnchor) {
    const idx = decks.indexOf(vm.hoveredSplitSeam.deckId);
    if (idx >= 0) {
      const y0 = idx * laneH;
      const sx = beatToX(vm.hoveredSplitSeam.seamBeat, viewStartBeat, pxPerBeat);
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
  const px = beatToX(vm.cursorBeat, viewStartBeat, pxPerBeat);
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
