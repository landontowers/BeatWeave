/** Shared time, BPM, and bar-length formatting helpers. */
export const BEATS_PER_BAR = 4;

export function clock(sec: number): string {
  const s = Math.max(0, Math.round(sec));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, '0');
  return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
}

export function bpmLabel(v: number | null): string {
  if (v === null) return '—';
  return Number.isInteger(v) ? String(v) : v.toFixed(2).replace(/0$/, '');
}

export function barsLabel(beats: number): string {
  const b = Math.abs(beats) / BEATS_PER_BAR;
  if (b === 0) return 'cut';
  const n = `${Number.isInteger(b) ? b : b.toFixed(1)} bar${b === 1 ? '' : 's'}`;
  return beats < 0 ? `${n} gap` : n;
}

/** `16 bars`, `1 bar`, `4.5 bars`. */
export function fmtBars(beats: number): string {
  const bars = Math.round((beats / BEATS_PER_BAR) * 100) / 100;
  return `${bars} ${bars === 1 ? 'bar' : 'bars'}`;
}

export function formatDuration(sec: number | null): string {
  if (sec === null || !Number.isFinite(sec) || sec <= 0) return '--:--';
  return clock(sec);
}
