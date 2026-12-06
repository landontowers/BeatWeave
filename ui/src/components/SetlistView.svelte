<script lang="ts">
  import { open, save } from '@tauri-apps/plugin-dialog';
  import type { LibraryEntry, SetlistJoint, SetlistSong } from '../ipc/types';
  import { projectStore } from '../stores/project.svelte';
  import { runAround, type LiveZone } from '../lib/setlistMoves';
  import { setlistStore } from '../stores/setlist.svelte';

  const TRACK_MIME = 'application/x-djmix-track-path';
  const RANGE_MIME = 'application/x-djmix-set-range';

  const view = $derived(setlistStore.setlist);
  const songs = $derived(view?.songs ?? []);
  const joints = $derived(view?.joints ?? []);
  const savedCount = $derived(joints.filter((j) => j.kind === 'saved').length);

  // ---- Live: the set playing while it is edited

  const zones = $derived(setlistStore.zones);
  const live = $derived(zones !== null);
  const playing = $derived(live && projectStore.isPlaying);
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

  function progress(s: SetlistSong): number {
    if (s.duration_beats <= 0) return 0;
    return Math.min(1, Math.max(0, (projectStore.cursorBeat - s.start_beat) / s.duration_beats));
  }

  function clock(sec: number): string {
    const s = Math.max(0, Math.round(sec));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const ss = String(s % 60).padStart(2, '0');
    return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
  }

  function bpm(v: number | null): string {
    if (v === null) return '—';
    return Number.isInteger(v) ? String(v) : v.toFixed(2).replace(/0$/, '');
  }

  function bars(beats: number): string {
    const b = Math.abs(beats) / 4;
    if (b === 0) return 'cut';
    const n = `${Number.isInteger(b) ? b : b.toFixed(1)} bar${b === 1 ? '' : 's'}`;
    return beats < 0 ? `${n} gap` : n;
  }

  const renderedCount = $derived(setlistStore.setlist?.songs.filter((s) => s.rendered).length ?? 0);

  // ---- Export

  let exportOpen = $state(false);
  let exportName = $state('');
  let exportCue = $state(true);
  const exporting = $derived(setlistStore.exportProgress !== null);

  function openExport() {
    exportName = setlistStore.setlist?.name ?? '';
    setlistStore.exported = null;
    exportOpen = true;
  }

  function startExport() {
    void setlistStore.exportSet(exportName.trim() || (setlistStore.setlist?.name ?? 'setlist'), exportCue);
  }

  // ---- Header

  let nameDraft = $state('');
  let tempoDraft = $state('');
  $effect(() => {
    nameDraft = view?.name ?? '';
    tempoDraft = view?.master_bpm != null ? bpm(view.master_bpm) : '';
  });

  function commitName() {
    const name = nameDraft.trim();
    if (view && name && name !== view.name) void setlistStore.edit({ kind: 'rename', name });
    else nameDraft = view?.name ?? '';
  }

  function commitTempo() {
    if (!view) return;
    const raw = tempoDraft.trim();
    const value = raw === '' ? null : Number(raw);
    if (value !== null && (!Number.isFinite(value) || value < 40 || value > 240)) {
      tempoDraft = view.master_bpm != null ? bpm(view.master_bpm) : '';
      return;
    }
    if (value !== view.master_bpm) void setlistStore.edit({ kind: 'set_master_bpm', bpm: value });
  }

  async function newSetlist() {
    const path = await save({ filters: [{ name: 'Setlist', extensions: ['set'] }], defaultPath: 'setlist.set' });
    if (typeof path === 'string') await setlistStore.create(path.endsWith('.set') ? path : `${path}.set`);
  }

  async function importMix() {
    const mix = await open({ multiple: false, filters: [{ name: 'Mix Script (v1)', extensions: ['mix'] }] });
    if (typeof mix !== 'string') return;
    const stem = mix.split(/[\\/]/).pop()?.replace(/\.mix$/i, '') ?? 'setlist';
    const path = await save({ filters: [{ name: 'Setlist', extensions: ['set'] }], defaultPath: `${stem}.set` });
    if (typeof path === 'string') await setlistStore.importMix(mix, path.endsWith('.set') ? path : `${path}.set`);
  }

  async function openSetlist() {
    const path = await open({ multiple: false, filters: [{ name: 'Setlist', extensions: ['set'] }] });
    if (typeof path === 'string') await setlistStore.open(path);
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

  /** The joint whose actions row is open. */
  let actionsFor = $state<number | null>(null);
  let renameDraft = $state('');
  let confirmDelete = $state(false);

  function jointValue(j: SetlistJoint): string {
    return j.choice === 'pinned' ? (j.pinned_id ?? 'resolve') : j.choice;
  }

  /** The picker's label for "play the pair's default"; the pill already names the transition. */
  function defaultLabel(j: SetlistJoint): string {
    return j.variants.length > 0 ? 'Default' : 'Default (auto)';
  }

  function pickJoint(j: SetlistJoint, value: string) {
    void setlistStore.edit({ kind: 'set_joint', uid: j.from_uid, choice: value }, 'Switching transition');
  }

  function toggleActions(i: number) {
    actionsFor = actionsFor === i ? null : i;
    confirmDelete = false;
    renameDraft = joints[i]?.transition.name ?? '';
  }

  function kindLabel(j: SetlistJoint): string {
    if (j.kind === 'saved') return 'Saved';
    if (j.kind === 'fallback') return 'Doesn’t fit · auto';
    return 'Auto';
  }

  // ---- Library

  let query = $state('');
  const libraryTracks = $derived(
    projectStore.library.tracks
      .filter((t) => t.status === 'Ready')
      .filter((t) => {
        const q = query.trim().toLowerCase();
        return !q || `${t.title} ${t.artist ?? ''}`.toLowerCase().includes(q);
      })
      .sort((a, b) => `${a.artist ?? ''} ${a.title}`.localeCompare(`${b.artist ?? ''} ${b.title}`)),
  );
  const inSetlist = $derived(new Set(songs.map((s) => s.hash)));

  function useTrack(t: LibraryEntry) {
    if (setlistStore.pickReplacement(t.path)) return;
    setlistStore.addSongs([t.path]);
  }

  function replacing(s: SetlistSong): boolean {
    return setlistStore.replacingUid === s.uid;
  }
</script>

<div class="setlist-shell">
  <section class="main" aria-label="Setlist">
    {#if !view}
      <div class="empty">
        <h2>Setlists</h2>
        <p>
          A setlist is the songs of a set in order. Between each pair sits a transition: one you
          saved to the library, or an automatic one. Saved transitions follow their songs into
          every setlist.
        </p>
        <div class="row">
          <button type="button" class="ui-btn primary" onclick={newSetlist}>New setlist</button>
          <button type="button" class="ui-btn" onclick={openSetlist}>Open setlist</button>
          <button type="button" class="ui-btn" onclick={importMix}>Import a v1 mix…</button>
        </div>
        <p class="hint">
          Importing a v1 mix turns each overlap between two songs into a saved transition, ready
          to use in any setlist.
        </p>
      </div>
    {:else}
      <header class="head">
        <div class="head-row">
        <input
          class="name-input"
          aria-label="Setlist name"
          bind:value={nameDraft}
          onblur={commitName}
          onkeydown={(e) => {
            if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
          }}
        />
        <span class="meta tabular">
          {songs.length} song{songs.length === 1 ? '' : 's'} · {clock(view.total_sec)} ·
          {savedCount}/{joints.length} saved
        </span>
        <label class="tempo">
          Tempo
          <input
            class="ui-input tempo-input tabular"
            placeholder="per song"
            title="One tempo for the whole set. Leave empty to play each song at its own tempo."
            bind:value={tempoDraft}
            onblur={commitTempo}
            onkeydown={(e) => {
              if (e.key === 'Enter') (e.currentTarget as HTMLInputElement).blur();
            }}
          />
          BPM
        </label>
        </div>
        <div class="head-row">
        <button
          type="button"
          class="ui-btn"
          aria-disabled={!view.can_undo}
          title="Undo (Ctrl+Z)"
          onclick={() => void setlistStore.undo()}>Undo</button
        >
        <button
          type="button"
          class="ui-btn"
          aria-disabled={!view.can_redo}
          title="Redo (Ctrl+Shift+Z)"
          onclick={() => void setlistStore.redo()}>Redo</button
        >
        <span class="sep" aria-hidden="true"></span>
        <button type="button" class="ui-btn" onclick={newSetlist}>New</button>
        <button type="button" class="ui-btn" onclick={openSetlist}>Open</button>
        <button type="button" class="ui-btn" title="Import a v1 .mix as a new setlist" onclick={importMix}>Import…</button>
        <span class="sep" aria-hidden="true"></span>
        <button
          type="button"
          class="ui-btn"
          aria-disabled={songs.length === 0 || Boolean(view.error)}
          title="Open the set in the timeline"
          onclick={() => {
            if (songs.length > 0 && !view.error) void setlistStore.openInTimeline();
          }}>Timeline</button
        >
        <button
          type="button"
          class="ui-btn"
          aria-disabled={songs.length === 0 || Boolean(view.error)}
          title="Render the set to a 24-bit FLAC file, with a CUE sheet and tracklist"
          onclick={() => {
            if (songs.length > 0 && !view.error) openExport();
          }}>Export…</button
        >
        {#if live}
          <button type="button" class="ui-btn" title="Stop the set" onclick={() => void setlistStore.stop()}>Stop</button>
        {/if}
        <button
          type="button"
          class="ui-btn primary play"
          aria-disabled={songs.length === 0 || Boolean(view.error)}
          title={playing
            ? 'Pause (Space)'
            : 'Play the set here (Space). Keep editing while it plays: what is playing or up next stays put.'}
          onclick={() => {
            if (songs.length === 0 || view.error) return;
            void (playing ? setlistStore.pause() : setlistStore.playOrResume());
          }}>{playing ? 'Pause' : live ? 'Resume' : 'Play set'}</button
        >
        </div>
      </header>
      <div class="column">

      {#if exportOpen || exporting || setlistStore.exported}
        <div class="strip export" role="region" aria-label="Export the set">
          {#if exporting}
            <div class="strip-head">
              <strong>Exporting “{exportName.trim() || view.name}”…</strong>
              <span class="tabular">{Math.floor((setlistStore.exportProgress ?? 0) * 100)}%</span>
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
                  Show in Finder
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
                  onkeydown={(e) => {
                    if (e.key === 'Enter') startExport();
                    if (e.key === 'Escape') exportOpen = false;
                    e.stopPropagation();
                  }}
                />
              </label>
              <label class="check">
                <input type="checkbox" bind:checked={exportCue} />
                CUE sheet and tracklist
              </label>
              <button type="button" class="ui-btn primary small" onclick={startExport}>Export</button>
              <button type="button" class="link" onclick={() => (exportOpen = false)}>Cancel</button>
            </div>
            <p class="muted">
              The set as it plays now, as a 24-bit FLAC in <code>exports/{exportName.trim() || view.name}/</code> beside
              the setlist file. The tracklist times each song from where its transition starts. A long set takes a few
              minutes.
            </p>
          {/if}
        </div>
      {/if}

      {#if live && zones}
        <div class="strip live" role="status">
          <span class="live-item">
            <span class="dot" class:paused={!playing} aria-hidden="true"></span>
            <span class="tabular">{clock(projectStore.cursorSec)} / {clock(view.total_sec)}</span>
          </span>
          {#if current !== null}
            <span class="live-item">Now <strong>{songs[current]?.title}</strong></span>
          {/if}
          {#if nextJoint !== null && songs[nextJoint + 1]}
            <span
              class="live-item muted"
              title={jointZone(nextJoint) === 'armed'
                ? 'The next song is locked; its transition can still be switched until it starts'
                : undefined}
            >
              Next <strong>{songs[nextJoint + 1].title}</strong> in
              <span class="tabular">{clock(joints[nextJoint].at_sec - projectStore.cursorSec)}</span>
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
              onclick={() => void setlistStore.foldRenders()}>Move into transitions</button
            >
          </div>
          <p class="muted">
            A rendered file is extra audio in a transition, not a song: as a song it splits one transition into several.
            This makes it a clip of the transition around it, which then plays as it does now. One step to undo.
          </p>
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
          <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
          <li
            class="song"
            class:missing={!song.found}
            class:replacing={replacing(song)}
            class:drop-above={dropGap === i}
            class:drop-below={dropGap === songs.length && i === songs.length - 1}
            class:z-played={songZone(i) === 'played'}
            class:z-playing={songZone(i) === 'playing'}
            class:z-armed={songZone(i) === 'armed'}
            class:current={current === i}
            draggable={songZone(i) === 'future'}
            ondragstart={(e) => startSongDrag(e, i)}
            ondragend={endDrag}
            ondragover={(e) => overSong(e, i)}
            ondrop={dropAt}
          >
            {#if current === i}
              <span class="progress" style:width={`${progress(song) * 100}%`} aria-hidden="true"></span>
            {/if}
            <span class="idx tabular">{i + 1}</span>
            <span class="controls">
              <button
                type="button"
                class="ctl"
                aria-pressed={replacing(song)}
                aria-label={`Swap ${song.title} for another song`}
                aria-disabled={songZone(i) !== 'future'}
                title={songZone(i) !== 'future' ? lockedWhy(songZone(i)) : 'Swap for a song from the library'}
                onclick={() => {
                  if (songZone(i) === 'future') setlistStore.replacingUid = replacing(song) ? null : song.uid;
                }}>⇄</button
              >
              <button
                type="button"
                class="ctl"
                aria-label={`Remove ${song.title}`}
                aria-disabled={songZone(i) !== 'future'}
                title={songZone(i) !== 'future'
                  ? lockedWhy(songZone(i))
                  : 'Remove from the setlist (its transitions stay in the library)'}
                onclick={() => {
                  if (songZone(i) === 'future') void setlistStore.edit({ kind: 'remove', uid: song.uid }, 'Removing song');
                }}>×</button
              >
            </span>
            <button
              type="button"
              class="art"
              title="Play the set from this song"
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
                  <span title="Its own tempo → the tempo it plays at"
                    >{bpm(song.bpm)}{#if song.body_bpm !== null && song.bpm !== null && Math.abs(song.body_bpm - song.bpm) > 0.005}<span
                        class="arrow">→{bpm(song.body_bpm)}</span
                      >{/if}</span
                  >
                  · <span title="Starts at">{clock(song.start_sec)}</span>
                </span>
              </div>
            </div>
          </li>
          {#if joints[i]}
            {@const j = joints[i]}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
            <li
              class="joint {j.kind}"
              class:z-played={jointZone(i) === 'played'}
              class:z-playing={jointZone(i) === 'playing'}
              class:z-armed={jointZone(i) === 'armed'}
              draggable={i >= firstFreeGap}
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
                {#if j.transition.clips > 0}
                  <span class="clips-tag" title="Extra audio played during this transition">
                    +{j.transition.clips} {j.transition.clips === 1 ? 'clip' : 'clips'}
                  </span>
                {/if}
                {#if jointZone(i) === 'armed'}
                  <span class="armed-tag" title="Up next: you can still switch it until it starts">Next</span>
                {/if}
                {#if setlistStore.setlist?.editing?.from_uid === j.from_uid && setlistStore.setlist?.editing?.to_uid === j.to_uid}
                  <span class="editing-tag">In the editor</span>
                {/if}
                <select
                  class="ui-input variant"
                  aria-label="Transition for this pair"
                  disabled={jointZone(i) === 'played' || jointZone(i) === 'playing'}
                  title={jointZone(i) === 'played' || jointZone(i) === 'playing'
                    ? lockedWhy(jointZone(i))
                    : 'Pick which transition plays here'}
                  value={jointValue(j)}
                  onchange={(e) => pickJoint(j, (e.currentTarget as HTMLSelectElement).value)}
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
                  disabled={live}
                  title={live ? 'Stop the set to edit a transition' : 'Edit this transition in the timeline'}
                  onclick={() => void setlistStore.editTransition(i)}
                >
                  Edit
                </button>
                <button
                  type="button"
                  class="ui-btn small icon"
                  aria-label="More transition actions"
                  aria-expanded={actionsFor === i}
                  disabled={j.kind !== 'saved'}
                  title={j.kind === 'saved' ? 'Make default, rename or delete' : 'Save the transition first'}
                  onclick={() => toggleActions(i)}>⋯</button
                >
              </div>
            </li>
            {#if actionsFor === i && j.kind === 'saved'}
              <li class="joint-actions">
                <button
                  type="button"
                  class="ui-btn small"
                  disabled={j.transition.is_default}
                  onclick={() => void setlistStore.setDefault(j.transition.id)}
                  >{j.transition.is_default ? 'Pair default' : 'Make pair default'}</button
                >
                <input class="ui-input rename" aria-label="Transition name" bind:value={renameDraft} />
                <button
                  type="button"
                  class="ui-btn small"
                  disabled={!renameDraft.trim() || renameDraft.trim() === j.transition.name}
                  onclick={() => void setlistStore.rename(j.transition.id, renameDraft)}>Rename</button
                >
                {#if confirmDelete}
                  <span class="bad">Delete from the library, for every setlist?</span>
                  <button
                    type="button"
                    class="ui-btn small danger"
                    onclick={() => {
                      actionsFor = null;
                      void setlistStore.deleteTransition(j.transition.id);
                    }}>Delete</button
                  >
                  <button type="button" class="ui-btn small" onclick={() => (confirmDelete = false)}>Keep</button>
                {:else}
                  <button type="button" class="ui-btn small" onclick={() => (confirmDelete = true)}>Delete…</button>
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

  <aside class="library" aria-label="Library">
    <div class="lib-head">
      <strong>Library</strong>
      <span class="meta tabular">{libraryTracks.length}</span>
    </div>
    <input class="ui-input search" placeholder="Search songs" aria-label="Search the library" bind:value={query} />
    <ul class="lib-list">
      {#each libraryTracks as t (t.path)}
        <li>
          <button
            type="button"
            class="lib-item"
            class:used={t.content_hash ? inSetlist.has(t.content_hash) : false}
            draggable="true"
            disabled={!view}
            title={setlistStore.replacingUid !== null
              ? 'Replace the song with this one'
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
          >
            <span class="titles">
              <span class="title">{t.title}</span>
              <span class="sub">{t.artist ?? ''}</span>
            </span>
            <span class="num tabular">{bpm(t.bpm)}</span>
          </button>
        </li>
      {:else}
        <li class="lib-empty">
          {projectStore.library.total === 0
            ? 'The library is empty: import songs from the timeline’s library panel.'
            : 'No songs match.'}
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
    max-width: 750px;
    margin: 0 auto 12px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }

  .head-row {
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 8px;
  }

  .name-input {
    font-size: 15px;
    font-weight: 600;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 4px;
    padding: 3px 6px;
    text-align: center;
    min-width: 120px;
    max-width: 320px;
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
    gap: 8px;
    padding: 5px 8px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    border-radius: 6px;
    cursor: grab;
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

  /* Swap and remove, stacked beside the art. */
  .controls {
    display: flex;
    flex-direction: column;
    gap: 2px;
    flex-shrink: 0;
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

  .song.current {
    border-color: var(--accent-success);
    background: color-mix(in srgb, var(--accent-success) 7%, var(--bg-panel));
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

  /* A transition: a centred connector between two songs, holding its controls. */
  .joint {
    position: relative;
    display: flex;
    justify-content: center;
    padding: 9px 0;
    cursor: grab;
    font-size: 11px;
  }

  .joint::before,
  .joint::after {
    content: '';
    position: absolute;
    left: 50%;
    width: 2px;
    height: 9px;
    margin-left: -1px;
    background: var(--text-disabled);
  }

  .joint::before {
    top: 0;
  }

  .joint::after {
    bottom: 0;
  }

  .joint.saved::before,
  .joint.saved::after {
    background: var(--accent-success);
  }

  .joint.fallback::before,
  .joint.fallback::after {
    background: var(--accent-loop);
  }

  .joint-pill {
    display: flex;
    align-items: center;
    gap: 6px;
    max-width: 100%;
    padding: 3px 4px 3px 8px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 14px;
  }

  .joint.saved .joint-pill {
    border-color: color-mix(in srgb, var(--accent-success) 45%, var(--border-subtle));
  }

  .joint.fallback .joint-pill {
    border-color: color-mix(in srgb, var(--accent-loop) 45%, var(--border-subtle));
  }

  .joint.z-armed .joint-pill {
    border-style: dashed;
    border-color: var(--accent-bright);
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
    height: 22px;
    max-width: 180px;
    font-size: 11px;
    border-radius: 11px;
  }

  .joint-actions {
    display: flex;
    align-items: center;
    justify-content: center;
    flex-wrap: wrap;
    gap: 6px;
    margin: 0 auto 4px;
    width: fit-content;
    max-width: 100%;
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
    width: 300px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    background: var(--bg-panel);
    border-left: 1px solid var(--border-subtle);
    min-height: 0;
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

  .lib-item.used .title::after {
    content: ' · in set';
    color: var(--text-muted);
    font-size: 10px;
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
</style>
