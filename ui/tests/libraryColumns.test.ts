import assert from 'node:assert/strict';
import test from 'node:test';

import type { LibraryEntry } from '../src/ipc/types';
import {
  LIBRARY_WIDTH,
  camelotRank,
  clampLibraryWidth,
  matchesSearch,
  nextSort,
  sortLibrary,
} from '../src/lib/libraryColumns.ts';

function song(title: string, extra: Partial<LibraryEntry> = {}): LibraryEntry {
  return {
    path: `/m/${title}.flac`,
    title,
    artist: null,
    duration_sec: null,
    bpm: null,
    first_downbeat_sec: null,
    key: null,
    integrated_lufs: null,
    status: 'Ready',
    error: null,
    added_at_ms: 0,
    ...extra,
  } as LibraryEntry;
}

const titles = (list: LibraryEntry[]) => list.map((t) => t.title);

test('the library keeps between its limits and leaves the setlist room', () => {
  assert.equal(clampLibraryWidth(100, 1600), LIBRARY_WIDTH.min);
  assert.equal(clampLibraryWidth(5000, 1600), LIBRARY_WIDTH.max);
  assert.equal(clampLibraryWidth(500, 1600), 500);
  assert.equal(clampLibraryWidth(600, 900), 480, 'a narrow window leaves the setlist 420 px');
  assert.equal(clampLibraryWidth(600, 500), LIBRARY_WIDTH.min, 'never below the minimum');
  assert.equal(clampLibraryWidth(Number.NaN, 1600), LIBRARY_WIDTH.default);
});

test('Camelot keys sort round the wheel, A before B', () => {
  assert.ok(camelotRank('1A') < camelotRank('1B'));
  assert.ok(camelotRank('1B') < camelotRank('2A'));
  assert.ok(camelotRank('9B') < camelotRank('10A'));
  assert.equal(camelotRank('C minor'), Number.POSITIVE_INFINITY);
  assert.equal(camelotRank(null), Number.POSITIVE_INFINITY);
});

test('sorting by a column, either way, puts songs without a value last', () => {
  const list = [
    song('a', { bpm: 128 }),
    song('b'),
    song('c', { bpm: 122.5 }),
    song('d', { bpm: 140 }),
  ];
  assert.deepEqual(titles(sortLibrary(list, { by: 'bpm', dir: 1 })), ['c', 'a', 'd', 'b']);
  assert.deepEqual(titles(sortLibrary(list, { by: 'bpm', dir: -1 })), ['d', 'a', 'c', 'b']);
  assert.deepEqual(titles(list), ['a', 'b', 'c', 'd'], 'the input is not changed');

  const keys = [song('x', { key: '10A' }), song('y', { key: 'weird' }), song('z', { key: '2B' })];
  assert.deepEqual(titles(sortLibrary(keys, { by: 'key', dir: 1 })), ['z', 'x', 'y']);
  assert.deepEqual(titles(sortLibrary(keys, { by: 'key', dir: -1 })), ['x', 'z', 'y']);
});

test('ties keep artist then title order', () => {
  const list = [
    song('b', { artist: 'Zed', bpm: 128 }),
    song('a', { artist: 'Zed', bpm: 128 }),
    song('c', { artist: 'Abe', bpm: 128 }),
  ];
  assert.deepEqual(titles(sortLibrary(list, { by: 'bpm', dir: -1 })), ['c', 'a', 'b']);
});

test('a header click sorts up, then down, then back to the list order', () => {
  const up = nextSort(null, 'bpm');
  assert.deepEqual(up, { by: 'bpm', dir: 1 });
  const down = nextSort(up, 'bpm');
  assert.deepEqual(down, { by: 'bpm', dir: -1 });
  assert.equal(nextSort(down, 'bpm'), null);
  assert.deepEqual(nextSort(down, 'key'), { by: 'key', dir: 1 });
});

test('search matches title, artist, key and tempo, every word', () => {
  const t = song('Hold Me Down', { artist: 'Halsey', key: '8A', bpm: 127.9 });
  assert.ok(matchesSearch(t, ''));
  assert.ok(matchesSearch(t, 'hold halsey'));
  assert.ok(matchesSearch(t, '8a'));
  assert.ok(matchesSearch(t, '128'));
  assert.ok(!matchesSearch(t, 'hold 140'));
});
