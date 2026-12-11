<script lang="ts">
  import { tutorial } from '../tutorials/tutorial.ts';
  import { open, save } from '@tauri-apps/plugin-dialog';
  import type { ExportFormat, LibraryEntry, SetlistJoint, SetlistSong } from '../ipc/types';
  import { projectStore } from '../stores/project.svelte';
  import { runAround, type LiveZone } from '../lib/setlistMoves';
  import {
    CHAIN_FILTER,
    MIX_FILTER,
    SETLIST_BUNDLE_FILTER,
    SETLIST_FILTER,
    SETLIST_OR_CHAIN_FILTER,
  } from '../lib/dialogFilters';
  import { barsLabel as bars, bpmLabel as bpm, clock } from '../lib/format';
  import { parseNumberField } from '../lib/numberField';
  import { modKey, revealLabel } from '../lib/platform';
  import { setlistStore } from '../stores/setlist.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { libraryStore } from '../stores/library.svelte';
  import { folderPath } from '../lib/libraryOrg';
  import {
    LIBRARY_WIDTH,
    clampLibraryWidth,
    matchesSearch,
    nextSort,
    sortLibrary,
    type LibrarySort,
    type LibrarySortKey,
  } from '../lib/libraryColumns';
  import LibraryTree from './LibraryTree.svelte';
  import NowPlaying from './NowPlaying.svelte';

  const TRACK_MIME = 'application/x-djmix-track-path';
  const RANGE_MIME = 'application/x-djmix-set-range';

  const view = $derived(setlistStore.setlist);
  const songs = $derived(view?.songs ?? []);
  const joints = $derived(view?.joints ?? []);
  const savedCount = $derived(joints.filter((j) => j.kind === 'saved').length);

  // ---- Live: the set playing while it is edited

  const zones = $derived(setlistStore.zones);
  const live = $derived(zones !== null);
  const playing = $derived(live && transportStore.isPlaying);
  /** Songs before this gap have started or come next: nothing goes in before them. */
  const firstFreeGap = $derived(zones ? zones.songs.filter((z) => z !== 'future').length : 0);
  const current = $derived(zones?.current ?? null);
  const nextJoint = $derived.by(() => {
    if (!zones) return null;
    const j = zones.joints.findIndex((z) => z === 'armed' || z === 'future');
    return j >= 0 ? j : null;
  });

  $effect(() => {
    for (const s of songs) setlistStore.requestArt(s);
  });

  function initials(s: SetlistSong): string {
    const words = s.title.replace(/[^\p{L}\p{N} ]/gu, ' ').trim().split(/\s+/);
    return words.slice(0, 2).map((w) => w[0]?.toUpperCase() ?? '').join('') || '♪';
  }

  function songZone(i: number): LiveZone {
    return zones?.songs[i] ?? 'future';
  }

  function jointZone(i: number): LiveZone {
    return zones?.joints[i] ?? 'future';
  }

  function lockedWhy(z: LiveZone): string {
    if (z === 'armed') return 'Up next: too soon to change';
    return z === 'played' ? 'Already played' : 'Playing now';
  }

  function lockedShort(z: LiveZone): string {
    return z === 'armed' ? 'Up next' : z === 'played' ? 'Played' : 'Playing';
  }

  const renderedCount = $derived(setlistStore.setlist?.songs.filter((s) => s.rendered).length ?? 0);
  const chain = $derived(setlistStore.setlist?.chain ?? null);

  function chainSetAt(songIndex: number) {
    return chain?.sets.find((s) => s.song_start === songIndex) ?? null;
  }

  function chainBoundaryAt(jointIndex: number): string | null {
    if (!chain) return null;
    const idx = chain.sets.findIndex((s) => s.boundary_joint === jointIndex);
    if (idx < 0 || idx + 1 >= chain.sets.length) return null;
    return `${chain.sets[idx].name} → ${chain.sets[idx + 1].name}`;
  }

  // ---- Export

  let exportOpen = $state(false);
  let exportName = $state('');
  let exportCue = $state(true);
  let exportFormat = $state<ExportFormat>('flac');
  const exporting = $derived(setlistStore.exportProgress !== null);
  let bundleOpen = $state(false);
  let bundleIncludeSongs = $state(false);
  let bundleIncludeStems = $state(false);
  let fileMenuOpen = $state(false);

  /** The songs to export (setlist indexes, inclusive): the whole set unless narrowed. */
  let exportFirst = $state(0);
  let exportLast = $state(0);
  /** Whether the name is still the one suggested for the songs picked (so it follows them). */
  let exportNameSuggested = $state(true);

  /** The name suggested for songs `first` to `last` of the set. */
  function exportNameFor(first: number, last: number): string {
    const v = setlistStore.setlist;
    if (!v) return '';
    if (first === 0 && last === v.songs.length - 1) return v.name;
    if (first === last) return `${v.name} - ${v.songs[first]?.title ?? `song ${first + 1}`}`;
    return `${v.name} - songs ${first + 1}-${last + 1}`;
  }

  function openExport() {
    const n = setlistStore.setlist?.songs.length ?? 0;
    exportFirst = 0;
    exportLast = Math.max(0, n - 1);
    exportName = exportNameFor(exportFirst, exportLast);
    exportNameSuggested = true;
    setlistStore.exported = null;
    bundleOpen = false;
    exportOpen = true;
  }

  /** Picks the first or last song to export, keeping the range in order. */
  function pickExportSong(which: 'first' | 'last', index: number) {
    if (which === 'first') {
      exportFirst = index;
      if (exportLast < index) exportLast = index;
    } else {
      exportLast = index;
      if (exportFirst > index) exportFirst = index;
    }
    if (exportNameSuggested) exportName = exportNameFor(exportFirst, exportLast);
  }

  const exportWhole = $derived(exportFirst === 0 && exportLast === (setlistStore.setlist?.songs.length ?? 1) - 1);

  function startExport() {
    void setlistStore.exportSet(
      exportName.trim() || (setlistStore.setlist?.name ?? 'setlist'),
      exportCue,
      exportFormat,
      exportWhole ? null : { first: exportFirst, last: exportLast },
    );
  }

  function openBundlePanel() {
    setlistStore.bundleExported = null;
    exportOpen = false;
    bundleOpen = true;
  }

  async function startBundle() {
    const base = (setlistStore.setlist?.name ?? 'setlist').replace(/[\\/:"*?<>|]+/g, '_').trim() || 'setlist';
    const dest = await save({ filters: [SETLIST_BUNDLE_FILTER], defaultPath: `${base}.djmix.zip` });
    if (typeof dest !== 'string') return;
    const destPath = /\.zip$/i.test(dest) ? dest : `${dest}.djmix.zip`;
    await setlistStore.exportBundle(destPath, bundleIncludeSongs, bundleIncludeStems);
  }

  async function importBundle() {
    const bundlePath = await open({
      multiple: false,
      filters: [SETLIST_BUNDLE_FILTER],
      title: 'Open setlist bundle (.djmix.zip)',
    });
    if (typeof bundlePath !== 'string') return;
    const destDir = await open({
      directory: true,
      multiple: false,
      title: 'Choose folder to unpack setlist and audio into',
    });
    if (typeof destDir !== 'string') return;
    await setlistStore.importBundle(bundlePath, destDir);
  }

  // ---- Header

  let nameDraft = $state('');
  let tempoDraft = $state('');
  let editingName = $state(false);
  let editingTempo = $state(false);
  $effect(() => {
    if (!editingName) nameDraft = view?.name ?? '';
    if (!editingTempo) tempoDraft = view?.master_bpm != null ? bpm(view.master_bpm) : '';
  });

  function commitName() {
    editingName = false;
    const name = nameDraft.trim();
    if (view && name && name !== view.name) void setlistStore.edit({ kind: 'rename', name });
    else nameDraft = view?.name ?? '';
  }

  function commitTempo() {
    editingTempo = false;
    if (!view) return;
    const raw = tempoDraft.trim();
    const value = parseNumberField(raw);
    if (raw !== '' && (value === null || value < 40 || value > 240)) {
      tempoDraft = view.master_bpm != null ? bpm(view.master_bpm) : '';
      return;
    }
    if (value !== view.master_bpm) void setlistStore.edit({ kind: 'set_master_bpm', bpm: value });
  }

  // ---- A song's tempo in this setlist

  let bpmEditing = $state<number | null>(null);
  let bpmInitialDraft = $state('');
  let bpmDraft = $state('');

  function startSongBpm(song: { uid: number; body_bpm: number | null; bpm: number | null }) {
    bpmInitialDraft = bpm(song.body_bpm ?? song.bpm).replace('—', '');
    bpmDraft = bpmInitialDraft;
    bpmEditing = song.uid;
  }

  /** Sets the tempo the song plays at here; empty plays it at the set's tempo, else its own. */
  function commitSongBpm(song: { uid: number; bpm_override: number | null }) {
    if (bpmEditing !== song.uid) return;
    bpmEditing = null;
    const raw = bpmDraft.trim();
    if (raw === bpmInitialDraft.trim()) return;
    const value = parseNumberField(raw);
    if (raw !== '' && (value === null || value < 40 || value > 240)) return;
    if (value === song.bpm_override) return;
    void setlistStore.edit({ kind: 'set_song_bpm', uid: song.uid, bpm: value }, 'Setting tempo');
  }

  function focusSelect(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  async function newSetlist() {
    const path = await save({ filters: [SETLIST_FILTER], defaultPath: 'setlist.set' });
    if (typeof path === 'string') await setlistStore.create(path.endsWith('.set') ? path : `${path}.set`);
  }

  async function importMix() {
    const mix = await open({ multiple: false, filters: [MIX_FILTER] });
    if (typeof mix !== 'string') return;
    const stem = mix.split(/[\\/]/).pop()?.replace(/\.mix$/i, '') ?? 'setlist';
    const path = await save({ filters: [SETLIST_FILTER], defaultPath: `${stem}.set` });
    if (typeof path === 'string') await setlistStore.importMix(mix, path.endsWith('.set') ? path : `${path}.set`);
  }

  async function openSetlist() {
    const path = await open({ multiple: false, filters: [SETLIST_OR_CHAIN_FILTER] });
    if (typeof path === 'string') await setlistStore.open(path);
  }

  async function newChain() {
    const picked = await open({
      multiple: true,
      filters: [SETLIST_FILTER],
      title: 'Select setlists (.set) to chain in order',
    });
    const setPaths = Array.isArray(picked) ? picked : typeof picked === 'string' ? [picked] : [];
    if (setPaths.length === 0) return;
    const dest = await save({ filters: [CHAIN_FILTER], defaultPath: 'set-chain.chain' });
    if (typeof dest !== 'string') return;
    const chainPath = /\.chain$/i.test(dest) ? dest : `${dest}.chain`;
    await setlistStore.createChain(chainPath, setPaths);
  }

  async function addSetsToChain() {
    if (!chain) return;
    const picked = await open({
      multiple: true,
      filters: [SETLIST_FILTER],
      title: 'Select setlist(s) to append to chain',
    });
    const setPaths = Array.isArray(picked) ? picked : typeof picked === 'string' ? [picked] : [];
    if (setPaths.length === 0) return;
    await setlistStore.editChain({ kind: 'insert', index: chain.sets.length, set_paths: setPaths });
  }

  // ---- Dragging songs, transitions and library songs into gaps

  /** The gap a drag would drop into (0 = before the first song). */
  let dropGap = $state<number | null>(null);
  let dragKind = $state<'library' | 'range' | null>(null);

  function startRange(e: DragEvent, first: number, last: number) {
    if (!e.dataTransfer) return;
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData(RANGE_MIME, JSON.stringify([first, last]));
    dragKind = 'range';
  }

  function startSongDrag(e: DragEvent, i: number) {
    if (songZone(i) !== 'future') {
      e.preventDefault();
      return;
    }
    startRange(e, i, i);
  }

  /** A transition drags with its two songs; with Alt, with its whole run of saved transitions. */
  function startJointDrag(e: DragEvent, j: number) {
    const [first, last] = e.altKey ? runAround(joints, j) : [j, j + 1];
    if (first < firstFreeGap) {
      e.preventDefault();
      return;
    }
    startRange(e, first, last);
  }

  function accepts(e: DragEvent): boolean {
    const types = e.dataTransfer?.types ?? [];
    return types.includes(RANGE_MIME) || types.includes(TRACK_MIME);
  }

  function overGap(e: DragEvent, gap: number) {
    if (!accepts(e) || gap < firstFreeGap) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = e.dataTransfer.types.includes(RANGE_MIME) ? 'move' : 'copy';
    if (!dragKind) dragKind = e.dataTransfer?.types.includes(RANGE_MIME) ? 'range' : 'library';
    dropGap = gap;
  }

  function overSong(e: DragEvent, i: number) {
    const el = e.currentTarget as HTMLElement;
    const r = el.getBoundingClientRect();
    overGap(e, e.clientY > r.top + r.height / 2 ? i + 1 : i);
  }

  function dropAt(e: DragEvent) {
    const gap = dropGap;
    endDrag();
    if (gap === null || !e.dataTransfer) return;
    e.preventDefault();
    const range = e.dataTransfer.getData(RANGE_MIME);
    if (range) {
      const [first, last] = JSON.parse(range) as [number, number];
      setlistStore.moveSongs(first, last, gap);
      return;
    }
    const path = e.dataTransfer.getData(TRACK_MIME);
    if (path) setlistStore.addSongs([path], gap);
  }

  function endDrag() {
    dropGap = null;
    dragKind = null;
  }

  // ---- Joints

  /** The joint whose actions row is open, keyed by identity rather than array index. */
  interface JointActionTarget {
    fromUid: number;
    toUid: number;
    transitionId: string;
  }
  let actionsFor = $state<JointActionTarget | null>(null);
  let renameDraft = $state('');
  let confirmDelete = $state(false);

  function isActionsOpen(j: SetlistJoint): boolean {
    return (
      actionsFor !== null &&
      j.kind === 'saved' &&
      actionsFor.fromUid === j.from_uid &&
      actionsFor.toUid === j.to_uid &&
      actionsFor.transitionId === j.transition.id
    );
  }

  $effect(() => {
    if (!actionsFor) return;
    const stillValid = joints.some(
      (j) =>
        j.kind === 'saved' &&
        j.from_uid === actionsFor!.fromUid &&
        j.to_uid === actionsFor!.toUid &&
        j.transition.id === actionsFor!.transitionId,
    );
    if (!stillValid) {
      actionsFor = null;
      confirmDelete = false;
    }
  });

  function jointValue(j: SetlistJoint): string {
    return j.choice === 'pinned' ? (j.pinned_id ?? 'resolve') : j.choice;
  }

  /** The picker's label for "play the pair's default"; the pill already names the transition. */
  function defaultLabel(j: SetlistJoint): string {
    return j.variants.length > 0 ? 'Default' : 'Default (auto)';
  }

  async function pickJoint(select: HTMLSelectElement, j: SetlistJoint, value: string) {
    const ok = await setlistStore.edit({ kind: 'set_joint', uid: j.from_uid, choice: value }, 'Switching transition');
    if (!ok) {
      const current = setlistStore.setlist?.joints.find((x) => x.from_uid === j.from_uid && x.to_uid === j.to_uid) ?? j;
      select.value = jointValue(current);
    }
  }

  function toggleActions(j: SetlistJoint) {
    if (j.kind !== 'saved') return;
    actionsFor = isActionsOpen(j)
      ? null
      : { fromUid: j.from_uid, toUid: j.to_uid, transitionId: j.transition.id };
    confirmDelete = false;
    renameDraft = j.transition.name;
  }

  function kindLabel(j: SetlistJoint): string {
    if (j.kind === 'saved') return 'Saved';
    if (j.kind === 'fallback') return 'Doesn’t fit · auto';
    return 'Auto';
  }

  // ---- Library

  let query = $state('');
  let treeOpen = $state(globalThis.localStorage?.getItem('djmix.setlistTreeOpen') !== 'false');
  const librarySelection = $derived(libraryStore.selection);
  // A column header's sort, kept between visits; none means the list's own order.
  const LIB_SORT_KEY = 'djmix.setlistLibrarySort';
  let librarySort = $state<LibrarySort>(savedLibrarySort());

  function savedLibrarySort(): LibrarySort {
    try {
      const v = JSON.parse(globalThis.localStorage?.getItem(LIB_SORT_KEY) ?? 'null');
      return v && typeof v.by === 'string' && (v.dir === 1 || v.dir === -1) ? v : null;
    } catch {
      return null;
    }
  }

  function sortBy(by: LibrarySortKey) {
    librarySort = nextSort(librarySort, by);
    globalThis.localStorage?.setItem(LIB_SORT_KEY, JSON.stringify(librarySort));
  }

  function sortMark(by: LibrarySortKey): string {
    return librarySort?.by === by ? (librarySort.dir === 1 ? ' ▲' : ' ▼') : '';
  }

  const libraryTracks = $derived.by(() => {
    const ready = libraryStore.snapshot.tracks
      .filter((t) => t.status === 'Ready')
      .filter((t) => matchesSearch(t, query));
    const shown = libraryStore.filter(ready);
    if (librarySort) return sortLibrary(shown, librarySort);
    // A crate keeps its own order; anything else lists by artist and title.
    return librarySelection.kind === 'crate'
      ? shown
      : shown.sort((a, b) => `${a.artist ?? ''} ${a.title}`.localeCompare(`${b.artist ?? ''} ${b.title}`));
  });

  // The library panel's width: dragged at its left edge, kept between visits.
  const LIB_WIDTH_KEY = 'djmix.setlistLibraryWidth';
  let libWidth = $state(
    clampLibraryWidth(
      Number(globalThis.localStorage?.getItem(LIB_WIDTH_KEY) ?? LIBRARY_WIDTH.default),
      globalThis.innerWidth ?? 1600,
    ),
  );
  let libResizing = $state(false);

  function setLibWidth(width: number) {
    libWidth = clampLibraryWidth(width, globalThis.innerWidth ?? 1600);
    globalThis.localStorage?.setItem(LIB_WIDTH_KEY, String(libWidth));
  }

  function startLibResize(e: PointerEvent) {
    if (e.button !== 0) return;
    e.preventDefault();
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    const x0 = e.clientX;
    const w0 = libWidth;
    libResizing = true;
    const move = (ev: PointerEvent) => {
      // The panel is on the right, so dragging left widens it.
      libWidth = clampLibraryWidth(w0 + (x0 - ev.clientX), globalThis.innerWidth ?? 1600);
    };
    const end = () => {
      libResizing = false;
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', end);
      handle.removeEventListener('pointercancel', end);
      setLibWidth(libWidth);
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', end);
    handle.addEventListener('pointercancel', end);
  }

  function libResizeKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 80 : 20;
    if (e.key === 'ArrowLeft') setLibWidth(libWidth + step);
    else if (e.key === 'ArrowRight') setLibWidth(libWidth - step);
    else if (e.key === 'Home') setLibWidth(LIBRARY_WIDTH.min);
    else if (e.key === 'End') setLibWidth(LIBRARY_WIDTH.max);
    else return;
    e.preventDefault();
  }

  function keepLibInWindow() {
    const fitted = clampLibraryWidth(libWidth, globalThis.innerWidth ?? 1600);
    if (fitted !== libWidth) libWidth = fitted;
  }

  function oneDecimal(v: number | null): string {
    if (v === null) return '–';
    return v.toFixed(1).replace(/\.0$/, '');
  }
  const selectionName = $derived.by(() => {
    const s = librarySelection;
    const lib = libraryStore.snapshot;
    if (s.kind === 'all') return 'All songs';
    if (s.kind === 'unfiled') return 'Not in a folder';
    if (s.kind === 'folder') return folderPath(lib.folders, s.id);
    return lib.crates.find((c) => c.id === s.id)?.name ?? '';
  });
  /** Where each song sits in the open setlist (1-based), by its content hash. */
  const setPositions = $derived.by(() => {
    const at = new Map<string, number[]>();
    songs.forEach((s, i) => at.set(s.hash, [...(at.get(s.hash) ?? []), i + 1]));
    return at;
  });

  function positionsOf(t: LibraryEntry): number[] {
    return t.content_hash ? (setPositions.get(t.content_hash) ?? []) : [];
  }

  function inSetText(at: number[]): string {
    if (at.length === 0) return '';
    const list = at.length === 1 ? `${at[0]}` : `${at.slice(0, -1).join(', ')} and ${at[at.length - 1]}`;
    return `Already in the set as song ${list}`;
  }

  function useTrack(t: LibraryEntry) {
    if (setlistStore.pickReplacement(t.path)) return;
    setlistStore.addSongs([t.path]);
  }

  function replacing(s: SetlistSong): boolean {
    return setlistStore.replacingUid === s.uid;
  }

  function songRowKeyDown(e: KeyboardEvent, i: number) {
    if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
    const t = e.target as HTMLElement | null;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT')) return;
    if (songZone(i) !== 'future') return;
    const nextIdx = e.key === 'ArrowUp' ? i - 1 : i + 1;
    if (nextIdx < firstFreeGap || nextIdx >= songs.length) return;
    e.preventDefault();
    e.stopPropagation();
    setlistStore.moveSongs(i, i, e.key === 'ArrowUp' ? i - 1 : i + 2);
  }

  /**
   * Keeps the setlist's scroll position for `path` while the view is away (editing a
   * transition or track, or the set view), and restores it when the view comes back. The list
   * may still be filling in on the first frames, so restoring retries until it is tall enough.
   */
  function keepScroll(node: HTMLElement, path: string) {
    let key = path;
    let frame = 0;
    const restore = () => {
      cancelAnimationFrame(frame);
      const target = setlistStore.setlistScroll.get(key) ?? 0;
      let tries = 0;
      const step = () => {
        node.scrollTop = target;
        if (Math.abs(node.scrollTop - target) > 1 && tries++ < 30) frame = requestAnimationFrame(step);
      };
      step();
    };
    const save = () => setlistStore.setlistScroll.set(key, node.scrollTop);
    node.addEventListener('scroll', save, { passive: true });
    restore();
    return {
      update(next: string) {
        if (next === key) return;
        save();
        key = next;
        restore();
      },
      destroy() {
        cancelAnimationFrame(frame);
        // Not saved here: a detached element reads as scrolled to the top. Every scroll was saved.
        node.removeEventListener('scroll', save);
      },
    };
  }
</script>

<svelte:window
  onresize={keepLibInWindow}
  onkeydown={(e) => {
    if (fileMenuOpen && e.key === 'Escape') fileMenuOpen = false;
  }}
/>

<div class="setlist-shell" class:resizing={libResizing}>
  <section class="main" aria-label="Setlist" use:keepScroll={view?.path ?? ""}>
    {#if !view}
      <div class="empty">
        <h2>Setlists</h2>
        <p>
          A setlist is the songs of a set in order. Between each pair sits a transition: one you
          saved to the library, or an automatic one. Saved transitions follow their songs into
          every setlist.
        </p>
        <div class="row">
          <button type="button" class="ui-btn primary" onclick={newSetlist} use:tutorial={'setlist.new'}>New setlist</button>
          <button type="button" class="ui-btn" onclick={openSetlist} use:tutorial={'setlist.open'}>Open setlist</button>
          <button type="button" class="ui-btn" title="String multiple independent .set files together with transitions between them" onclick={newChain}>Chain sets…</button>
          <button type="button" class="ui-btn" onclick={importMix} use:tutorial={'setlist.import'}>Import a v1 mix…</button>
          <button
            type="button"
            class="ui-btn"
            title="Import a portable .djmix.zip setlist bundle (songs, transitions, clips, and grids)"
            onclick={importBundle}>Import bundle…</button
          >
        </div>
        <p class="hint">
          Importing a v1 mix turns each overlap between two songs into a saved transition, ready
          to use in any setlist.
        </p>
        {#if setlistStore.error}
          <div class="strip danger" role="alert">{setlistStore.error}</div>
        {/if}
      </div>
    {:else}
      <header class="head">
        <div class="head-left">
          <input
            class="name-input"
            aria-label="Setlist name" use:tutorial={'setlist.name'}
            bind:value={nameDraft}
            onfocus={() => (editingName = true)}
            onblur={commitName}
            onkeydown={(e) => {
              if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) (e.currentTarget as HTMLInputElement).blur();
              if (e.key === 'Escape') {
                nameDraft = view?.name ?? '';
                editingName = false;
                (e.currentTarget as HTMLInputElement).blur();
              }
            }}
          />
          <div class="head-sub">
            <span class="meta tabular">
              {#if chain}{chain.sets.length} set{chain.sets.length === 1 ? '' : 's'} · {/if}{songs.length} song{songs.length === 1 ? '' : 's'} · {clock(view.total_sec)} ·
              {savedCount}/{joints.length} saved
            </span>
            {#if !chain}
              <label class="tempo" use:tutorial={'setlist.tempo'}>
                Tempo
                <input
                  class="ui-input tempo-input tabular"
                  placeholder="per song"
                  title="One tempo for the whole set. Leave empty to play each song at its own tempo."
                  bind:value={tempoDraft}
                  onfocus={() => (editingTempo = true)}
                  onblur={commitTempo}
                  onkeydown={(e) => {
                    if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) (e.currentTarget as HTMLInputElement).blur();
                    if (e.key === 'Escape') {
                      tempoDraft = view?.master_bpm != null ? bpm(view.master_bpm) : '';
                      editingTempo = false;
                      (e.currentTarget as HTMLInputElement).blur();
                    }
                  }}
                />
                BPM
              </label>
            {/if}
          </div>
        </div>
        <div class="head-right">
          <div class="btn-group">
            <button
              type="button"
              class="ui-btn icon-btn"
              aria-label="Undo"
              aria-disabled={!view.can_undo}
              title={`Undo (${modKey}Z)`} use:tutorial={'setlist.history'}
              onclick={() => void setlistStore.undo()}>↶</button
            >
            <button
              type="button"
              class="ui-btn icon-btn"
              aria-label="Redo"
              aria-disabled={!view.can_redo}
              title={`Redo (${modKey}Shift+Z)`} use:tutorial={'setlist.history'}
              onclick={() => void setlistStore.redo()}>↷</button
            >
          </div>
          <div class="menu-wrap">
            <button
              type="button"
              class="ui-btn"
              aria-haspopup="menu"
              aria-expanded={fileMenuOpen}
              onclick={() => (fileMenuOpen = !fileMenuOpen)}>File ▾</button
            >
            {#if fileMenuOpen}
              <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
              <div class="menu-backdrop" onclick={() => (fileMenuOpen = false)}></div>
              <div class="menu-pop" role="menu">
                <button type="button" role="menuitem" use:tutorial={'setlist.new'} onclick={() => { fileMenuOpen = false; void newSetlist(); }}>New setlist…</button>
                <button type="button" role="menuitem" use:tutorial={'setlist.open'} onclick={() => { fileMenuOpen = false; void openSetlist(); }}>Open setlist or chain…</button>
                <button type="button" role="menuitem" onclick={() => { fileMenuOpen = false; void newChain(); }}>Chain sets…</button>
                <div class="menu-sep" role="separator"></div>
                <button type="button" role="menuitem" use:tutorial={'setlist.import'} onclick={() => { fileMenuOpen = false; void importMix(); }}>Import v1 .mix…</button>
                <button type="button" role="menuitem" onclick={() => { fileMenuOpen = false; void importBundle(); }}>Import bundle…</button>
                {#if !chain}
                  <button
                    type="button"
                    role="menuitem"
                    disabled={Boolean(view.error)}
                    onclick={() => {
                      fileMenuOpen = false;
                      if (!view.error) openBundlePanel();
                    }}>Package bundle…</button
                  >
                {/if}
              </div>
            {/if}
          </div>
          <button
            type="button"
            class="ui-btn"
            aria-disabled={songs.length === 0 || Boolean(view.error)}
            title={`See the whole set in the timeline (${modKey}3)`} use:tutorial={'setlist.timeline'}
            onclick={() => {
              if (songs.length > 0 && !view.error) void setlistStore.openInTimeline();
            }}>Timeline</button
          >
          <button
            type="button"
            class="ui-btn"
            aria-disabled={songs.length === 0 || Boolean(view.error)}
            title="Render the set to a 24-bit FLAC file, with a CUE sheet and tracklist" use:tutorial={'setlist.export'}
            onclick={() => {
              if (songs.length > 0 && !view.error) openExport();
            }}>Export…</button
          >
          {#if live}
            <button type="button" class="ui-btn" title="Stop the set" use:tutorial={'setlist.stop'} onclick={() => void setlistStore.stop()}>Stop</button>
          {/if}
          <button
            type="button"
            class="ui-btn primary play" use:tutorial={'setlist.play'}
            aria-disabled={songs.length === 0 || Boolean(view.error)}
            title={playing
              ? 'Pause (Space)'
              : 'Play the set here (Space). Keep editing while it plays: what is playing or up next stays put.'}
            onclick={() => {
              if (songs.length === 0 || view.error) return;
              void (playing ? setlistStore.pause() : setlistStore.playOrResume());
            }}>{playing ? '❚❚ Pause' : live ? '▶ Resume' : '▶ Play'}</button
          >
        </div>
      </header>
      <div class="column">

      {#if exportOpen || exporting || setlistStore.exported}
        <div class="strip export" role="region" aria-label="Export the set">
          {#if exporting}
            <div class="strip-head">
              <strong>Exporting “{exportName.trim() || view.name}”…</strong>
              <span>
                <span class="tabular">{Math.floor((setlistStore.exportProgress ?? 0) * 100)}%</span>
                <button type="button" class="link" onclick={() => void projectStore.cancelExport()}>Cancel</button>
              </span>
            </div>
            <div class="progress" aria-hidden="true">
              <div class="progress-fill" style:width={`${(setlistStore.exportProgress ?? 0) * 100}%`}></div>
            </div>
            <p class="muted">
              You can keep listening and editing meanwhile; changes made now won't be in this file.
            </p>
          {:else if setlistStore.exported}
            {@const done = setlistStore.exported}
            <div class="strip-head">
              <strong>Exported to {done.dir}</strong>
              <span>
                <button type="button" class="ui-btn small" onclick={() => void setlistStore.reveal(done.dir)}>
                  {revealLabel}
                </button>
                <button
                  type="button"
                  class="link"
                  onclick={() => {
                    setlistStore.exported = null;
                    exportOpen = false;
                  }}>Close</button
                >
              </span>
            </div>
            <ul>
              {#each done.files as f (f)}<li>{f}</li>{/each}
            </ul>
            {#if done.warnings.length > 0}
              <p class="muted">Rendered with {done.warnings.length} warning(s) — see the warnings below.</p>
            {/if}
          {:else}
            <div class="export-form">
              <label>
                Name
                <input
                  class="ui-input export-name"
                  bind:value={exportName}
                  oninput={() => (exportNameSuggested = false)}
                  onkeydown={(e) => {
                    if (e.key === 'Enter') startExport();
                    if (e.key === 'Escape') exportOpen = false;
                    e.stopPropagation();
                  }}
                />
              </label>
              <label>
                Songs
                <select
                  class="ui-input export-song"
                  aria-label="First song to export"
                  value={exportFirst}
                  onchange={(e) => pickExportSong('first', Number(e.currentTarget.value))}
                >
                  {#each view.songs as s, i (s.uid)}
                    <option value={i}>{i + 1}. {s.title}</option>
                  {/each}
                </select>
                to
                <select
                  class="ui-input export-song"
                  aria-label="Last song to export"
                  value={exportLast}
                  onchange={(e) => pickExportSong('last', Number(e.currentTarget.value))}
                >
                  {#each view.songs as s, i (s.uid)}
                    <option value={i}>{i + 1}. {s.title}</option>
                  {/each}
                </select>
              </label>
              <label>
                Format
                <select class="ui-input" bind:value={exportFormat}>
                  <option value="flac">FLAC (24-bit)</option>
                  <option value="mp3">MP3 (320 kbps)</option>
                </select>
              </label>
              <label class="check" use:tutorial={'setlist.export-cue'}>
                <input type="checkbox" bind:checked={exportCue} />
                CUE sheet and tracklist
              </label>
              <button type="button" class="ui-btn primary small" onclick={startExport}>Export</button>
              <button type="button" class="link" onclick={() => (exportOpen = false)}>Cancel</button>
            </div>
            <p class="muted">
              {#if !exportWhole}
                {exportFirst === exportLast ? 'That song' : 'Those songs and the transitions between them'}, on
                their own: the first from its start, the last to its end, with their track edits.
              {/if}
              The set as it plays now, as a 24-bit FLAC in <code>exports/{exportName.trim() || view.name}/</code> beside
              the setlist file. The tracklist times each song from where its transition starts. A long set takes a few
              minutes.
            </p>
          {/if}
        </div>
      {/if}

      {#if bundleOpen || setlistStore.bundleExported}
        <div class="strip export" role="region" aria-label="Package portable setlist bundle">
          {#if setlistStore.bundleExported}
            {@const done = setlistStore.bundleExported}
            <div class="strip-head">
              <strong>Bundle saved to {done.path}</strong>
              <span>
                <button type="button" class="ui-btn small" onclick={() => void setlistStore.reveal(done.path)}>
                  {revealLabel}
                </button>
                <button
                  type="button"
                  class="link"
                  onclick={() => {
                    setlistStore.bundleExported = null;
                    bundleOpen = false;
                  }}>Close</button
                >
              </span>
            </div>
            <p class="muted">
              Packaged {done.songs > 0 ? `${done.songs} song(s), ` : ''}{done.transitions} transition(s),
              {done.media} extra clip(s), {done.grids} beat grid(s){done.stems > 0 ? `, ${done.stems} stem set(s)` : ''}.
            </p>
          {:else}
            <div class="export-form">
              <label class="check">
                <input type="checkbox" bind:checked={bundleIncludeSongs} />
                Include song FLAC files
              </label>
              <label class="check">
                <input type="checkbox" bind:checked={bundleIncludeStems} />
                Include separated stems (if cached)
              </label>
              <button type="button" class="ui-btn primary small" onclick={() => void startBundle()}>Save bundle…</button>
              <button type="button" class="link" onclick={() => (bundleOpen = false)}>Cancel</button>
            </div>
            <p class="muted">
              Packs the setlist, saved transitions &amp; variants, extra clip audio, and beat-grid overrides into one
              portable <code>.djmix.zip</code> archive. Leave song FLACs unchecked if the other machine already has the
              original song files.
            </p>
          {/if}
        </div>
      {/if}

      {#if live && zones}
        <div class="strip live" role="status" use:tutorial={'setlist.live'}>
          <span class="live-item">
            <span class="dot" class:paused={!playing} aria-hidden="true"></span>
            <span class="tabular">{clock(transportStore.cursorSec)} / {clock(view.total_sec)}</span>
          </span>
          {#if current !== null}
            <button
              type="button"
              class="live-item link-like"
              title="Show it in the list"
              onclick={() => document.querySelector('.song.current')?.scrollIntoView({ behavior: 'smooth', block: 'nearest' })}
              >Now <strong>{songs[current]?.title}</strong></button
            >
          {/if}
          {#if nextJoint !== null && songs[nextJoint + 1]}
            <span
              class="live-item muted"
              title={jointZone(nextJoint) === 'armed'
                ? 'The next song is locked; its transition can still be switched until it starts'
                : undefined}
            >
              Next <strong>{songs[nextJoint + 1].title}</strong> in
              <span class="tabular">{clock(joints[nextJoint].at_sec - transportStore.cursorSec)}</span>
            </span>
          {/if}
        </div>
      {/if}

      {#if setlistStore.error || view.error}
        <div class="strip danger" role="alert">{setlistStore.error ?? view.error}</div>
      {/if}
      {#if setlistStore.replacingUid !== null}
        <div class="strip accent">
          Pick a song in the library to replace
          <strong>{songs.find((s) => s.uid === setlistStore.replacingUid)?.title}</strong>.
          <button type="button" class="link" onclick={() => (setlistStore.replacingUid = null)}>Cancel</button>
        </div>
      {/if}
      {#if setlistStore.notes.length > 0}
        <div class="strip notes">
          <div class="strip-head">
            <strong>{setlistStore.notesTitle}</strong>
            <button type="button" class="link" onclick={() => (setlistStore.notes = [])}>Dismiss</button>
          </div>
          <ul>
            {#each setlistStore.notes as note, n (n)}<li>{note}</li>{/each}
          </ul>
        </div>
      {/if}
      {#if renderedCount > 0}
        <div class="strip notes">
          <div class="strip-head">
            <strong>
              {renderedCount} song{renderedCount === 1 ? ' is a file' : 's are files'} made with Combine into file.
            </strong>
            <button
              type="button"
              class="ui-btn small"
              disabled={setlistStore.busy !== null || setlistStore.live}
              title={setlistStore.live ? 'Stop the set first' : ''}
              onclick={() => void setlistStore.foldRenders()} use:tutorial={'setlist.fold'}>Move into transitions</button
            >
          </div>
          <p class="muted">
            A rendered file is extra audio in a transition, not a song: as a song it splits one transition into several.
            This makes it a clip of the transition around it, which then plays as it does now. One step to undo.
          </p>
        </div>
      {/if}
      {#if chain}
        <div class="strip chain-strip" role="region" aria-label="Chained setlists">
          <div class="strip-head">
            <strong>Set Chain ({chain.sets.length} independent setlists)</strong>
            <button type="button" class="ui-btn small" onclick={() => void addSetsToChain()}>+ Add set…</button>
          </div>
          <div class="chain-sets">
            {#each chain.sets as cs, idx (cs.uid)}
              <div class="chain-set-pill">
                <span class="tabular">{idx + 1}.</span>
                <strong>{cs.name}</strong>
                <span class="muted tabular">({cs.song_count} song{cs.song_count === 1 ? '' : 's'})</span>
                <button
                  type="button"
                  class="ctl"
                  title="Open this setlist alone to edit its songs"
                  onclick={() => void setlistStore.open(cs.resolved_path)}>Open</button
                >
                <button
                  type="button"
                  class="ctl"
                  disabled={idx === 0}
                  title="Move earlier in chain"
                  onclick={() => void setlistStore.editChain({ kind: 'move', uid: cs.uid, to_index: idx - 1 })}>↑</button
                >
                <button
                  type="button"
                  class="ctl"
                  disabled={idx + 1 >= chain.sets.length}
                  title="Move later in chain"
                  onclick={() => void setlistStore.editChain({ kind: 'move', uid: cs.uid, to_index: idx + 1 })}>↓</button
                >
                {#if chain.sets.length > 1}
                  <button
                    type="button"
                    class="ctl"
                    title="Remove from chain (does not delete the .set file)"
                    onclick={() => void setlistStore.editChain({ kind: 'remove', uid: cs.uid })}>×</button
                  >
                {/if}
              </div>
            {/each}
          </div>
        </div>
      {/if}

      {#if view.warnings.length > 0}
        <details class="strip warn">
          <summary>{view.warnings.length} warning{view.warnings.length === 1 ? '' : 's'}</summary>
          <ul>
            {#each view.warnings as w, n (n)}<li>{w}</li>{/each}
          </ul>
        </details>
      {/if}

      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <ol class="list" ondragleave={(e) => {
        if (!(e.currentTarget as HTMLElement).contains(e.relatedTarget as Node)) dropGap = null;
      }}>
        {#each songs as song, i (song.uid)}
          {#if chainSetAt(i)}
            {@const cs = chainSetAt(i)!}
            <li class="chain-set-divider">
              <span>{cs.name}</span>
              <span class="muted">{cs.path}</span>
            </li>
          {/if}
          <!-- svelte-ignore a11y_no_noninteractive_element_interactions, a11y_no_noninteractive_tabindex -->
          <li
            class="song"
            tabindex={songZone(i) === 'future' ? 0 : undefined}
            use:tutorial={songZone(i) === 'future' ? 'setlist.song' : 'setlist.song-locked'}
            class:missing={!song.found}
            class:replacing={replacing(song)}
            class:drop-above={dropGap === i}
            class:drop-below={dropGap === songs.length && i === songs.length - 1}
            class:z-played={songZone(i) === 'played'}
            class:z-playing={songZone(i) === 'playing'}
            class:z-armed={songZone(i) === 'armed'}
            class:current={current === i}
            draggable={!chain && songZone(i) === 'future'}
            ondragstart={(e) => startSongDrag(e, i)}
            ondragend={endDrag}
            ondragover={(e) => overSong(e, i)}
            ondrop={dropAt}
            onkeydown={(e) => songRowKeyDown(e, i)}
          >
            {#if current === i}
              <NowPlaying {songs} {joints} index={i} {playing} />
            {:else}
            <span class="idx tabular">{i + 1}</span>
            <button
              type="button"
              class="art"
              title="Play the set from this song" use:tutorial={'setlist.song-art'}
              aria-label={`Play from ${song.title}`}
              onclick={() => void setlistStore.playFrom(song.start_sec)}
            >
              {#if setlistStore.art[song.hash]}
                <img src={setlistStore.art[song.hash]} alt="" draggable="false" />
              {:else}
                <span class="art-blank" aria-hidden="true">{initials(song)}</span>
              {/if}
              <span class="art-play" aria-hidden="true">▶</span>
              {#if song.deck}<span class="art-deck" title={`Deck ${song.deck}`}>{song.deck}</span>{/if}
            </button>
            <div class="song-text">
              <div class="song-title" title={song.title}>{song.title}</div>
              <div class="song-line">
                <span class="song-artist">
                  {#if !song.found}
                    <span class="bad">Not in the library</span> · {song.file}
                  {:else if song.rendered}
                    <span class="bad" title="Made with Combine into file: see “Move into transitions” above">Rendered file</span>
                    · {song.file}
                  {:else}
                    {song.artist ?? song.file}
                  {/if}
                </span>
                <span class="song-meta tabular">
                  {#if songZone(i) !== 'future'}
                    <span class="lock" title={lockedWhy(songZone(i))}>{lockedShort(songZone(i))}</span> ·
                  {/if}
                  {#if bpmEditing === song.uid}
                    <input
                      class="bpm-input tabular" use:tutorial={'setlist.song-bpm'}
                      aria-label={`Tempo of ${song.title} in this setlist`}
                      placeholder={view.master_bpm != null ? bpm(view.master_bpm) : bpm(song.bpm)}
                      bind:value={bpmDraft}
                      use:focusSelect
                      onblur={() => commitSongBpm(song)}
                      onkeydown={(e) => {
                        if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
                        if (e.key === 'Escape') bpmEditing = null;
                      }}
                    />
                  {:else}
                    <button
                      type="button"
                      class="bpm-btn" use:tutorial={'setlist.song-bpm'}
                      title={`Its own tempo → the tempo it plays at. Click to set that tempo for this setlist${song.bpm_override !== null ? ' (set here; clear it to use ' + (view.master_bpm != null ? "the set's tempo" : 'its own') + ')' : ''}.`}
                      onclick={() => startSongBpm(song)}
                      >{bpm(song.bpm)}{#if song.body_bpm !== null && song.bpm !== null && Math.abs(song.body_bpm - song.bpm) > 0.005}<span
                          class="arrow">→{bpm(song.body_bpm)}</span
                        >{/if}</button
                    >
                  {/if}
                  · <span title="Starts at">{clock(song.start_sec)}</span>
                </span>
              </div>
            </div>
            {#if !chain}
              <span class="controls">
                <button
                  type="button"
                  class="ctl"
                  aria-label={`Edit the track of ${song.title}`}
                  aria-disabled={live || setlistStore.busy !== null || !song.found}
                  title={live
                    ? 'Stop the set to edit a track'
                    : 'Edit this song in the timeline, with the transitions either side (its effects are kept in this setlist)'}
                  onclick={() => {
                    if (!live && setlistStore.busy === null && song.found) void setlistStore.editTrack(song.uid);
                  }}>✎</button
                >
                <button
                  type="button"
                  class="ctl"
                  aria-pressed={replacing(song)}
                  aria-label={`Swap ${song.title} for another song`} use:tutorial={'setlist.song-swap'}
                  aria-disabled={songZone(i) !== 'future'}
                  title={songZone(i) !== 'future' ? lockedWhy(songZone(i)) : 'Swap for a song from the library'}
                  onclick={() => {
                    if (songZone(i) === 'future') setlistStore.replacingUid = replacing(song) ? null : song.uid;
                  }}>⇄</button
                >
                <button
                  type="button"
                  class="ctl"
                  aria-label={`Remove ${song.title}`} use:tutorial={'setlist.song-remove'}
                  aria-disabled={songZone(i) !== 'future'}
                  title={songZone(i) !== 'future'
                    ? lockedWhy(songZone(i))
                    : 'Remove from the setlist (its transitions stay in the library)'}
                  onclick={() => {
                    if (songZone(i) === 'future') void setlistStore.edit({ kind: 'remove', uid: song.uid }, 'Removing song');
                  }}>×</button
                >
              </span>
            {/if}
            {/if}
          </li>
          {#if joints[i]}
            {@const j = joints[i]}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <li
              class="joint {j.kind}" use:tutorial={'setlist.joint'}
              class:z-played={jointZone(i) === 'played'}
              class:z-playing={jointZone(i) === 'playing'}
              class:z-armed={jointZone(i) === 'armed'}
              draggable={!chain && i >= firstFreeGap}
              title="Drag to move this transition with its two songs; hold Alt to move its whole run of saved transitions"
              ondragstart={(e) => startJointDrag(e, i)}
              ondragend={endDrag}
              ondragover={(e) => overGap(e, i + 1)}
              ondrop={dropAt}
            >
              <div class="joint-pill">
                <span class="kind">{kindLabel(j)}</span>
                {#if j.kind === 'saved'}
                  <span class="jname" title={j.transition.name}>{j.transition.name}</span>
                {/if}
                <span class="num tabular">{bars(j.transition.length)}</span>
                {#if chainBoundaryAt(i)}
                  <span class="chain-boundary-tag" title="Set-to-set boundary transition">
                    Set boundary: {chainBoundaryAt(i)}
                  </span>
                {/if}
                {#if j.transition.clips > 0}
                  <span class="clips-tag" title="Extra audio played during this transition">
                    +{j.transition.clips} {j.transition.clips === 1 ? 'clip' : 'clips'}
                  </span>
                {/if}
                {#if jointZone(i) === 'armed'}
                  <span class="armed-tag" title="Up next: you can still switch it until it starts">Next</span>
                {/if}
                {#if setlistStore.setlist?.editing?.from_uid === j.from_uid && setlistStore.setlist?.editing?.to_uid === j.to_uid}
                  <span class="editing-tag" title="Open in the Transition view, with any unsaved changes: Edit goes back to it">In the editor</span>
                {/if}
                <select
                  class="ui-input variant"
                  aria-label="Transition for this pair" use:tutorial={'setlist.joint-pick'}
                  disabled={jointZone(i) === 'played' || jointZone(i) === 'playing'}
                  title={jointZone(i) === 'played' || jointZone(i) === 'playing'
                    ? lockedWhy(jointZone(i))
                    : 'Pick which transition plays here'}
                  value={jointValue(j)}
                  onchange={(e) => void pickJoint(e.currentTarget as HTMLSelectElement, j, (e.currentTarget as HTMLSelectElement).value)}
                >
                  <option value="resolve">{defaultLabel(j)}</option>
                  {#each j.variants as v (v.id)}
                    <option value={v.id}>{v.name}{v.is_default ? ' ★' : ''}</option>
                  {/each}
                  <option value="auto">Auto transition</option>
                </select>
                <button
                  type="button"
                  class="ui-btn small"
                  disabled={live || setlistStore.busy !== null}
                  title={live ? 'Stop the set to edit a transition' : 'Edit this transition in the timeline'} use:tutorial={'setlist.joint-edit'}
                  onclick={() => void setlistStore.editTransition(i)}
                >
                  Edit
                </button>
                <button
                  type="button"
                  class="ui-btn small icon"
                  aria-label="More transition actions" use:tutorial={'setlist.joint-more'}
                  aria-expanded={isActionsOpen(j)}
                  disabled={j.kind !== 'saved'}
                  title={j.kind === 'saved' ? 'Make default, rename or delete' : 'Save the transition first'}
                  onclick={() => toggleActions(j)}>⋯</button
                >
              </div>
            </li>
            {#if isActionsOpen(j)}
              <li class="joint-actions">
                <button
                  type="button"
                  class="ui-btn small"
                  disabled={j.transition.is_default} use:tutorial={'setlist.joint-default'}
                  onclick={() => void setlistStore.setDefault(j.transition.id)}
                  >{j.transition.is_default ? 'Pair default' : 'Make pair default'}</button
                >
                <input class="ui-input rename" aria-label="Transition name" use:tutorial={'setlist.joint-rename'} bind:value={renameDraft} />
                <button
                  type="button"
                  class="ui-btn small"
                  disabled={!renameDraft.trim() || renameDraft.trim() === j.transition.name} use:tutorial={'setlist.joint-rename'}
                  onclick={() => void setlistStore.rename(j.transition.id, renameDraft)}>Rename</button
                >
                {#if confirmDelete}
                  <span class="bad">Delete from the library, for every setlist?</span>
                  <button
                    type="button"
                    class="ui-btn small danger" use:tutorial={'setlist.joint-delete'}
                    onclick={() => {
                      actionsFor = null;
                      void setlistStore.deleteTransition(j.transition.id);
                    }}>Delete</button
                  >
                  <button type="button" class="ui-btn small" onclick={() => (confirmDelete = false)}>Keep</button>
                {:else}
                  <button type="button" class="ui-btn small" onclick={() => (confirmDelete = true)} use:tutorial={'setlist.joint-delete'}>Delete…</button>
                {/if}
              </li>
            {/if}
          {/if}
        {/each}
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <li
          class="end-zone"
          class:active={dropGap === songs.length && songs.length === 0}
          ondragover={(e) => overGap(e, songs.length)}
          ondrop={dropAt}
        >
          {songs.length === 0
            ? 'Drag songs here from the library, or double-click them.'
            : dragKind
              ? ''
              : 'Drag songs to reorder. Drag a transition to move it with its songs (Alt: its whole run).'}
        </li>
      </ol>
      </div>
    {/if}
  </section>

  <aside class="library" aria-label="Library" use:tutorial={'library.panel'} style:width={`${libWidth}px`}>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
    <div
      class="lib-resize"
      role="separator"
      aria-orientation="vertical"
      aria-label="Library width"
      aria-valuemin={LIBRARY_WIDTH.min}
      aria-valuemax={LIBRARY_WIDTH.max}
      aria-valuenow={libWidth}
      tabindex="0"
      title="Drag to resize · double-click to reset"
      use:tutorial={'library.resize'}
      onpointerdown={startLibResize}
      ondblclick={() => setLibWidth(LIBRARY_WIDTH.default)}
      onkeydown={libResizeKey}
    ></div>
    <div class="lib-head">
      <strong>Library</strong>
      <button
        type="button"
        class="link"
        aria-expanded={treeOpen} use:tutorial={'library.tree-toggle'}
        onclick={() => {
          treeOpen = !treeOpen;
          globalThis.localStorage?.setItem('djmix.setlistTreeOpen', String(treeOpen));
        }}>{treeOpen ? 'Hide folders' : 'Folders & crates'}</button
      >
    </div>
    <div class="lib-import">
      <button
        type="button"
        class="ui-btn primary"
        use:tutorial={'console.import-files'}
        title={`Import one or more FLAC files into ${libraryStore.importTarget}. Songs already in the library are not added twice`}
        onclick={() => void libraryStore.importFiles()}>+ Files</button
      >
      <button
        type="button"
        class="ui-btn"
        use:tutorial={'console.import-folder'}
        title={`Import every FLAC in a folder into ${libraryStore.importTarget}, as a library folder of the same name (its subfolders too)`}
        onclick={() => void libraryStore.importFolders()}>+ Folder</button
      >
    </div>
    {#if libraryStore.snapshot.analyzing || libraryStore.snapshot.pending > 0}
      {@const done = libraryStore.snapshot.ready + libraryStore.snapshot.failed}
      {@const pct = libraryStore.snapshot.total > 0 ? Math.round((done / libraryStore.snapshot.total) * 100) : 0}
      <div class="lib-progress" use:tutorial={'console.analysis-progress'}>
        <div class="lib-progress-head tabular">
          <span class="what">{libraryStore.snapshot.analyzing ? `Analyzing: ${libraryStore.snapshot.analyzing}` : 'Queued for analysis'}</span>
          <span>{libraryStore.snapshot.pending} left</span>
        </div>
        <div class="lib-progress-bar"><div class="lib-progress-fill" style:width={`${pct}%`}></div></div>
      </div>
    {/if}
    {#if treeOpen}
      <div class="lib-tree">
        <LibraryTree />
      </div>
    {/if}
    <div class="lib-head sub">
      <span class="where" title={selectionName}>
        {#if librarySelection.kind === 'crate'}<span class="muted">Crate ·</span>{/if}
        {selectionName}
      </span>
      <span class="meta tabular">{libraryTracks.length}</span>
    </div>
    <input class="ui-input search" placeholder="Search songs" aria-label="Search the library" use:tutorial={'library.search'} bind:value={query} />
    <div class="lib-cols" role="group" aria-label="Sort the library" use:tutorial={'library.columns'}>
      <span class="in-set-slot" aria-hidden="true">#</span>
      <button type="button" class="col-title" aria-pressed={librarySort?.by === 'title'} onclick={() => sortBy('title')}
        >Title{sortMark('title')}</button
      >
      <button type="button" class="col-artist" aria-pressed={librarySort?.by === 'artist'} onclick={() => sortBy('artist')}
        >Artist{sortMark('artist')}</button
      >
      <button type="button" class="col bpm" aria-pressed={librarySort?.by === 'bpm'} onclick={() => sortBy('bpm')}
        >BPM{sortMark('bpm')}</button
      >
      <button type="button" class="col key" aria-pressed={librarySort?.by === 'key'} onclick={() => sortBy('key')}
        >Key{sortMark('key')}</button
      >
      <button type="button" class="col time" aria-pressed={librarySort?.by === 'time'} onclick={() => sortBy('time')}
        >Time{sortMark('time')}</button
      >
      <button type="button" class="col lufs" aria-pressed={librarySort?.by === 'lufs'} onclick={() => sortBy('lufs')}
        >LUFS{sortMark('lufs')}</button
      >
    </div>
    <ul class="lib-list">
      {#each libraryTracks as t (t.path)}
        {@const at = positionsOf(t)}
        <li>
          <button
            type="button"
            class="lib-item" use:tutorial={'library.song'}
            class:used={at.length > 0}
            draggable="true"
            disabled={!view}
            title={setlistStore.replacingUid !== null
              ? 'Replace the song with this one'
              : at.length > 0
                ? `${inSetText(at)}. Double-click or drag to add it again`
                : 'Double-click or drag into the setlist'}
            ondragstart={(e) => {
              if (!e.dataTransfer) return;
              e.dataTransfer.effectAllowed = 'copy';
              e.dataTransfer.setData(TRACK_MIME, t.path);
            }}
            onclick={() => {
              if (setlistStore.replacingUid !== null) useTrack(t);
            }}
            ondblclick={() => {
              if (setlistStore.replacingUid === null) useTrack(t);
            }}
            onkeydown={(e) => {
              if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) {
                e.preventDefault();
                useTrack(t);
              }
            }}
          >
            <span class="in-set-slot">
              {#if at.length > 0}
                <span class="in-set tabular" aria-label={inSetText(at)}>{at[0]}{at.length > 1 ? '+' : ''}</span>
              {/if}
            </span>
            <span class="titles">
              <span class="title">{t.title}</span>
              <span class="sub">{t.artist ?? ''}</span>
            </span>
            <span class="col bpm tabular" title={t.bpm !== null ? `${bpm(t.bpm)} BPM` : 'Tempo not found'}
              >{oneDecimal(t.bpm)}</span
            >
            <span class="col key" class:none={!t.key} title={t.key ? `Key ${t.key} (Camelot)` : 'Key not found'}>{t.key ?? '–'}</span>
            <span class="col time tabular">{t.duration_sec !== null ? clock(t.duration_sec) : '–'}</span>
            <span class="col lufs tabular" title="Loudness, in LUFS"
              >{t.integrated_lufs !== null ? t.integrated_lufs.toFixed(1) : '–'}</span
            >
          </button>
          {#if libraryStore.selectedCrate}
            <button
              type="button"
              class="uncrate" use:tutorial={'library.uncrate'}
              title="Remove from this crate (it stays in the library)"
              aria-label={`Remove ${t.title} from this crate`}
              onclick={() => void libraryStore.removeFromCrate(libraryStore.selectedCrate!, [t.path])}>×</button
            >
          {/if}
        </li>
      {:else}
        <li class="lib-empty">
          {libraryStore.snapshot.total === 0
            ? 'The library is empty: import songs with + Files or + Folder above.'
            : query.trim()
              ? 'No songs match.'
              : librarySelection.kind === 'crate'
                ? 'This crate is empty: drag songs onto it in the list above.'
                : 'No songs here. Drag songs onto a folder to move them into it.'}
        </li>
      {/each}
    </ul>
  </aside>
</div>

{#if setlistStore.busy}
  <div class="busy" role="status">{setlistStore.busy}…</div>
{/if}

<style>
  .setlist-shell {
    flex: 1;
    min-height: 0;
    display: flex;
    overflow: hidden;
    background: var(--bg-canvas);
  }

  .main {
    flex: 1;
    min-width: 0;
    overflow-y: auto;
    padding: 14px 18px 40px;
  }

  .empty {
    max-width: 520px;
    margin: 60px auto;
    color: var(--text-secondary);
    line-height: 1.5;
  }

  .empty h2 {
    color: var(--text-primary);
    font-size: 16px;
    font-weight: 600;
    margin: 0 0 8px;
  }

  .empty .row {
    display: flex;
    gap: 8px;
    margin: 14px 0;
  }

  .hint {
    color: var(--text-muted);
    font-size: 11px;
  }

  /* Everything sits in one centred column. */
  .column {
    max-width: 750px;
    margin: 0 auto;
  }

  .head {
    max-width: 860px;
    margin: 0 auto 14px;
    padding-bottom: 12px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    flex-wrap: wrap;
  }

  .head-left {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 3px;
    min-width: 0;
  }

  .head-sub {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 8px;
    padding-left: 6px;
  }

  .head-right {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-wrap: wrap;
  }

  .btn-group {
    display: inline-flex;
    align-items: center;
    gap: 2px;
  }

  .icon-btn {
    padding: 4px 8px;
    font-size: 13px;
  }

  .menu-wrap {
    position: relative;
  }

  .menu-backdrop {
    position: fixed;
    inset: 0;
    z-index: 40;
  }

  .menu-pop {
    position: absolute;
    top: calc(100% + 4px);
    right: 0;
    z-index: 50;
    min-width: 196px;
    padding: 4px;
    display: flex;
    flex-direction: column;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    box-shadow: 0 12px 30px rgba(0, 0, 0, 0.45);
  }

  .menu-pop button {
    text-align: left;
    padding: 6px 10px;
    background: transparent;
    border: none;
    border-radius: 4px;
    color: var(--text-primary);
    font-size: 12px;
    cursor: pointer;
  }

  .menu-pop button:hover:not(:disabled) {
    background: var(--bg-control);
  }

  .menu-pop button:disabled {
    opacity: 0.45;
    cursor: default;
  }

  .menu-sep {
    height: 1px;
    margin: 4px 6px;
    background: var(--border-subtle);
  }

  .name-input {
    font-size: 16px;
    font-weight: 600;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 4px;
    padding: 2px 6px;
    text-align: left;
    min-width: 140px;
    max-width: 360px;
  }

  .name-input:hover,
  .name-input:focus {
    border-color: var(--border-strong);
    background: var(--bg-panel);
    outline: none;
  }

  .meta {
    color: var(--text-muted);
    font-size: 11px;
  }

  .tempo {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    color: var(--text-secondary);
    font-size: 11px;
    margin-left: 6px;
  }

  .tempo-input {
    width: 72px;
  }

  .spacer {
    flex: 1;
  }

  .sep {
    width: 0;
    height: 18px;
    border-left: 1px solid var(--border-subtle);
    margin: 0 2px;
  }

  .strip {
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    padding: 6px 10px;
    margin-bottom: 8px;
    font-size: 11px;
    line-height: 1.5;
    color: var(--text-secondary);
    background: var(--bg-panel);
  }

  .strip ul {
    margin: 4px 0 0;
    padding-left: 18px;
  }

  .strip.danger {
    border-color: var(--accent-danger);
    color: var(--accent-mute-fg);
  }

  .strip.accent {
    border-color: var(--accent-bright);
    color: var(--text-primary);
  }

  .strip.warn summary {
    cursor: pointer;
    color: var(--accent-loop);
  }

  .strip-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }

  .strip p.muted {
    margin: 4px 0 0;
    color: var(--text-muted, var(--text-secondary));
  }

  .strip.export {
    border-color: var(--accent-bright);
  }

  .export-form {
    display: flex;
    align-items: center;
    gap: 10px;
    flex-wrap: wrap;
  }

  .export-form label {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .export-name {
    width: 260px;
  }

  .export-song {
    max-width: 200px;
  }

  .progress {
    height: 6px;
    margin-top: 6px;
    border-radius: 3px;
    background: var(--border-subtle);
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    background: var(--accent-bright);
    transition: width 0.3s linear;
  }

  .link {
    background: none;
    border: none;
    color: var(--accent-bright);
    cursor: pointer;
    padding: 0 4px;
  }

  .list {
    list-style: none;
    margin: 0;
    padding: 0;
  }

  .song {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    cursor: grab;
    transition: background-color 0.12s ease, border-color 0.12s ease;
  }

  .song:hover {
    background: var(--bg-elevated);
    border-color: var(--border-strong);
  }

  .song.missing {
    border-color: var(--accent-danger);
  }

  .song.replacing {
    border-color: var(--accent-bright);
    box-shadow: 0 0 0 1px var(--accent-bright);
  }

  .song.drop-above::before,
  .song.drop-below::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    height: 2px;
    background: var(--accent-bright);
    border-radius: 1px;
  }

  .song.drop-above::before {
    top: -5px;
  }

  .song.drop-below::after {
    bottom: -5px;
  }

  .idx {
    width: 16px;
    text-align: right;
    color: var(--text-muted);
    font-size: 10px;
    flex-shrink: 0;
  }

  /* Swap and remove, revealed on row hover/focus to keep the list clean. */
  .controls {
    display: flex;
    flex-direction: row;
    gap: 4px;
    flex-shrink: 0;
    opacity: 0;
    transition: opacity 0.12s ease;
  }

  .song:hover .controls,
  .song:focus-within .controls,
  .song.replacing .controls {
    opacity: 1;
  }

  .ctl {
    width: 20px;
    height: 20px;
    padding: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 12px;
    line-height: 1;
    color: var(--text-muted);
    background: var(--bg-control);
    border: 1px solid var(--border-subtle);
    border-radius: 3px;
    cursor: pointer;
  }

  .ctl:hover:not([aria-disabled='true']) {
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .ctl[aria-pressed='true'] {
    color: var(--accent-bright);
    border-color: var(--accent-bright);
  }

  .ctl[aria-disabled='true'] {
    opacity: 0.35;
    cursor: default;
  }

  /* Album art: the song's icon. Hover to play from it. */
  .art {
    position: relative;
    flex-shrink: 0;
    width: 44px;
    height: 44px;
    padding: 0;
    border: none;
    border-radius: 4px;
    overflow: hidden;
    background: var(--bg-control);
    cursor: pointer;
  }

  .art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .art-blank {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 14px;
    font-weight: 600;
    color: var(--text-muted);
    background: linear-gradient(135deg, var(--bg-control), var(--bg-panel));
  }

  .art-play {
    position: absolute;
    inset: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 16px;
    color: #fff;
    background: rgba(0, 0, 0, 0.5);
    opacity: 0;
    transition: opacity 0.1s;
  }

  .art:hover .art-play,
  .art:focus-visible .art-play {
    opacity: 1;
  }

  .art-deck {
    position: absolute;
    right: 2px;
    bottom: 2px;
    min-width: 13px;
    height: 13px;
    padding: 0 2px;
    border-radius: 2px;
    font-size: 9px;
    font-weight: 700;
    line-height: 13px;
    text-align: center;
    color: #fff;
    background: rgba(0, 0, 0, 0.65);
  }

  /* Title at the top edge of the art, artist at the bottom edge. */
  .song-text {
    flex: 1;
    min-width: 0;
    align-self: stretch;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    padding: 3px 0;
  }

  .song-title {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text-primary);
    font-size: 13px;
    font-weight: 600;
    line-height: 1.25;
  }

  .song-line {
    display: flex;
    align-items: baseline;
    gap: 6px;
    min-width: 0;
    font-size: 11px;
    line-height: 1.25;
  }

  .song-artist {
    flex: 1;
    min-width: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text-muted);
  }

  .song-meta {
    flex-shrink: 0;
    white-space: nowrap;
    color: var(--text-muted);
    font-size: 10px;
  }

  /* Live zones */
  .progress {
    position: absolute;
    left: 0;
    bottom: 0;
    height: 2px;
    background: var(--accent-success);
    border-radius: 0 1px 1px 0;
    pointer-events: none;
  }

  .song.z-played {
    opacity: 0.45;
  }

  .song.z-playing,
  .song.z-armed,
  .song.z-played {
    cursor: default;
  }

  /* The playing song is the Now Playing card. */
  .song.current {
    display: block;
    padding: 0;
    border: none;
    background: none;
    margin: 4px 0;
  }

  .song.z-armed {
    border-style: dashed;
    border-color: var(--accent-bright);
  }

  .joint.z-played {
    opacity: 0.45;
  }

  .joint.z-playing::before,
  .joint.z-playing::after {
    background: var(--accent-success);
  }

  .lock {
    font-size: 10px;
    color: var(--text-muted);
    white-space: nowrap;
  }

  .clips-tag {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(167, 139, 250, 0.15);
    color: #c4b5fd;
    white-space: nowrap;
  }

  .armed-tag {
    font-size: 10px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    padding: 1px 5px;
    border-radius: 3px;
    background: rgba(56, 189, 248, 0.15);
    color: var(--accent-bright);
  }

  .strip.live {
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 4px 14px;
    border-color: var(--accent-success);
    color: var(--text-primary);
  }

  .live-item {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    white-space: nowrap;
    min-width: 0;
  }

  .strip.live .muted {
    color: var(--text-muted);
  }

  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--accent-success);
    flex-shrink: 0;
  }

  .dot.paused {
    background: var(--text-muted);
  }

  .titles {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .title {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text-primary);
  }

  .sub {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text-muted);
    font-size: 11px;
  }

  .num {
    color: var(--text-secondary);
    font-size: 11px;
    white-space: nowrap;
  }

  .arrow {
    color: var(--text-muted);
  }

  .link-like {
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: pointer;
  }

  .link-like:hover strong {
    text-decoration: underline;
  }

  .bpm-btn {
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    cursor: text;
    border-bottom: 1px dotted transparent;
  }

  .bpm-btn:hover {
    color: var(--text-primary);
    border-bottom-color: currentColor;
  }

  .bpm-input {
    width: 52px;
    padding: 0 3px;
    font: inherit;
    font-size: 10px;
  }

  .bad {
    color: var(--accent-danger);
  }


  .ui-btn.small {
    min-block-size: 22px;
    padding: 0 7px;
    font-size: 11px;
  }

  .ui-btn.small.icon {
    min-inline-size: 22px;
    padding: 0;
  }

  .ui-btn.danger {
    border-color: var(--accent-danger);
    color: var(--accent-mute-fg);
  }

  /* A transition: a subtle left-rail connector between two songs. */
  .joint {
    position: relative;
    display: flex;
    justify-content: flex-start;
    margin-left: 28px;
    padding: 5px 0 5px 16px;
    border-left: 2px solid var(--border-subtle);
    cursor: grab;
    font-size: 11px;
  }

  .joint.saved {
    border-left-color: var(--accent-success);
  }

  .joint.fallback {
    border-left-color: var(--accent-loop);
  }

  .joint.z-armed {
    border-left-color: var(--accent-bright);
    border-left-style: dashed;
  }

  .joint-pill {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 6px;
    width: 100%;
    padding: 3px 6px 3px 10px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 6px;
    transition: background-color 0.12s ease, border-color 0.12s ease;
  }

  .joint:hover .joint-pill,
  .joint:focus-within .joint-pill {
    background: var(--bg-panel);
    border-color: var(--border-subtle);
  }




  .kind {
    font-size: 9px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-muted);
    white-space: nowrap;
  }

  .joint.saved .kind {
    color: var(--accent-success);
  }

  .joint.fallback .kind {
    color: var(--accent-loop);
  }

  .jname {
    color: var(--text-primary);
    min-width: 0;
    max-width: 260px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .editing-tag {
    color: var(--accent-bright);
    font-size: 10px;
  }

  .variant {
    margin-left: auto;
    height: 22px;
    max-width: 180px;
    font-size: 11px;
    border-radius: 4px;
  }

  .joint-actions {
    display: flex;
    align-items: center;
    justify-content: flex-start;
    flex-wrap: wrap;
    gap: 6px;
    margin: 0 0 6px 44px;
    width: fit-content;
    max-width: calc(100% - 44px);
    padding: 5px 8px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    font-size: 11px;
  }

  .rename {
    height: 22px;
    width: 160px;
    font-size: 11px;
  }

  .end-zone {
    margin-top: 10px;
    min-height: 56px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-muted);
    font-size: 11px;
    border: 1px dashed transparent;
    border-radius: 5px;
  }

  .end-zone.active,
  .list:has(.song) .end-zone:hover {
    border-color: var(--border-strong);
  }

  .list:not(:has(.song)) .end-zone {
    border-color: var(--border-strong);
    min-height: 120px;
  }

  .library {
    position: relative;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-panel);
    border-left: 1px solid var(--border-subtle);
    min-height: 0;
    container: library / inline-size;
  }

  /* A strip over the left border: drag it to resize the panel. */
  .lib-resize {
    position: absolute;
    left: -3px;
    top: 0;
    bottom: 0;
    width: 6px;
    cursor: col-resize;
    z-index: 2;
    touch-action: none;
  }

  .lib-resize::after {
    content: '';
    position: absolute;
    left: 2px;
    top: 0;
    bottom: 0;
    width: 2px;
    background: transparent;
    transition: background 0.12s;
  }

  .lib-resize:focus-visible {
    outline: none;
  }

  .lib-resize:focus-visible::after,
  .resizing .lib-resize::after {
    background: var(--accent-primary);
  }

  @media (hover: hover) {
    .lib-resize:hover::after {
      background: var(--border-strong);
    }
  }

  .setlist-shell.resizing {
    cursor: col-resize;
    user-select: none;
  }

  /* The column headers and each row's columns line up; narrow panels drop the later columns. */
  .lib-cols {
    display: flex;
    align-items: center;
    gap: 8px;
    margin: 0 6px 2px;
    padding: 0 7px 4px;
    border-bottom: 1px solid var(--border-subtle);
  }

  .lib-cols button {
    border: none;
    background: none;
    padding: 2px 0;
    font: inherit;
    font-size: 10px;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    color: var(--text-muted);
    cursor: pointer;
    white-space: nowrap;
  }

  .lib-cols button[aria-pressed='true'] {
    color: var(--text-primary);
  }

  @media (hover: hover) {
    .lib-cols button:hover {
      color: var(--text-secondary);
    }
  }

  .lib-cols .col-title {
    text-align: left;
  }

  .lib-cols .col-artist {
    flex: 1;
    text-align: left;
  }

  .col {
    flex-shrink: 0;
    text-align: right;
    font-size: 11px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
  }

  .col.bpm {
    width: 40px;
  }

  .col.key {
    width: 30px;
  }

  .col.time {
    width: 38px;
  }

  .col.lufs {
    width: 38px;
  }

  .lib-item .col.key {
    color: var(--text-primary);
  }

  .lib-item .col.key.none {
    color: var(--text-muted);
  }

  @container library (max-width: 420px) {
    .col.lufs {
      display: none;
    }
  }

  @container library (max-width: 300px) {
    .col.time {
      display: none;
    }
  }

  .lib-head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 10px 12px 6px;
  }

  .search {
    margin: 0 12px 8px;
  }

  .lib-import {
    display: flex;
    gap: 6px;
    padding: 0 12px 8px;
  }

  .lib-import .ui-btn {
    flex: 1;
  }

  .lib-progress {
    margin: 0 12px 8px;
    font-size: 11px;
    color: var(--text-muted);
  }

  .lib-progress-head {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 4px;
  }

  .lib-progress-head .what {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lib-progress-bar {
    height: 3px;
    border-radius: 2px;
    background: var(--bg-control);
    overflow: hidden;
  }

  .lib-progress-fill {
    height: 100%;
    background: var(--accent-primary);
    transition: width 0.3s ease;
  }

  .lib-tree {
    max-height: 40%;
    overflow-y: auto;
    border-bottom: 1px solid var(--border-subtle);
    flex-shrink: 0;
  }

  .lib-head.sub {
    padding-top: 8px;
    font-size: 11px;
    gap: 8px;
  }

  .lib-head .where {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-primary);
  }

  .lib-head .where .muted {
    color: var(--text-muted);
  }

  .lib-list li {
    position: relative;
  }

  .uncrate {
    position: absolute;
    right: 4px;
    top: 50%;
    transform: translateY(-50%);
    visibility: hidden;
    border: none;
    background: var(--bg-elevated);
    color: var(--text-muted);
    border-radius: 3px;
    cursor: pointer;
    padding: 0 5px;
  }

  @media (hover: hover) {
    .lib-list li:hover .uncrate {
      visibility: visible;
    }
  }

  .uncrate:focus-visible {
    visibility: visible;
  }

  .lib-list {
    list-style: none;
    margin: 0;
    padding: 0 6px 12px;
    overflow-y: auto;
    flex: 1;
    min-height: 0;
  }

  .lib-item {
    width: 100%;
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 5px 6px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 4px;
    text-align: left;
    cursor: grab;
  }

  .lib-item:disabled {
    cursor: default;
    opacity: 0.6;
  }

  /* A song already in the open setlist: its place in the set, in an accent badge. */
  .in-set-slot {
    flex-shrink: 0;
    width: 22px;
    display: flex;
    justify-content: center;
    font-size: 10px;
    color: var(--text-muted);
  }

  .in-set {
    min-width: 18px;
    padding: 1px 4px;
    border-radius: 9px;
    background: var(--accent-primary);
    color: #fff;
    font-size: 10px;
    font-weight: 600;
    line-height: 14px;
    text-align: center;
  }

  .lib-item.used .title {
    color: var(--text-secondary);
  }

  @media (hover: hover) {
    .lib-item:hover:not(:disabled) {
      background: var(--bg-control);
    }
  }

  .lib-empty {
    color: var(--text-muted);
    font-size: 11px;
    padding: 10px 6px;
    line-height: 1.5;
  }

  .busy {
    position: fixed;
    bottom: 34px;
    left: 50%;
    transform: translateX(-50%);
    padding: 5px 12px;
    font-size: 11px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    color: var(--text-secondary);
    z-index: 20;
  }

  .chain-strip {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .chain-sets {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .chain-set-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    font-size: 11px;
  }

  .chain-set-divider {
    list-style: none;
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 8px;
    padding: 6px 8px 2px;
    margin-top: 6px;
    border-bottom: 1px solid var(--border-subtle);
    font-size: 11px;
    font-weight: 600;
    color: var(--accent-bright);
  }

  .chain-boundary-tag {
    padding: 1px 6px;
    border-radius: 3px;
    background: rgba(56, 189, 248, 0.14);
    border: 1px solid var(--accent-bright);
    color: var(--accent-bright);
    font-size: 10px;
    font-weight: 600;
  }
</style>
