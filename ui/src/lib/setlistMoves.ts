// Setlist list edits as the UI works them out (the backend does the edit itself).

/** Joints as far as runs care: whether each holds a saved transition. */
interface JointKindOnly {
  kind: string;
}

/** The run around joint `j`: the songs chained to it by saved transitions, as entry indices. */
export function runAround(joints: JointKindOnly[], j: number): [number, number] {
  const saved = (k: number) => joints[k]?.kind === 'saved';
  let first = j;
  while (first > 0 && saved(first - 1)) first--;
  let last = j + 1;
  while (last < joints.length && saved(last)) last++;
  return [first, last];
}

/** Where songs `first..=last` (indices) dropped at gap `gap` (0 = before the first song) go:
 * the uid to put them before (null = the end), or undefined when they would not move. */
export function moveTarget(
  uids: number[],
  first: number,
  last: number,
  gap: number,
): number | null | undefined {
  if (gap >= first && gap <= last + 1) return undefined;
  return gap < uids.length ? uids[gap] : null;
}

// ---- Live: where the playhead leaves each song and transition (mirrors mix_set::live)

/** What starts this close to the playhead counts as started. */
export const STARTED_GUARD_BEATS = 2;

/** The lock margin in beats: the longer of 16 beats and 8 seconds. */
export function lockBeats(bpm: number): number {
  return Math.max(16, (8 * Math.max(bpm, 1)) / 60);
}

/**
 * - `played`: over.
 * - `playing`: started; it stays as it is.
 * - `armed`: starts within the lock margin. A song stays where it is; a transition may still be
 *   switched.
 * - `future`: free to edit.
 */
export type LiveZone = 'played' | 'playing' | 'armed' | 'future';

interface Span {
  start_beat: number;
  duration_beats: number;
}

interface JointSpan {
  at_beat: number;
  transition: { length: number };
}

export interface LiveZones {
  songs: LiveZone[];
  joints: LiveZone[];
  /** The song heard now (the later one during a transition), if any. */
  current: number | null;
}

export function liveZones(songs: Span[], joints: JointSpan[], playhead: number, bpm: number): LiveZones {
  const started = playhead + STARTED_GUARD_BEATS;
  const locked = playhead + lockBeats(bpm);
  const zone = (start: number, end: number): LiveZone => {
    if (end <= playhead) return 'played';
    if (start <= started) return 'playing';
    if (start < locked) return 'armed';
    return 'future';
  };
  const songZones = songs.map((s) => zone(s.start_beat, s.start_beat + s.duration_beats));
  let current: number | null = null;
  songs.forEach((s, i) => {
    if (s.start_beat <= playhead && playhead < s.start_beat + s.duration_beats) current = i;
  });
  return {
    songs: songZones,
    joints: joints.map((j) => zone(j.at_beat, j.at_beat + j.transition.length)),
    current,
  };
}
