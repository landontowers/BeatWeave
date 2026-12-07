// The setlist screen's library list: its columns, how they sort, and how wide the panel may be.

import type { LibraryEntry } from '../ipc/types';

export type LibrarySortKey = 'title' | 'artist' | 'bpm' | 'key' | 'time' | 'lufs';
export type LibrarySort = { by: LibrarySortKey; dir: 1 | -1 } | null;

export const LIBRARY_WIDTH = { min: 240, max: 720, default: 320 } as const;
/** The setlist beside the library keeps at least this much room. */
export const SETLIST_MIN_WIDTH = 420;

/** The panel width to use: within its own limits, and never squeezing the setlist below its minimum. */
export function clampLibraryWidth(width: number, viewWidth: number): number {
  const max = Math.max(LIBRARY_WIDTH.min, Math.min(LIBRARY_WIDTH.max, viewWidth - SETLIST_MIN_WIDTH));
  if (!Number.isFinite(width)) return Math.min(LIBRARY_WIDTH.default, max);
  return Math.round(Math.min(max, Math.max(LIBRARY_WIDTH.min, width)));
}

/**
 * A Camelot key ("8A", "12B") as a number that sorts round the wheel: 1A, 1B, 2A, 2B … 12B.
 * Anything else sorts after every Camelot key.
 */
export function camelotRank(key: string | null): number {
  const m = /^\s*(1[0-2]|[1-9])\s*([AaBb])\s*$/.exec(key ?? '');
  if (!m) return Number.POSITIVE_INFINITY;
  return Number(m[1]) * 2 + (m[2].toUpperCase() === 'B' ? 1 : 0);
}

function value(t: LibraryEntry, by: LibrarySortKey): number | string | null {
  switch (by) {
    case 'title':
      return t.title.toLowerCase();
    case 'artist':
      return (t.artist ?? '').toLowerCase() || null;
    case 'bpm':
      return t.bpm;
    case 'key': {
      const r = camelotRank(t.key);
      return Number.isFinite(r) ? r : t.key ? t.key.toLowerCase() : null;
    }
    case 'time':
      return t.duration_sec;
    case 'lufs':
      return t.integrated_lufs;
  }
}

/**
 * Sorts by one column, either way. Songs with nothing in that column go last whichever way it
 * runs, and ties fall back to artist then title, so the order is stable.
 */
export function sortLibrary(tracks: LibraryEntry[], sort: NonNullable<LibrarySort>): LibraryEntry[] {
  const tie = (a: LibraryEntry, b: LibraryEntry) =>
    `${a.artist ?? ''} ${a.title}`.localeCompare(`${b.artist ?? ''} ${b.title}`);
  return [...tracks].sort((a, b) => {
    const va = value(a, sort.by);
    const vb = value(b, sort.by);
    if (va === null || vb === null) return va === vb ? tie(a, b) : va === null ? 1 : -1;
    // Keys the Camelot wheel can't place go after those it can, either way.
    if (typeof va !== typeof vb) return typeof va === 'number' ? -1 : 1;
    const c = typeof va === 'number' ? va - (vb as number) : va.localeCompare(vb as string);
    return c !== 0 ? c * sort.dir : tie(a, b);
  });
}

/** Clicking a column header: sort up, then down, then back to the list's own order. */
export function nextSort(current: LibrarySort, by: LibrarySortKey): LibrarySort {
  if (!current || current.by !== by) return { by, dir: 1 };
  return current.dir === 1 ? { by, dir: -1 } : null;
}

/** Whether a song matches the search box: title, artist, key or tempo. */
export function matchesSearch(t: LibraryEntry, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const hay = `${t.title} ${t.artist ?? ''} ${t.key ?? ''} ${t.bpm ? Math.round(t.bpm) : ''}`.toLowerCase();
  return q.split(/\s+/).every((word) => hay.includes(word));
}
