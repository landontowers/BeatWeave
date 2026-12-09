import type { AutomationTrack, CompiledMix, ParamTarget } from '../ipc/types';

/** What keyshift points snap to, in semitones: whole, half, or free (`0`, to the cent). */
export type KeyshiftSnap = 1 | 0.5 | 0;
/** How pitch moves between keyshift points: slides there, or holds and jumps at the point. */
export type KeyshiftMotion = 'glide' | 'jump';

export const KEYSHIFT_MAX = 12;

export const KEYSHIFT_SNAPS: { value: KeyshiftSnap; label: string; title: string }[] = [
  { value: 1, label: 'Semitone', title: 'Points land on whole semitones' },
  { value: 0.5, label: '½ step', title: 'Points land on half semitones' },
  { value: 0, label: 'Fine', title: 'Points land anywhere, to the cent' },
];

/** Shift amounts offered as buttons. */
export const KEYSHIFT_PRESETS = [-12, -7, -5, -2, -1, 1, 2, 5, 7, 12];

// The snap the Keyshift lane draws with. A plain value, so the lane's value mapping (used by
// drawing and dragging alike) reads it without depending on a Svelte store.
let currentSnap: KeyshiftSnap = 1;

export function setKeyshiftSnap(snap: KeyshiftSnap): void {
  currentSnap = snap;
}

export function keyshiftSnap(): KeyshiftSnap {
  return currentSnap;
}

/** `st` on the snap grid (to the cent when free), within ±12 semitones. */
export function snapSemitones(st: number, snap: KeyshiftSnap = currentSnap): number {
  const clamped = Math.min(KEYSHIFT_MAX, Math.max(-KEYSHIFT_MAX, st));
  const step = snap > 0 ? snap : 0.01;
  const snapped = Math.round(clamped / step) * step;
  return Number(snapped.toFixed(2)) + 0; // `+ 0` turns -0 into 0
}

/** `+2 st`, `-1.5 st`, `+0.37 st`, `0 st`. */
export function formatSemitones(st: number): string {
  const v = Number(st.toFixed(2)) + 0;
  if (v === 0) return '0 st';
  return `${v > 0 ? '+' : ''}${v} st`;
}

/** Whether `target` is the keyshift of `deck`. */
export function isKeyshift(target: ParamTarget, deck?: string): boolean {
  return (
    typeof target === 'object' &&
    'DeckInsertFx' in target &&
    target.DeckInsertFx.fx_id === 'pitch' &&
    target.DeckInsertFx.param === 'shift' &&
    (deck === undefined || target.DeckInsertFx.deck === deck)
  );
}

/** Each song's keyshift points, with whether each joins the next and how. */
function songSegments(mix: CompiledMix): Map<number, { key: string; curves: string[] }> {
  const out = new Map<number, { key: string; curves: string[] }>();
  for (const track of mix.automations as AutomationTrack[]) {
    if (!isKeyshift(track.target)) continue;
    const kfs = track.keyframes;
    kfs.forEach((k, i) => {
      const song = k.origin?.song;
      if (song === null || song === undefined) return;
      const entry = out.get(song) ?? { key: '', curves: [] };
      entry.key += `${k.time.beat.toFixed(4)}:${k.value.toFixed(4)};`;
      const next = kfs[i + 1];
      if (next && next.origin?.song === song && (k.connect_next ?? true) && (next.connect_prev ?? true)) {
        entry.curves.push(JSON.stringify(k.curve));
      }
      out.set(song, entry);
    });
  }
  return out;
}

/** How the song's keyshift moves between its points, or `null` with no joined points. */
export function songKeyshiftMotion(mix: CompiledMix, songId: number): KeyshiftMotion | null {
  const curves = songSegments(mix).get(songId)?.curves ?? [];
  if (curves.length === 0) return null;
  return curves.every((c) => c === '"Step"') ? 'jump' : 'glide';
}

/**
 * Songs whose keyshift an edit changed (`before` → `after`) and that now glide somewhere: in
 * Jump mode these are switched to jumping, so drawn points follow the chosen motion.
 */
export function songsToJump(before: CompiledMix | undefined, after: CompiledMix): number[] {
  const was = before ? songSegments(before) : new Map();
  const out: number[] = [];
  for (const [song, now] of songSegments(after)) {
    if (was.get(song)?.key === now.key && JSON.stringify(was.get(song)?.curves) === JSON.stringify(now.curves)) continue;
    if (now.curves.some((c) => c !== '"Step"')) out.push(song);
  }
  return out;
}
