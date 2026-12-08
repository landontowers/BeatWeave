import type { CompiledMix } from '../../../ipc/types';
import { beatToX, evalMixBpmAtBeat, xToBeat } from '../geometry.ts';
import { HEADER_H, RULER_H, TEMPO_H, rulerGridStep } from '../gestures.ts';

export interface HeaderStaticViewModel {
  width: number;
  dpr: number;
  viewStartBeat: number;
  visibleBeats: number;
  totalBeats: number;
  hasValidInOut: boolean;
  inBeat: number | null;
  outBeat: number | null;
  loopRange: boolean;
  compiled: CompiledMix | null;
  fallbackBpm: number;
}

export function drawHeaderStaticPass(ctx: CanvasRenderingContext2D, vm: HeaderStaticViewModel) {
  const { width, dpr, viewStartBeat, visibleBeats, totalBeats } = vm;
  ctx.save();
  ctx.scale(dpr, dpr);

  // Ruler & tempo strip backgrounds
  ctx.fillStyle = '#18181b';
  ctx.fillRect(0, 0, width, RULER_H);
  ctx.fillStyle = '#101014';
  ctx.fillRect(0, RULER_H, width, TEMPO_H);

  const pxPerBeat = width / visibleBeats;
  const viewEnd = viewStartBeat + visibleBeats;

  // [In .. Out] loop range on the ruler: amber while looping, grey when not.
  if (vm.hasValidInOut && vm.inBeat !== null && vm.outBeat !== null) {
    const ix0 = Math.max(0, beatToX(vm.inBeat, viewStartBeat, pxPerBeat));
    const ix1 = Math.min(width, beatToX(vm.outBeat, viewStartBeat, pxPerBeat));
    if (ix1 > ix0) {
      const on = vm.loopRange;
      ctx.fillStyle = on ? 'rgba(245, 158, 11, 0.18)' : 'rgba(161, 161, 170, 0.12)';
      ctx.fillRect(ix0, 0, ix1 - ix0, RULER_H);
      ctx.fillStyle = on ? 'rgba(245, 158, 11, 0.85)' : 'rgba(161, 161, 170, 0.45)';
      ctx.fillRect(ix0, 0, ix1 - ix0, 10);
      ctx.fillStyle = on ? '#f59e0b' : '#71717a';
      ctx.fillRect(ix0, 0, 2, RULER_H);
      ctx.fillRect(ix1 - 2, 0, 2, RULER_H);
    }
  }

  // Ruler ticks & bar labels
  ctx.font = '10px ui-monospace, monospace';
  const stepBeats = rulerGridStep(visibleBeats);
  const firstGrid = Math.floor(viewStartBeat / stepBeats) * stepBeats;
  for (let b = firstGrid; b <= viewEnd; b += stepBeats) {
    if (b < 0 || b > totalBeats) continue;
    const x = beatToX(b, viewStartBeat, pxPerBeat);
    const isBar = Math.abs(b % 4) < 1e-6;
    const isBeat = Math.abs(b % 1) < 1e-6;
    const isPhrase = Math.abs(b % 16) < 1e-6;

    ctx.strokeStyle = isPhrase ? '#52525b' : isBar ? '#3f3f46' : '#27272a';
    ctx.beginPath();
    ctx.moveTo(x, isBar ? 4 : isBeat ? 14 : 19);
    ctx.lineTo(x, RULER_H);
    ctx.stroke();

    if (isBar && (visibleBeats <= 80 || isPhrase)) {
      ctx.fillStyle = '#a1a1aa';
      ctx.fillText(`bar ${Math.round(b / 4) + 1}`, x + 4, 16);
    } else if (!isBar && isBeat && visibleBeats <= 16) {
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

  // Master Tempo Curve Strip
  if (vm.compiled) {
    const steps = Math.min(160, Math.max(32, Math.floor(width / 8)));
    let minBpm = Infinity;
    let maxBpm = -Infinity;
    const samples: { x: number; bpm: number }[] = [];
    for (let i = 0; i <= steps; i++) {
      const x = (i / steps) * width;
      const beat = xToBeat(x, viewStartBeat, pxPerBeat);
      const bpm = evalMixBpmAtBeat(vm.compiled, beat, vm.fallbackBpm);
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

export function drawHeaderPlayheadPass(
  ctx: CanvasRenderingContext2D,
  cacheEl: HTMLCanvasElement | null,
  vm: {
    width: number;
    dpr: number;
    viewStartBeat: number;
    visibleBeats: number;
    cursorBeat: number;
  },
) {
  const pxW = Math.round(vm.width * vm.dpr);
  const pxH = Math.round(HEADER_H * vm.dpr);
  ctx.save();
  if (cacheEl && cacheEl.width === pxW && cacheEl.height === pxH) {
    ctx.drawImage(cacheEl, 0, 0);
  } else {
    ctx.clearRect(0, 0, pxW, pxH);
  }
  ctx.scale(vm.dpr, vm.dpr);

  const pxPerBeat = vm.width / vm.visibleBeats;
  const px = beatToX(vm.cursorBeat, vm.viewStartBeat, pxPerBeat);
  if (px >= -6 && px <= vm.width + 6) {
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
