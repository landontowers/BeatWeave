<script lang="ts">
  import {
    EFFECT_CONTROLS,
    MANIP_CATEGORIES,
    MANIP_SPECS,
    type FxControl,
    type ManipCategory,
    type ManipSpec,
  } from '../lib/manipSpecs';
  import { autoMutedStems } from '../lib/stemIsolation';
  import {
    KEYSHIFT_MAX,
    KEYSHIFT_PRESETS,
    KEYSHIFT_SNAPS,
    formatSemitones,
    songKeyshiftMotion,
    type KeyshiftMotion,
  } from '../lib/keyshift';
  import { keyshiftStore } from '../stores/keyshift.svelte';
  import {
    selectEffectsForSongs,
    type EffectSelection,
  } from '../lib/effectRange';
  import { DEFAULT_SONG_COLOR, buildSongColorMap } from '../lib/songColors';
  import { formatDeckClipLabel } from '../lib/trackLabel';
  import { formatDuration } from '../lib/format';
  import { parseNumberField } from '../lib/numberField';
  import { modKey, modKeyName } from '../lib/platform';
  import type { LibraryEntry, StemKind } from '../ipc/types';
  import { libraryStore } from '../stores/library.svelte';
  import { folderPath } from '../lib/libraryOrg';
  import LibraryTree from './LibraryTree.svelte';
  import { projectStore, type ManipulationKind } from '../stores/project.svelte';
  import { selectionStore } from '../stores/selection.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import { tutorial } from '../tutorials/tutorial.ts';
  import type { TutorialId } from '../tutorials/index.ts';

  const STEM_META: { kind: StemKind; label: string; color: string }[] = [
    { kind: 'vocals', label: 'Vocals', color: '#ec4899' },
    { kind: 'drums', label: 'Drums', color: '#f59e0b' },
    { kind: 'bass', label: 'Bass', color: '#8b5cf6' },
    { kind: 'other', label: 'Other', color: '#14b8a6' },
  ];

  /** Tutorial card for each effect category in the Automation matrix. */
  const CATEGORY_TUTORIAL: Record<ManipCategory, TutorialId> = {
    Core: 'console.fx-core',
    Stems: 'console.fx-stems',
    '3-Band EQ': 'console.fx-eq',
    Filter: 'console.fx-filter',
    'FX & Sends': 'console.fx-sends',
  };

  let manualBpmInput = $state('128');
  let editingManualBpm = $state(false);
  let fxDraft = $state<Record<string, number>>({});
  let libraryQuery = $state('');
  let librarySort = $state<'title' | 'bpm' | 'key'>('title');
  let expandedStemPaths = $state<Record<string, boolean>>({});

  const decksList = $derived(projectStore.snapshot?.compiled.decks ?? ['A', 'B']);
  const effectiveTargetDeck = $derived(
    decksList.includes(uiStore.libraryTargetDeck) ? uiStore.libraryTargetDeck : (decksList[0] ?? 'A'),
  );

  let libraryTreeOpen = $state(globalThis.localStorage?.getItem('djmix.dockTreeOpen') !== 'false');
  const filteredLibraryTracks = $derived.by(() => {
    const q = libraryQuery.trim().toLowerCase();
    const list = libraryStore.filter(libraryStore.snapshot.tracks).filter((t) => {
      if (!q) return true;
      const hay = `${t.title} ${t.artist ?? ''} ${t.key ?? ''} ${t.bpm ? Math.round(t.bpm) : ''} ${t.path}`.toLowerCase();
      return hay.includes(q);
    });
    return [...list].sort((a, b) => {
      if (librarySort === 'bpm') {
        return (a.bpm ?? 9999) - (b.bpm ?? 9999) || a.title.localeCompare(b.title);
      }
      if (librarySort === 'key') {
        return (a.key ?? 'zzz').localeCompare(b.key ?? 'zzz') || a.title.localeCompare(b.title);
      }
      return a.title.localeCompare(b.title);
    });
  });

  /** The pending "Insert song after…" / "Replace with…" pick, while its song still exists. */
  const libraryAction = $derived.by(() => {
    const action = projectStore.libraryAction;
    if (!action) return null;
    const exists = projectStore.snapshot?.compiled.placements.some(
      (p) => p.id === action.placementId,
    );
    return exists ? action : null;
  });
  const addLabel = $derived(
    libraryAction ? (libraryAction.kind === 'insert' ? 'Insert' : 'Swap') : `+${effectiveTargetDeck}`,
  );
  const addTitle = $derived(
    libraryAction
      ? libraryAction.kind === 'insert'
        ? `Insert after ${libraryAction.label}; later songs move back`
        : `Replace ${libraryAction.label} with this song`
      : `Add to Deck ${effectiveTargetDeck}`,
  );

  async function handleAddLibraryTrack(entry: LibraryEntry, deck = effectiveTargetDeck) {
    if (!projectStore.snapshot) return;
    if (libraryAction) {
      await projectStore.insertOrReplaceSong(libraryAction.kind, libraryAction.placementId, entry.path);
      return;
    }
    const deckHasSongs = projectStore.snapshot.compiled.placements.some((p) => p.deck === deck);
    const beat = deckHasSongs && transportStore.cursorBeat > 0 ? transportStore.cursorBeat : null;
    await projectStore.addSongToDeck(entry.path, deck, beat);
  }

  async function handleAddStemTrack(entry: LibraryEntry, stemPath: string, deck = effectiveTargetDeck) {
    if (!projectStore.snapshot) return;
    if (libraryAction) {
      await projectStore.insertOrReplaceSong(
        libraryAction.kind,
        libraryAction.placementId,
        stemPath,
        entry.bpm ?? null,
        entry.first_downbeat_sec ?? null,
      );
      return;
    }
    const deckHasSongs = projectStore.snapshot.compiled.placements.some((p) => p.deck === deck);
    const beat = deckHasSongs && transportStore.cursorBeat > 0 ? transportStore.cursorBeat : null;
    await projectStore.addSongToDeck(
      stemPath,
      deck,
      beat,
      entry.bpm ?? null,
      entry.first_downbeat_sec ?? null,
    );
  }

  function toggleExpandedStems(path: string) {
    expandedStemPaths = {
      ...expandedStemPaths,
      [path]: !expandedStemPaths[path],
    };
  }

  function fxValue(ctl: FxControl): number {
    const draft = fxDraft[ctl.key];
    if (draft !== undefined) return draft;
    return projectStore.snapshot?.compiled.fx_defaults?.[ctl.field] ?? ctl.min;
  }

  async function commitFx(ctl: FxControl, value: number) {
    fxDraft[ctl.key] = value;
    await projectStore.setFxDefault(ctl.key, value, ctl.label);
    delete fxDraft[ctl.key];
  }

  const selectedPlacement = $derived.by(() => {
    const snap = projectStore.snapshot;
    if (!snap || selectionStore.selectedPlacementId === null) return null;
    return snap.compiled.placements.find((p) => p.id === selectionStore.selectedPlacementId) ?? null;
  });

  /** Where the playhead is inside the selected song, or `null` when it is outside it. */
  const playheadInSelected = $derived.by(() => {
    const p = selectedPlacement;
    const beat = transportStore.cursorBeat;
    if (!p || beat < p.set_start_beat || beat > p.set_start_beat + p.duration_beats) return null;
    return beat;
  });

  /** How the selected song's keyshift moves between its points, if it has joined points. */
  const selectedKeyshiftMotion = $derived.by(() => {
    const snap = projectStore.snapshot;
    const p = selectedPlacement;
    return snap && p ? songKeyshiftMotion(snap.compiled, p.id) : null;
  });

  function keyshiftStep(): number {
    return keyshiftStore.snap > 0 ? keyshiftStore.snap : 0.01;
  }

  async function shiftWholeSong(st: number) {
    const p = selectedPlacement;
    if (!p) return;
    await projectStore.setSongKeyshift(p.id, st, selectedDisplayName || p.track_id);
  }

  async function addKeyshiftAtPlayhead() {
    const p = selectedPlacement;
    const beat = playheadInSelected;
    if (!p || beat === null) return;
    const v = Number(keyshiftStore.amount.toFixed(2)) + 0;
    await projectStore.addEffectKeyframe(p.deck, beat, 'pitch.shift', `${v}`, true);
  }

  async function chooseKeyshiftMotion(motion: KeyshiftMotion) {
    keyshiftStore.setMotion(motion);
    const p = selectedPlacement;
    if (p && selectedKeyshiftMotion !== null && selectedKeyshiftMotion !== motion) {
      await projectStore.setSongKeyshiftMotion(p.id, motion === 'jump', selectedDisplayName || p.track_id);
    }
  }

  const selectedAsset = $derived.by(() => {
    const snap = projectStore.snapshot;
    const p = selectedPlacement;
    if (!snap || !p) return null;
    return snap.compiled.tracks[p.track_id] ?? null;
  });

  const selectedStemEntry = $derived(
    selectedAsset ? libraryStore.entryForPath(selectedAsset.path) : null,
  );

  const canSplitSelected = $derived.by(() => {
    const p = selectedPlacement;
    if (!p || selectionStore.selectedPlacementIds.length !== 1) return false;
    const cur = transportStore.cursorBeat;
    return cur >= p.set_start_beat + 0.0625 && cur <= p.set_start_beat + p.duration_beats - 0.0625;
  });

  const masterBpm = $derived(projectStore.snapshot?.compiled.initial_bpm ?? 128.0);
  const isManualTempo = $derived(projectStore.snapshot?.compiled.tempo_mode === 'Manual');
  $effect(() => {
    if (projectStore.snapshot && !editingManualBpm) {
      manualBpmInput = String(Number(masterBpm.toFixed(2)));
    }
  });
  const songColors = $derived(buildSongColorMap(projectStore.snapshot?.compiled));
  const selectedSongColor = $derived(
    selectedPlacement ? (songColors.get(selectedPlacement.track_id) ?? DEFAULT_SONG_COLOR) : null,
  );
  const selectedTargetBpm = $derived(
    selectedPlacement ? (selectedPlacement.target_bpm ?? masterBpm) : masterBpm,
  );
  const hasTargetOverride = $derived(
    selectedPlacement !== null &&
      selectedPlacement.target_bpm !== null &&
      selectedPlacement.target_bpm !== undefined,
  );
  const playBpm = $derived(isManualTempo ? masterBpm : selectedTargetBpm);
  const fileBpm = $derived(selectedAsset?.beatgrid.bpm ?? masterBpm);
  const stretchPct = $derived(fileBpm > 0 ? ((playBpm - fileBpm) / fileBpm) * 100 : 0);
  const selectedClipLabel = $derived(
    selectedPlacement
      ? formatDeckClipLabel({
          trackId: selectedPlacement.track_id,
          asset: selectedAsset,
          mixBpm: playBpm,
          libraryTracks: libraryStore.snapshot.tracks,
        })
      : null,
  );
  const selectedDisplayName = $derived(
    selectedPlacement
      ? (selectedClipLabel?.displayName ?? selectedPlacement.track_id)
      : '',
  );

  function keyframeCountForSpec(spec: ManipSpec): number {
    const snap = projectStore.snapshot;
    if (!snap) return 0;
    let total = 0;
    for (const auto of snap.compiled.automations) {
      for (const deck of snap.compiled.decks) {
        if (spec.matches(auto.target, deck)) {
          total += auto.keyframes.length;
        }
      }
    }
    return total;
  }

  const activeCurveCount = $derived.by(() => {
    let n = 0;
    for (const spec of MANIP_SPECS) {
      if (keyframeCountForSpec(spec) > 0) n += 1;
    }
    return n;
  });

  const activeSpec = $derived.by(() => {
    if (projectStore.activeManipulation === 'all') return null;
    return MANIP_SPECS.find((s) => s.kind === projectStore.activeManipulation) ?? null;
  });

  interface SongClearEntry {
    spec: ManipSpec;
    selection: EffectSelection;
  }

  const songClearEntries = $derived.by((): SongClearEntry[] => {
    const snap = projectStore.snapshot;
    const p = selectedPlacement;
    if (!snap || !p) return [];
    const out: SongClearEntry[] = [];
    for (const spec of MANIP_SPECS) {
      const sel = selectEffectsForSongs(snap.compiled, [p], (t, song) =>
        spec.matches(t.target, song.deck),
      );
      if (sel.ids.length > 0) {
        out.push({ spec, selection: sel });
      }
    }
    return out;
  });

  const songAllEffectsSel = $derived.by((): EffectSelection | null => {
    const snap = projectStore.snapshot;
    const p = selectedPlacement;
    if (!snap || !p) return null;
    const sel = selectEffectsForSongs(snap.compiled, [p], () => true);
    return sel.ids.length > 0 ? sel : null;
  });

  let clearSongSpecKind = $state<Exclude<ManipulationKind, 'all'> | ''>('');

  $effect(() => {
    const entries = songClearEntries;
    if (entries.length === 0) {
      clearSongSpecKind = '';
      return;
    }
    if (activeSpec && entries.some((e) => e.spec.kind === activeSpec.kind)) {
      clearSongSpecKind = activeSpec.kind;
      return;
    }
    if (!entries.some((e) => e.spec.kind === clearSongSpecKind)) {
      clearSongSpecKind = entries[0].spec.kind;
    }
  });

  const selectedSongClearEntry = $derived.by(() => {
    return songClearEntries.find((e) => e.spec.kind === clearSongSpecKind) ?? songClearEntries[0] ?? null;
  });

  const activeSpecEffectSel = $derived.by((): EffectSelection | null => {
    const snap = projectStore.snapshot;
    const p = selectedPlacement;
    const spec = activeSpec;
    if (!snap || !p || !spec) return null;
    const sel = selectEffectsForSongs(snap.compiled, [p], (t, song) =>
      spec.matches(t.target, song.deck),
    );
    return sel.ids.length > 0 ? sel : null;
  });

  async function clearSelectedSongEffect() {
    const p = selectedPlacement;
    if (!p) return;
    const label = selectedDisplayName || p.track_id;
    if (activeSpec) {
      const sel = activeSpecEffectSel;
      if (!sel) return;
      uiStore.selectedKeyframe = null;
      await projectStore.clearEffects(
        sel.ids,
        `Cleared ${activeSpec.shortLabel} on ${label} (Deck ${p.deck})`,
      );
      return;
    }
    const entry = selectedSongClearEntry;
    if (!entry) return;
    uiStore.selectedKeyframe = null;
    await projectStore.clearEffects(
      entry.selection.ids,
      `Cleared ${entry.spec.shortLabel} on ${label} (Deck ${p.deck})`,
    );
  }

  async function clearAllSelectedSongEffects() {
    const p = selectedPlacement;
    const sel = songAllEffectsSel;
    if (!p || !sel) return;
    const label = selectedDisplayName || p.track_id;
    uiStore.selectedKeyframe = null;
    await projectStore.clearEffects(
      sel.ids,
      `Cleared all ${sel.effects} effect${sel.effects === 1 ? '' : 's'} on ${label} (Deck ${p.deck})`,
    );
  }

  const effectControls = $derived.by((): FxControl[] => {
    const spec = activeSpec;
    if (!spec) return [];
    const fx = projectStore.snapshot?.compiled.fx_defaults;
    return (EFFECT_CONTROLS[spec.kind] ?? []).filter((c) => !c.visible || (fx && c.visible(fx)));
  });

  const selectedKfSpec = $derived.by(() => {
    const skf = uiStore.selectedKeyframe;
    if (!skf) return null;
    return MANIP_SPECS.find((s) => s.kind === skf.specKind) ?? null;
  });

  const selectedKfSong = $derived.by(() => {
    const skf = uiStore.selectedKeyframe;
    if (!skf || skf.origin.song === null || skf.origin.song === undefined) return undefined;
    return projectStore.snapshot?.compiled.placements.find((p) => p.id === skf.origin.song);
  });

  function selectManipulation(kind: ManipulationKind) {
    // Clicking the selected effect again deselects it, back to plain clicks.
    if (kind !== 'all' && kind === projectStore.activeManipulation) {
      projectStore.deselectEffect();
      return;
    }
    projectStore.activeManipulation = kind;
    if (uiStore.selectedKeyframe && kind !== 'all' && uiStore.selectedKeyframe.specKind !== kind) {
      uiStore.selectedKeyframe = null;
    }
  }

  async function updateSelectedKfBeat(newBeat: number) {
    const skf = uiStore.selectedKeyframe;
    const spec = selectedKfSpec;
    if (!skf || !spec || !Number.isFinite(newBeat)) return;
    await projectStore.patchAst({
      kind: 'UpdateKeyframe',
      origin: skf.origin,
      value: spec.formatDsl(skf.value),
      beat: newBeat,
    });
    uiStore.selectedKeyframe = null;
  }

  async function deleteSelectedKf() {
    const skf = uiStore.selectedKeyframe;
    if (!skf) return;
    const origin = skf.origin;
    uiStore.selectedKeyframe = null;
    await projectStore.patchAst({
      kind: 'DeleteKeyframe',
      origin,
    });
  }

  function expandAndFocus() {
    uiStore.dockCollapsed = false;
  }
</script>

<aside
  use:tutorial={'console.dock'}
  id="console-dock"
  class="dock"
  class:collapsed={uiStore.dockCollapsed}
  class:resizing={uiStore.dockResizing}
  style:width={uiStore.dockCollapsed ? undefined : `${uiStore.dockWidth}px`}
  aria-label="Console Dock Inspector"
>
  <div class="dock-header">
    {#if !uiStore.dockCollapsed}
      <div class="dock-tabs" role="tablist" aria-label="Console Dock Mode">
        <button
          type="button"
          role="tab"
          class="dock-tab"
          use:tutorial={'console.tab-inspector'}
          aria-selected={uiStore.dockTab === 'inspector'}
          onclick={() => (uiStore.dockTab = 'inspector')}
        >
          Inspector
        </button>
        <button
          type="button"
          role="tab"
          class="dock-tab tabular"
          use:tutorial={'console.tab-library'}
          aria-selected={uiStore.dockTab === 'library'}
          onclick={() => (uiStore.dockTab = 'library')}
        >
          Library ({libraryStore.snapshot.total})
          {#if libraryStore.snapshot.pending > 0}
            <span class="lib-dot" title="Analyzing in background"></span>
          {/if}
        </button>
      </div>
    {/if}
    <button
      type="button"
      use:tutorial={'console.collapse'}
      class="collapse-btn"
      aria-label={uiStore.dockCollapsed ? 'Expand Console Dock' : 'Collapse Console Dock'}
      title={uiStore.dockCollapsed ? 'Expand Dock (B)' : 'Collapse Dock (B)'}
      onclick={() => (uiStore.dockCollapsed = !uiStore.dockCollapsed)}
    >
      {uiStore.dockCollapsed ? '\u00bb' : '\u00ab'}
    </button>
  </div>

  {#if uiStore.dockCollapsed}
    <div class="rail-icons">
      <button
        type="button"
        use:tutorial={'console.rail'}
        class="rail-btn"
        title="Expand Library"
        onclick={() => {
          uiStore.dockTab = 'library';
          expandAndFocus();
        }}
      >
        Lib
      </button>
      <button
        type="button"
        use:tutorial={'console.rail'}
        class="rail-btn"
        title="Expand Selected Clip Inspector"
        onclick={() => {
          uiStore.dockTab = 'inspector';
          expandAndFocus();
        }}
      >
        Clip
      </button>
      <button
        type="button"
        use:tutorial={'console.rail'}
        class="rail-btn"
        title="Expand Tempo Mode"
        onclick={() => {
          uiStore.dockTab = 'inspector';
          expandAndFocus();
        }}
      >
        BPM
      </button>
      <button
        type="button"
        use:tutorial={'console.rail'}
        class="rail-btn"
        title="Expand Automation Matrix"
        onclick={() => {
          uiStore.dockTab = 'inspector';
          expandAndFocus();
        }}
      >
        FX
      </button>
    </div>
  {:else if uiStore.dockTab === 'library'}
    <div class="dock-body library-body" use:tutorial={'console.library'}>
      <section class="section lib-top-panel">
        <div class="sec-title">
          <span>Track Library</span>
          <span class="badge tabular">
            {libraryStore.snapshot.ready}/{libraryStore.snapshot.total} ready
          </span>
        </div>

        <div class="action-row">
          <button
            type="button"
            class="ui-btn primary half"
            use:tutorial={'console.import-files'}
            title={`Import one or more FLAC files into ${libraryStore.importTarget}. Songs already in the library are not added twice`}
            onclick={() => void libraryStore.importFiles()}
          >
            + Files
          </button>
          <button
            type="button"
            class="ui-btn half"
            use:tutorial={'console.import-folder'}
            title={`Import every FLAC in a folder into ${libraryStore.importTarget}, as a library folder of the same name (its subfolders too)`}
            onclick={() => void libraryStore.importFolders()}
          >
            + Folder
          </button>
        </div>

        {#if libraryStore.snapshot.analyzing || libraryStore.snapshot.pending > 0}
          {@const doneCount = libraryStore.snapshot.ready + libraryStore.snapshot.failed}
          {@const pctDone =
            libraryStore.snapshot.total > 0
              ? Math.round((doneCount / libraryStore.snapshot.total) * 100)
              : 0}
          <div class="lib-progress" use:tutorial={'console.analysis-progress'}>
            <div class="lib-progress-head tabular">
              <span>
                {libraryStore.snapshot.analyzing
                  ? `Analyzing: ${libraryStore.snapshot.analyzing}`
                  : 'Queued for analysis'}
              </span>
              <span>{libraryStore.snapshot.pending} left</span>
            </div>
            <div class="lib-progress-bar">
              <div class="lib-progress-fill" style:width={`${pctDone}%`}></div>
            </div>
          </div>
        {/if}

        {#if (libraryStore.snapshot.stem_queued ?? 0) > 0}
          {@const activeStem = libraryStore.snapshot.tracks.find((t) => t.stem_status === 'Splitting')}
          {@const stemPct = Math.round(((activeStem?.stem_progress ?? 0.05) * 100))}
          <div class="lib-progress" use:tutorial={'console.stem-progress'}>
            <div class="lib-progress-head tabular">
              <span>
                {activeStem
                  ? `${activeStem.title}: ${activeStem.stem_stage ?? 'Splitting stems…'}`
                  : 'Queued for stem splitting'}
              </span>
              <span>{libraryStore.snapshot.stem_queued} left</span>
            </div>
            <div class="lib-progress-bar">
              <div class="lib-progress-fill stem-fill" style:width={`${stemPct}%`}></div>
            </div>
          </div>
        {/if}

        {#if libraryAction}
          <div class="lib-action" role="status" use:tutorial={'console.library-pick'}>
            <span class="lib-action-text">
              {libraryAction.kind === 'insert'
                ? `Pick a song to insert after ${libraryAction.label}. Later songs move back.`
                : `Pick a song to replace ${libraryAction.label}. Its effects are removed.`}
            </span>
            <button
              type="button"
              class="all-pill"
              title="Cancel (Esc)"
              onclick={() => (projectStore.libraryAction = null)}
            >
              Cancel
            </button>
          </div>
        {:else}
        <div class="row" use:tutorial={'console.target-deck'}>
          <span class="lbl">Target Deck</span>
          <div class="seg-group" role="group" aria-label="Target deck when adding from library">
            {#each decksList as d}
              <button
                type="button"
                class="seg-btn"
                aria-pressed={effectiveTargetDeck === d}
                onclick={() => (uiStore.libraryTargetDeck = d)}
              >
                {d}
              </button>
            {/each}
          </div>
        </div>
        {/if}

        <div class="lib-filter-row">
          <input
            type="search"
            class="ui-input lib-search"
            use:tutorial={'console.library-filter'}
            placeholder="Filter title, artist, BPM, key..."
            bind:value={libraryQuery}
            aria-label="Filter library tracks"
          />
          <div class="lib-sort" role="group" aria-label="Sort library" use:tutorial={'console.library-sort'}>
            {#each [['title', 'A-Z'], ['bpm', 'BPM'], ['key', 'Key']] as const as [mode, label]}
              <button
                type="button"
                class="all-pill"
                aria-pressed={librarySort === mode}
                onclick={() => (librarySort = mode)}
              >
                {label}
              </button>
            {/each}
          </div>
        </div>
      </section>

      <section class="section lib-tree-section">
        <button
          type="button"
          use:tutorial={'library.tree-toggle'}
          class="tree-toggle"
          aria-expanded={libraryTreeOpen}
          onclick={() => {
            libraryTreeOpen = !libraryTreeOpen;
            globalThis.localStorage?.setItem('djmix.dockTreeOpen', String(libraryTreeOpen));
          }}
        >
          {libraryTreeOpen ? '▾' : '▸'} Folders & crates
          <span class="tree-where">
            · {libraryStore.selection.kind === 'all'
              ? 'All songs'
              : libraryStore.selection.kind === 'unfiled'
                ? 'Not in a folder'
                : libraryStore.selection.kind === 'folder'
                  ? folderPath(libraryStore.snapshot.folders, libraryStore.selection.id)
                  : `Crate: ${libraryStore.snapshot.crates.find((c) => c.id === libraryStore.selectedCrate)?.name ?? ''}`}
          </span>
        </button>
        {#if libraryTreeOpen}
          <div class="lib-tree scroller">
            <LibraryTree />
          </div>
        {/if}
      </section>

      <section class="section no-border lib-list-wrap scroller">
        {#if filteredLibraryTracks.length === 0}
          <div class="empty-card lib-empty">
            {#if libraryStore.snapshot.total === 0}
              <p>
                Import FLAC files or folders above. Tracks analyze and cache in the background so you
                can add them to any deck anytime.
              </p>
            {:else if libraryQuery.trim()}
              <p>No library tracks match "{libraryQuery}".</p>
            {:else if libraryStore.selectedCrate}
              <p>This crate is empty: drag songs onto it in Folders & crates.</p>
            {:else}
              <p>No songs here. Drag songs onto a folder to move them into it.</p>
            {/if}
          </div>
        {:else}
          <div class="lib-list" role="list">
            {#each filteredLibraryTracks as entry (entry.path)}
              <div
                use:tutorial={'console.library-song'}
                class="lib-item"
                role="listitem"
                draggable={true}
                ondragstart={(e) => {
                  if (e.dataTransfer) {
                    e.dataTransfer.setData('application/x-djmix-track-path', entry.path);
                    e.dataTransfer.effectAllowed = 'copy';
                  }
                }}
                title={libraryAction
                  ? `${entry.path}\nClick ${addLabel}: ${addTitle}`
                  : `${entry.path}\nDrag onto timeline or click + ${effectiveTargetDeck} to add`}
              >
                <div class="lib-meta">
                  <div class="lib-title-row">
                    <span class="lib-title">{entry.title}</span>
                    {#if libraryStore.selectedCrate}
                      <button
                        type="button"
                        class="lib-rm"
                        aria-label={`Remove ${entry.title} from this crate`}
                        use:tutorial={'library.uncrate'}
                        title="Remove from this crate (it stays in the library)"
                        onclick={() => void libraryStore.removeFromCrate(libraryStore.selectedCrate!, [entry.path])}
                      >
                        &times;
                      </button>
                    {:else}
                      <button
                        type="button"
                        class="lib-rm"
                        aria-label={`Remove ${entry.title} from library`}
                        use:tutorial={'console.library-remove'}
                        title="Remove from Library, its folder and every crate (keeps file on disk)"
                        onclick={() => void libraryStore.removeTrack(entry.path)}
                      >
                        &times;
                      </button>
                    {/if}
                  </div>
                  {#if entry.artist}
                    <div class="lib-artist">{entry.artist}</div>
                  {/if}
                  <div class="lib-badges tabular">
                    {#if entry.status === 'Ready'}
                      {#if entry.bpm !== null}
                        <span class="badge">{entry.bpm.toFixed(1)} BPM</span>
                      {/if}
                      {#if entry.key}
                        <span class="badge key">{entry.key}</span>
                      {/if}
                      <span class="badge">{formatDuration(entry.duration_sec)}</span>
                    {:else if entry.status === 'Analyzing'}
                      <span class="badge status-busy">Analyzing&hellip;</span>
                      {#if entry.duration_sec}
                        <span class="badge">{formatDuration(entry.duration_sec)}</span>
                      {/if}
                    {:else if entry.status === 'Pending'}
                      <span class="badge">Queued</span>
                      {#if entry.duration_sec}
                        <span class="badge">{formatDuration(entry.duration_sec)}</span>
                      {/if}
                    {:else}
                      <span class="badge status-err" title={entry.error ?? 'Analysis failed'} use:tutorial={'console.analysis-failed'}>
                        Failed
                      </span>
                    {/if}
                    {#if entry.stem_status === 'Ready'}
                      <button
                        type="button"
                        use:tutorial={'console.song-stems'}
                        class="badge stem-ready-btn"
                        aria-expanded={!!expandedStemPaths[entry.path]}
                        title="Show isolated stem files to drag or add onto decks"
                        onclick={(e) => {
                          e.stopPropagation();
                          toggleExpandedStems(entry.path);
                        }}
                      >
                        Stems {expandedStemPaths[entry.path] ? '▾' : '▸'}
                      </button>
                    {:else if entry.stem_status === 'Splitting' || entry.stem_status === 'Queued'}
                      <span class="badge status-busy" title={entry.stem_stage ?? ''} use:tutorial={'console.stem-progress'}>
                        {entry.stem_progress !== null && entry.stem_progress !== undefined
                          ? `Stems ${Math.round(entry.stem_progress * 100)}%`
                          : 'Stems…'}
                      </span>
                    {:else if entry.status === 'Ready'}
                      <button
                        type="button"
                        use:tutorial={'console.split-stems'}
                        class="badge stem-split-btn"
                        title={entry.stem_error
                          ? `Retry stem split (${entry.stem_error})`
                          : 'Separate into Vocals, Drums, Bass, and Other stems'}
                        onclick={(e) => {
                          e.stopPropagation();
                          void libraryStore.splitTrackStems(entry.path);
                        }}
                      >
                        {entry.stem_status === 'Failed' ? 'Retry Stems' : 'Split Stems'}
                      </button>
                    {/if}
                  </div>
                  {#if entry.stem_status === 'Ready' && expandedStemPaths[entry.path] && entry.stem_files}
                    <div class="lib-stems-drawer" role="list">
                      {#each STEM_META as sm}
                        {@const sp = entry.stem_files?.[sm.kind]}
                        {#if sp}
                          <div
                            use:tutorial={'console.stem-chip'}
                            class="lib-stem-chip"
                            role="listitem"
                            draggable={true}
                            ondragstart={(e) => {
                              e.stopPropagation();
                              if (e.dataTransfer) {
                                e.dataTransfer.setData('application/x-djmix-track-path', sp);
                                e.dataTransfer.setData(
                                  'application/x-djmix-stem-parent',
                                  JSON.stringify({
                                    bpm: entry.bpm,
                                    first_downbeat_sec: entry.first_downbeat_sec,
                                  }),
                                );
                                e.dataTransfer.effectAllowed = 'copy';
                              }
                            }}
                            title={libraryAction
                              ? `${addLabel} the ${sm.label} stem: ${addTitle}`
                              : `Drag ${sm.label} stem onto Timeline or click +${effectiveTargetDeck}`}
                          >
                            <span class="dot" style:background={sm.color}></span>
                            <span class="stem-chip-lbl">{sm.label}</span>
                            <button
                              type="button"
                              class="stem-chip-add tabular"
                              disabled={!projectStore.snapshot}
                              onclick={(e) => {
                                e.stopPropagation();
                                void handleAddStemTrack(entry, sp);
                              }}
                            >
                              {addLabel}
                            </button>
                          </div>
                        {/if}
                      {/each}
                    </div>
                  {/if}
                </div>
                <button
                  type="button"
                  use:tutorial={'console.library-add'}
                  class="lib-add-btn tabular"
                  disabled={!projectStore.snapshot}
                  class:action={!!libraryAction}
                  title={projectStore.snapshot ? addTitle : 'Create or open a .mix project first'}
                  onclick={() => void handleAddLibraryTrack(entry)}
                >
                  {addLabel}
                </button>
              </div>
            {/each}
          </div>
        {/if}
      </section>
    </div>
  {:else}
    <div class="dock-body scroller">
      <!-- 1. Fixed-Slot Selected Clip & Loop Region Card (never jumps!) -->
      <section class="section" use:tutorial={'console.clip'}>
        <div class="sec-title">
          <span>Selected Clip</span>
          <div class="badges">
            {#if (projectStore.snapshot?.compiled.placements.length ?? 0) > 0}
              <button
                type="button"
                class="all-pill tabular"
                aria-pressed={selectionStore.selectedPlacementIds.length > 0 &&
                  selectionStore.selectedPlacementIds.length ===
                    (projectStore.snapshot?.compiled.placements.length ?? 0)}
                use:tutorial={'console.select-all'}
                title={`Select all songs on the timeline (${modKey}A)`}
                onclick={() => projectStore.selectAllPlacements()}
              >
                All ({projectStore.snapshot?.compiled.placements.length ?? 0})
              </button>
            {/if}
            {#if selectionStore.selectedPlacementIds.length === 1 && selectedAsset}
              {#if selectedAsset.beatgrid.key}
                <span class="badge key tabular" use:tutorial={'console.key'}>{selectedAsset.beatgrid.key}</span>
              {/if}
              <span class="badge tabular" use:tutorial={'console.loudness'}>{selectedAsset.integrated_lufs.toFixed(1)} LUFS</span>
            {/if}
          </div>
        </div>

        {#if selectionStore.selectedPlacementIds.length > 1}
          <div class="clip-card" use:tutorial={'console.multi-select'}>
            <div class="clip-top">
              <span class="clip-name tabular">
                {selectionStore.selectedPlacementIds.length} songs selected
              </span>
              <div class="badges">
                <button
                  type="button"
                  class="all-pill"
                  use:tutorial={'console.clear-selection'}
                  title="Clear selection (Esc)"
                  onclick={() => selectionStore.clearPlacementSelection()}
                >
                  Clear
                </button>
                <button
                  type="button"
                  class="del-btn"
                  use:tutorial={'console.remove-clip'}
                  title="Remove all selected songs from timeline (Delete)"
                  onclick={() =>
                    void projectStore.removePlacements([...selectionStore.selectedPlacementIds])}
                >
                  Del All
                </button>
              </div>
            </div>
            <div class="empty-card">
              <p>
                Drag any selected waveform to move all {selectionStore.selectedPlacementIds.length} in
                sync. {modKeyName}+Click songs to add or remove from selection.
              </p>
            </div>
          </div>
        {:else if selectedPlacement && selectedAsset}
          <div class="clip-card">
            <div class="clip-top">
              <span
                class="clip-name tabular"
                title={selectedClipLabel
                  ? `${selectedClipLabel.fullText}\n${selectedAsset.path}`
                  : selectedAsset.path}
              >
                {#if selectedSongColor}
                  <span class="clip-swatch" style:background={selectedSongColor.hex}></span>
                {/if}
                <span class="clip-title-text">{selectedDisplayName}</span>
              </span>
              <span class="clip-meta-badges tabular">
                <span class="badge" title="Current deck playback tempo" use:tutorial={'console.play-bpm'}>{playBpm.toFixed(1)} BPM</span>
                {#if selectedClipLabel?.keyLabel}
                  <span class="badge key" title="Detected musical key" use:tutorial={'console.key'}>{selectedClipLabel.keyLabel}</span>
                {/if}
                <button
                  type="button"
                  class="del-btn"
                  use:tutorial={'console.remove-clip'}
                  title="Remove selected clip from timeline (Delete)"
                  onclick={() => projectStore.removePlacement(selectedPlacement.id)}
                >
                  Del
                </button>
              </span>
            </div>

            <div class="row" use:tutorial={'console.clip-deck'}>
              <span class="lbl">Deck</span>
              <div class="seg-group" role="group" aria-label="Move clip to deck">
                {#each projectStore.snapshot?.compiled.decks ?? ['A', 'B'] as d}
                  <button
                    type="button"
                    class="seg-btn tabular"
                    aria-pressed={selectedPlacement.deck === d}
                    onclick={() => {
                      if (selectedPlacement.deck !== d) {
                        void projectStore.movePlacement(
                          selectedPlacement.id,
                          d,
                          selectedPlacement.set_start_beat,
                        );
                      }
                    }}
                  >
                    {d}
                  </button>
                {/each}
              </div>
            </div>

            <div class="row" use:tutorial={'console.play-bpm'}>
              <span
                class="lbl"
                title="Playback tempo in the mix (time-stretches this song from its File BPM)"
              >
                Play BPM
                <span class="badge tabular">
                  {isManualTempo ? 'Locked' : hasTargetOverride ? 'Override' : 'Master'}
                </span>
              </span>
              <div class="bpm-ctrl">
                <button
                  type="button"
                  class="step-btn tabular"
                  disabled={isManualTempo}
                  title={isManualTempo
                    ? 'Switch Master Tempo to Auto Transitions to vary BPM per song'
                    : 'Shift play BPM down by 1'}
                  onclick={() =>
                    void projectStore.setPlacementTargetBpm(
                      selectedPlacement.id,
                      selectedTargetBpm - 1,
                    )}
                >
                  &minus;1
                </button>
                <input
                  type="number"
                  class="ui-input bpm-input tabular"
                  min="40"
                  max="240"
                  step="0.5"
                  disabled={isManualTempo}
                  value={Number(playBpm.toFixed(2))}
                  aria-label="Selected song playback BPM"
                  onchange={(e) => {
                    const input = e.currentTarget as HTMLInputElement;
                    const val = parseNumberField(input.value);
                    if (val === null) {
                      input.value = String(Number(playBpm.toFixed(2)));
                      return;
                    }
                    void projectStore.setPlacementTargetBpm(selectedPlacement.id, val);
                  }}
                />
                <button
                  type="button"
                  class="step-btn tabular"
                  disabled={isManualTempo}
                  title={isManualTempo
                    ? 'Switch Master Tempo to Auto Transitions to vary BPM per song'
                    : 'Shift play BPM up by 1'}
                  onclick={() =>
                    void projectStore.setPlacementTargetBpm(
                      selectedPlacement.id,
                      selectedTargetBpm + 1,
                    )}
                >
                  +1
                </button>
                {#if !isManualTempo && Math.abs(stretchPct) >= 0.05}
                  <button
                    type="button"
                    class="all-pill tabular"
                    use:tutorial={'console.native'}
                    title="Set Play BPM to match this file's native BPM (1:1 speed)"
                    onclick={() =>
                      void projectStore.setPlacementTargetBpm(selectedPlacement.id, fileBpm)}
                  >
                    Native
                  </button>
                {/if}
                {#if !isManualTempo && hasTargetOverride}
                  <button
                    type="button"
                    class="all-pill"
                    use:tutorial={'console.follow-master'}
                    title="Clear override and follow Master BPM default"
                    onclick={() =>
                      void projectStore.setPlacementTargetBpm(selectedPlacement.id, null)}
                  >
                    Master
                  </button>
                {/if}
              </div>
            </div>

            <div class="row" use:tutorial={'console.file-bpm'}>
              <span
                class="lbl"
                title="Native tempo recorded in the audio file (edit only to fix beat detection; use Play BPM or Master BPM to speed up or slow down)"
              >
                File BPM
                <span class="badge tabular">
                  {Math.abs(stretchPct) < 0.05
                    ? '1:1'
                    : `${stretchPct > 0 ? '+' : ''}${stretchPct.toFixed(1)}%`}
                </span>
              </span>
              <div class="bpm-ctrl">
                <button
                  type="button"
                  class="step-btn tabular"
                  use:tutorial={'console.bpm-halve-double'}
                  title="Halve detected File BPM (fix double-time detection)"
                  onclick={() =>
                    void projectStore.setTrackBpm(selectedPlacement.track_id, fileBpm * 0.5)}
                >
                  &times;&frac12;
                </button>
                <input
                  type="number"
                  class="ui-input bpm-input tabular"
                  min="40"
                  max="240"
                  step="0.5"
                  value={Number(fileBpm.toFixed(2))}
                  aria-label="Selected song native file BPM"
                  onchange={(e) => {
                    const input = e.currentTarget as HTMLInputElement;
                    const val = parseNumberField(input.value);
                    if (val === null) {
                      input.value = String(Number(fileBpm.toFixed(2)));
                      return;
                    }
                    void projectStore.setTrackBpm(selectedPlacement.track_id, val);
                  }}
                />
                <button
                  type="button"
                  class="step-btn tabular"
                  use:tutorial={'console.bpm-halve-double'}
                  title="Double detected File BPM (fix half-time detection)"
                  onclick={() =>
                    void projectStore.setTrackBpm(selectedPlacement.track_id, fileBpm * 2)}
                >
                  &times;2
                </button>
                <button
                  type="button"
                  class="all-pill"
                  use:tutorial={'console.bpm-auto'}
                  title="Restore analyzer-detected native File BPM"
                  onclick={() => void projectStore.resetTrackBpm(selectedPlacement.track_id)}
                >
                  Auto
                </button>
              </div>
            </div>

            <div class="row" use:tutorial={'console.stretch'}>
              <span class="lbl">Stretch</span>
              <div class="seg-group" role="group" aria-label="Pitch stretch mode">
                <button
                  type="button"
                  class="seg-btn"
                  aria-pressed={selectedPlacement.pitch_mode === 'KeyLock'}
                  onclick={() =>
                    projectStore.setPlacementPitchMode(selectedPlacement.id, 'KeyLock')}
                >
                  KeyLock
                </button>
                <button
                  type="button"
                  class="seg-btn"
                  aria-pressed={selectedPlacement.pitch_mode === 'VinylWarp'}
                  onclick={() =>
                    projectStore.setPlacementPitchMode(selectedPlacement.id, 'VinylWarp')}
                >
                  Vinyl
                </button>
              </div>
            </div>

            <div class="action-row">
              <button
                type="button"
                class="ui-btn half"
                disabled={!canSplitSelected}
                use:tutorial={'console.split'}
                title={canSplitSelected
                  ? `Split selected song at playhead (${transportStore.cursorBeat.toFixed(2)}b)`
                  : 'Place playhead inside a single selected clip to split'}
                onclick={(e) => {
                  (e.currentTarget as HTMLButtonElement).blur();
                  void projectStore.splitSelectedAtCursor();
                }}
              >
                Split
              </button>
              <button
                type="button"
                class="ui-btn amber half"
                aria-pressed={selectionStore.loopSelectMode}
                use:tutorial={'console.loop-region'}
                title="Drag across clip waveform to select a region to loop"
                onclick={(e) => {
                  (e.currentTarget as HTMLButtonElement).blur();
                  selectionStore.setLoopSelectMode(!selectionStore.loopSelectMode);
                }}
              >
                Loop Reg
              </button>
            </div>

            {#if selectionStore.loopSelectMode || selectionStore.loopRegion}
              <div class="loop-box" use:tutorial={'console.loop-repeat'}>
                <div class="loop-readout tabular">
                  {#if selectionStore.loopRegion}
                    {(selectionStore.loopRegion.endBeat - selectionStore.loopRegion.startBeat).toFixed(2)}b
                    ({selectionStore.loopRegion.startBeat.toFixed(2)}–{selectionStore.loopRegion.endBeat.toFixed(2)}b)
                  {:else}
                    Drag across clip waveform…
                  {/if}
                </div>
                <div class="loop-controls">
                  <div class="seg-group" role="group" aria-label="Loop repeat presets">
                    {#each [2, 4, 8] as preset}
                      <button
                        type="button"
                        class="seg-btn tabular"
                        aria-pressed={selectionStore.loopCount === preset}
                        onclick={() => selectionStore.setLoopCount(preset)}
                      >
                        &times;{preset}
                      </button>
                    {/each}
                  </div>
                  <input
                    type="number"
                    class="ui-input count-input tabular"
                    min="2"
                    max="64"
                    step="1"
                    bind:value={selectionStore.loopCount}
                    aria-label="Custom loop repeat count"
                  />
                  <button
                    type="button"
                    class="ui-btn primary"
                    disabled={!selectionStore.loopRegion}
                    title="Cut and repeat selected region N times"
                    onclick={(e) => {
                      (e.currentTarget as HTMLButtonElement).blur();
                      void projectStore.applyLoopRegion();
                    }}
                  >
                    Apply
                  </button>
                </div>
              </div>
            {/if}

            <div class="stems-card" use:tutorial={'console.stems'}>
              <div class="row">
                <span class="lbl">
                  Stems
                  {#if selectedStemEntry?.stem_provider}
                    <span class="badge tabular">{selectedStemEntry.stem_provider}</span>
                  {/if}
                </span>
                {#if selectedStemEntry?.stem_status === 'Ready'}
                  <button
                    type="button"
                    class="all-pill"
                    use:tutorial={'console.extract-stems'}
                    title="Replace this clip with 4 aligned stem clips on Decks A–D"
                    onclick={() => void projectStore.extractStemsToDecks(selectedPlacement.id)}
                  >
                    Extract &rarr; A–D
                  </button>
                {:else if selectedStemEntry?.stem_status === 'Splitting' || selectedStemEntry?.stem_status === 'Queued'}
                  <span class="badge status-busy tabular">
                    {selectedStemEntry.stem_progress !== null &&
                    selectedStemEntry.stem_progress !== undefined
                      ? `${Math.round(selectedStemEntry.stem_progress * 100)}%`
                      : 'Queued'}
                  </span>
                {:else}
                  <button
                    type="button"
                    class="ui-btn"
                    use:tutorial={'console.split-stems'}
                    title="Separate this track into Vocals, Drums, Bass, and Other stems (GPU accelerated)"
                    onclick={() => void libraryStore.splitPlacementStems(selectedPlacement.id)}
                  >
                    {selectedStemEntry?.stem_status === 'Failed' ? 'Retry Split' : 'Split Stems'}
                  </button>
                {/if}
              </div>

              {#if selectedStemEntry?.stem_status === 'Splitting' || selectedStemEntry?.stem_status === 'Queued'}
                <div class="lib-progress-bar">
                  <div
                    class="lib-progress-fill stem-fill"
                    style:width={`${Math.round((selectedStemEntry.stem_progress ?? 0.05) * 100)}%`}
                  ></div>
                </div>
                {#if selectedStemEntry.stem_stage}
                  <div class="muted">{selectedStemEntry.stem_stage}</div>
                {/if}
              {:else if selectedStemEntry?.stem_status === 'Failed' && selectedStemEntry.stem_error}
                <div class="badge status-err">{selectedStemEntry.stem_error}</div>
              {:else if selectedStemEntry?.stem_status === 'Ready'}
                {@const autoMuted = projectStore.snapshot
                  ? autoMutedStems(projectStore.snapshot.compiled, selectedPlacement.id)
                  : []}
                <div class="stem-mixer">
                  {#each STEM_META as sm}
                    {@const isMuted = projectStore.clipStemMuted(selectedPlacement.id, sm.kind)}
                    {@const isAuto = autoMuted.includes(sm.kind)}
                    {@const isSoloed =
                      !isMuted &&
                      STEM_META.filter((o) => o.kind !== sm.kind).every((o) =>
                        projectStore.clipStemMuted(selectedPlacement.id, o.kind),
                      )}
                    {@const laneKind = `stem.${sm.kind}` as ManipulationKind}
                    <div class="stem-row">
                      <button
                        type="button"
                        use:tutorial={'console.stem-lane'}
                        class="stem-lane-btn"
                        aria-pressed={projectStore.activeManipulation === laneKind}
                        title={`Edit ${sm.label} automation curve on timeline`}
                        onclick={() => {
                          projectStore.activeManipulation =
                            projectStore.activeManipulation === laneKind ? 'all' : laneKind;
                        }}
                      >
                        <span class="dot" style:background={sm.color}></span>
                        <span>{sm.label}</span>
                      </button>
                      <div class="stem-btns">
                        <button
                          type="button"
                          use:tutorial={'console.stem-mute'}
                          class="stem-ms-btn mute"
                          aria-pressed={isMuted}
                          class:auto={isAuto}
                          title={isAuto
                            ? `${sm.label} is muted automatically under the one stem effect. Click to unmute`
                            : isMuted
                              ? `Unmute ${sm.label}`
                              : `Mute ${sm.label}`}
                          onclick={() =>
                            void projectStore.setClipStemMute(
                              selectedPlacement.id,
                              sm.kind,
                              !isMuted,
                            )}
                        >
                          M
                        </button>
                        <button
                          type="button"
                          use:tutorial={'console.stem-solo'}
                          class="stem-ms-btn solo"
                          aria-pressed={isSoloed}
                          title={isSoloed ? `Unsolo ${sm.label}` : `Solo ${sm.label}`}
                          onclick={() =>
                            void projectStore.toggleClipStemSolo(selectedPlacement.id, sm.kind)}
                        >
                          S
                        </button>
                      </div>
                    </div>
                  {/each}
                </div>
                <div class="muted stem-hint">
                  {autoMuted.length > 0
                    ? 'Muted while the one stem effect plays. Give another stem an effect to bring them back.'
                    : 'An effect on just one stem mutes the others under it.'}
                </div>
              {/if}
            </div>
          </div>
        {:else}
          <div class="empty-card">
            {#if selectionStore.loopSelectMode}
              <p class="amber-hint">Loop Region active — drag across any song waveform to highlight a region.</p>
              <button
                type="button"
                class="ui-btn"
                use:tutorial={'console.loop-region'}
                onclick={() => selectionStore.setLoopSelectMode(false)}
              >
                Exit Loop Tool (Esc)
              </button>
            {:else}
              <p>
                Click a clip to inspect, {modKeyName}+Click to multi-select, or {modKey}A to select all and
                move in sync.
              </p>
              <button
                type="button"
                use:tutorial={'console.loop-region'}
                class="ui-btn amber"
                disabled={!projectStore.snapshot}
                aria-pressed={selectionStore.loopSelectMode}
                onclick={(e) => {
                  (e.currentTarget as HTMLButtonElement).blur();
                  selectionStore.setLoopSelectMode(true);
                }}
              >
                Loop Region Tool
              </button>
            {/if}
          </div>
        {/if}
      </section>

      <!-- 2. Master Tempo & Auto BPM Transitions -->
      <section class="section" use:tutorial={'console.master-tempo'}>
        <div class="sec-title">
          <span>Master Tempo</span>
        </div>
        <div class="row" use:tutorial={'console.master-bpm'}>
          <span class="lbl">Default BPM</span>
          <div class="bpm-ctrl">
            <button
              type="button"
              class="step-btn tabular"
              disabled={!projectStore.snapshot}
              title="Shift master BPM down by 1"
              onclick={() => void projectStore.setMasterBpm(masterBpm - 1)}
            >
              &minus;1
            </button>
            <input
              type="number"
              class="ui-input bpm-input tabular"
              min="40"
              max="240"
              step="0.5"
              disabled={!projectStore.snapshot}
              bind:value={manualBpmInput}
              aria-label="Master default BPM"
              onfocus={() => (editingManualBpm = true)}
              onblur={() => {
                editingManualBpm = false;
                if (parseNumberField(String(manualBpmInput)) === null) {
                  manualBpmInput = String(Number(masterBpm.toFixed(2)));
                }
              }}
              onchange={() => {
                editingManualBpm = false;
                const val = parseNumberField(String(manualBpmInput));
                if (val === null) {
                  manualBpmInput = String(Number(masterBpm.toFixed(2)));
                  return;
                }
                void projectStore.setMasterBpm(val);
              }}
            />
            <button
              type="button"
              class="step-btn tabular"
              disabled={!projectStore.snapshot}
              title="Shift master BPM up by 1"
              onclick={() => void projectStore.setMasterBpm(masterBpm + 1)}
            >
              +1
            </button>
          </div>
        </div>
        <div class="seg-group" role="group" aria-label="Mix tempo mode">
          <button
            type="button"
            class="seg-btn"
            disabled={!projectStore.snapshot}
            aria-pressed={!isManualTempo}
            use:tutorial={'console.tempo-auto'}
            title="Master sets default BPM; songs with Target BPM overrides auto-transition. Replaces any scripted tempo ramps."
            onclick={() => projectStore.setTempoMode(null)}
          >
            Auto Transitions
          </button>
          <button
            type="button"
            class="seg-btn"
            disabled={!projectStore.snapshot}
            aria-pressed={isManualTempo}
            use:tutorial={'console.tempo-lock'}
            title="Lock the entire mix flat to Master BPM (ignores per-song overrides). Replaces any scripted tempo ramps."
            onclick={() => {
              const bpmVal = Number(masterBpm.toFixed(2));
              manualBpmInput = String(bpmVal);
              void projectStore.setTempoMode(bpmVal);
            }}
          >
            Lock All
          </button>
        </div>
      </section>

      <!-- 3. Categorized Automation Matrix & Keyframe Inspector -->
      <section class="section no-border" use:tutorial={'console.automation'}>
        <div class="sec-title">
          <span>Automation</span>
          <button
            type="button"
            class="all-pill tabular"
            use:tutorial={'console.all-active'}
            aria-pressed={projectStore.activeManipulation === 'all'}
            onclick={() => selectManipulation('all')}
          >
            All Active ({activeCurveCount})
          </button>
        </div>

        <!-- Permanent Effect Controls box: always present, populated by the selected effect -->
        <div class="fx-box" aria-label="Effect controls" role="group" use:tutorial={'console.fx-box'}>
          <div class="fx-box-head">
            <span class="fx-box-title">Effect Controls</span>
            {#if activeSpec}
              <span class="fx-box-name" style:color={activeSpec.pointColor}>{activeSpec.shortLabel}</span>
              <button
                type="button"
                use:tutorial={'console.fx-deselect'}
                class="fx-deselect"
                title="Deselect effect (Esc): clicks select and move songs again"
                aria-label={`Deselect ${activeSpec.label}`}
                onclick={() => projectStore.deselectEffect()}
              >
                ×
              </button>
            {/if}
          </div>
          {#if !activeSpec}
            <p class="fx-empty">
              Select an effect below to draw it and edit its settings; Esc or clicking it again
              deselects it. Shift+drag across the lanes to clear the effects inside a window.
            </p>
          {:else if activeSpec.kind === 'pitch.shift'}
            {@const step = keyshiftStep()}
            <div class="fx-ctl tabular" use:tutorial={'console.keyshift-amount'}>
              <div class="row">
                <span class="lbl">Shift</span>
                <span class="fx-val">{formatSemitones(keyshiftStore.amount)}</span>
              </div>
              <div class="bpm-ctrl">
                <button
                  type="button"
                  class="step-btn tabular"
                  title="One step down"
                  disabled={keyshiftStore.amount <= -KEYSHIFT_MAX}
                  onclick={() => keyshiftStore.setAmount(keyshiftStore.amount - step)}
                >
                  &minus;
                </button>
                <input
                  type="number"
                  class="ui-input bpm-input tabular"
                  min={-KEYSHIFT_MAX}
                  max={KEYSHIFT_MAX}
                  {step}
                  value={keyshiftStore.amount}
                  aria-label="Keyshift amount in semitones"
                  onchange={(e) => {
                    const input = e.currentTarget as HTMLInputElement;
                    const val = parseNumberField(input.value);
                    if (val !== null) keyshiftStore.setAmount(val);
                    input.value = String(keyshiftStore.amount);
                  }}
                />
                <button
                  type="button"
                  class="step-btn tabular"
                  title="One step up"
                  disabled={keyshiftStore.amount >= KEYSHIFT_MAX}
                  onclick={() => keyshiftStore.setAmount(keyshiftStore.amount + step)}
                >
                  +
                </button>
              </div>
              <div class="seg-group keyshift-presets" role="group" aria-label="Shift presets">
                {#each KEYSHIFT_PRESETS as pre}
                  <button
                    type="button"
                    class="seg-btn tabular"
                    aria-pressed={Math.abs(keyshiftStore.amount - pre) < 0.005}
                    title={`Shift: ${formatSemitones(pre)}`}
                    onclick={() => keyshiftStore.setAmount(pre)}
                  >
                    {pre > 0 ? `+${pre}` : `${pre}`}
                  </button>
                {/each}
              </div>
              <div class="keyshift-apply" use:tutorial={'console.keyshift-apply'}>
                <button
                  type="button"
                  class="ui-btn"
                  disabled={!selectedPlacement}
                  title={selectedPlacement
                    ? `Shift all of ${selectedDisplayName} by ${formatSemitones(keyshiftStore.amount)}, replacing its keyshift`
                    : 'Select a song first'}
                  onclick={() => void shiftWholeSong(keyshiftStore.amount)}
                >
                  Whole song
                </button>
                <button
                  type="button"
                  class="ui-btn"
                  disabled={playheadInSelected === null}
                  title={playheadInSelected !== null
                    ? `Add a ${formatSemitones(keyshiftStore.amount)} point at the playhead`
                    : 'Select a song and put the playhead inside it'}
                  onclick={() => void addKeyshiftAtPlayhead()}
                >
                  At playhead
                </button>
                <button
                  type="button"
                  class="ui-btn"
                  disabled={!selectedPlacement}
                  title={selectedPlacement ? `Remove all keyshift from ${selectedDisplayName}` : 'Select a song first'}
                  onclick={() => void shiftWholeSong(0)}
                >
                  Reset
                </button>
              </div>
            </div>
            <div class="fx-ctl" use:tutorial={'console.keyshift-snap'}>
              <div class="row">
                <span class="lbl">Snap points to</span>
              </div>
              <div class="seg-group" role="group" aria-label="Keyshift snap">
                {#each KEYSHIFT_SNAPS as opt (opt.value)}
                  <button
                    type="button"
                    class="seg-btn"
                    aria-pressed={keyshiftStore.snap === opt.value}
                    title={opt.title}
                    onclick={() => keyshiftStore.setSnap(opt.value)}
                  >
                    {opt.label}
                  </button>
                {/each}
              </div>
            </div>
            <div class="fx-ctl" use:tutorial={'console.keyshift-motion'}>
              <div class="row">
                <span class="lbl">Between points</span>
                {#if selectedPlacement && selectedKeyshiftMotion}
                  <span class="lbl muted">this song {selectedKeyshiftMotion === 'jump' ? 'jumps' : 'glides'}</span>
                {/if}
              </div>
              <div class="seg-group" role="group" aria-label="Keyshift motion">
                <button
                  type="button"
                  class="seg-btn"
                  aria-pressed={keyshiftStore.motion === 'glide'}
                  title="Pitch slides from one point to the next"
                  onclick={() => void chooseKeyshiftMotion('glide')}
                >
                  Glide
                </button>
                <button
                  type="button"
                  class="seg-btn"
                  aria-pressed={keyshiftStore.motion === 'jump'}
                  title="Pitch holds its key, then jumps at the next point"
                  onclick={() => void chooseKeyshiftMotion('jump')}
                >
                  Jump
                </button>
              </div>
            </div>
          {:else if effectControls.length === 0}
            <p class="fx-empty">
              {activeSpec.label} has no extra settings — draw its curve on the timeline.
            </p>
          {:else}
            {#each effectControls as ctl (ctl.key)}
              {@const cur = fxValue(ctl)}
              <div class="fx-ctl tabular" use:tutorial={'console.fx-setting'}>
                <div class="row">
                  <span class="lbl">{ctl.label}</span>
                  <span class="fx-val">{ctl.format(cur)}</span>
                </div>
                {#if !ctl.choices}
                <input
                  type="range"
                  class="fx-slider"
                  min={ctl.min}
                  max={ctl.max}
                  step={ctl.step}
                  value={cur}
                  disabled={!projectStore.snapshot}
                  aria-label={ctl.label}
                  oninput={(e) => (fxDraft[ctl.key] = Number((e.currentTarget as HTMLInputElement).value))}
                  onchange={(e) => commitFx(ctl, Number((e.currentTarget as HTMLInputElement).value))}
                />
                {/if}
                {#if ctl.presets}
                  <div class="seg-group" role="group" aria-label={`${ctl.label} presets`}>
                    {#each ctl.presets as pre}
                      <button
                        type="button"
                        class="seg-btn tabular"
                        disabled={!projectStore.snapshot}
                        aria-pressed={Math.abs(cur - pre.value) < 0.01}
                        title={ctl.choices ? `${ctl.label}: ${ctl.format(pre.value)}` : `${ctl.label}: ${pre.value}`}
                        onclick={() => commitFx(ctl, pre.value)}
                      >
                        {pre.label}
                      </button>
                    {/each}
                  </div>
                {/if}
              </div>
            {/each}
          {/if}

          <div class="fx-clear-box" use:tutorial={'console.fx-clear'}>
            {#if selectedPlacement}
              <div class="fx-clear-track" title={`Target track: ${selectedDisplayName} (Deck ${selectedPlacement.deck})`}>
                {#if selectedSongColor}
                  <span class="clip-swatch" style:background={selectedSongColor.hex}></span>
                {/if}
                <span class="clip-title-text">{selectedDisplayName}</span>
                <span class="badge tabular">Deck {selectedPlacement.deck}</span>
              </div>
              <div class="fx-clear-row">
                {#if activeSpec}
                  <button
                    type="button"
                    class="del-btn half"
                    disabled={!activeSpecEffectSel}
                    title={activeSpecEffectSel
                      ? `Clear all ${activeSpec.label} keyframes on ${selectedDisplayName} only`
                      : `No ${activeSpec.label} on ${selectedDisplayName}`}
                    onclick={() => void clearSelectedSongEffect()}
                  >
                    Clear {activeSpec.shortLabel}
                  </button>
                {:else}
                  <select
                    class="ui-input fx-select"
                    aria-label="Effect to clear from selected track"
                    disabled={songClearEntries.length === 0}
                    bind:value={clearSongSpecKind}
                  >
                    {#if songClearEntries.length === 0}
                      <option value="">No FX on track</option>
                    {:else}
                      {#each songClearEntries as entry (entry.spec.kind)}
                        <option value={entry.spec.kind}>
                          {entry.spec.shortLabel} ({entry.selection.keyframes.size})
                        </option>
                      {/each}
                    {/if}
                  </select>
                  <button
                    type="button"
                    class="del-btn"
                    disabled={!selectedSongClearEntry}
                    title={selectedSongClearEntry
                      ? `Clear all ${selectedSongClearEntry.spec.label} keyframes on ${selectedDisplayName} only`
                      : 'No matching effect on this track'}
                    onclick={() => void clearSelectedSongEffect()}
                  >
                    Clear FX
                  </button>
                {/if}
                <button
                  type="button"
                  class="del-btn"
                  use:tutorial={'console.fx-clear-all'}
                  disabled={!songAllEffectsSel}
                  title={songAllEffectsSel
                    ? `Clear all effects on ${selectedDisplayName} (Deck ${selectedPlacement.deck}) only`
                    : 'This track has no effects'}
                  onclick={() => void clearAllSelectedSongEffects()}
                >
                  Clear All
                </button>
              </div>
            {:else}
              <span class="fx-clear-hint">Select a track to clear its effects.</span>
            {/if}
          </div>
        </div>

        {#each MANIP_CATEGORIES as cat}
          <div class="cat-lbl" use:tutorial={CATEGORY_TUTORIAL[cat]}>{cat}</div>
          <div class="pill-grid" use:tutorial={CATEGORY_TUTORIAL[cat]}>
            {#each MANIP_SPECS.filter((s) => s.category === cat) as spec}
              {@const count = keyframeCountForSpec(spec)}
              <button
                type="button"
                class="param-pill"
                class:has-pts={count > 0}
                aria-pressed={projectStore.activeManipulation === spec.kind}
                title={projectStore.activeManipulation === spec.kind
                  ? `${spec.label}: click again (or Esc) to deselect`
                  : `${spec.label} (${spec.rangeLabel}, Default: ${spec.defaultLabel})`}
                onclick={() => selectManipulation(spec.kind)}
              >
                <span class="param-left">
                  <span
                    class="dot"
                    class:hollow={count === 0}
                    style:background={count > 0 ? spec.color : 'transparent'}
                    style:border-color={spec.color}
                  ></span>
                  <span class="param-name">{spec.shortLabel}</span>
                </span>
                {#if count > 0}
                  <span class="pt-count tabular">{count}</span>
                {/if}
              </button>
            {/each}
          </div>
        {/each}

        <!-- Parameter / Selected Keyframe Footer -->
        <div
          class="kf-footer tabular"
          use:tutorial={uiStore.selectedKeyframe && selectedKfSpec
            ? 'console.keyframe'
            : activeSpec
              ? 'console.effect-info'
              : 'console.automation'}
        >
          {#if uiStore.selectedKeyframe && selectedKfSpec}
            <div class="row">
              <span style:color={selectedKfSpec.pointColor}>
                {selectedKfSpec.shortLabel} ({uiStore.selectedKeyframe.deckId})
              </span>
              <button type="button" class="del-btn" onclick={deleteSelectedKf}>
                Delete Pt
              </button>
            </div>
            <div class="row">
              <span>Val: {selectedKfSpec.formatDisplay(uiStore.selectedKeyframe.value)}</span>
              <label class="beat-edit">
                @
                <input
                  type="number"
                  class="ui-input beat-input tabular"
                  min={selectedKfSong ? Number(selectedKfSong.set_start_beat.toFixed(4)) : 0}
                  max={selectedKfSong
                    ? Number((selectedKfSong.set_start_beat + selectedKfSong.duration_beats).toFixed(4))
                    : undefined}
                  step="0.25"
                  value={Number(uiStore.selectedKeyframe.beat.toFixed(4))}
                  onchange={(e) => {
                    const input = e.currentTarget as HTMLInputElement;
                    const val = parseNumberField(input.value);
                    if (val === null) {
                      input.value = String(Number(uiStore.selectedKeyframe!.beat.toFixed(4)));
                      return;
                    }
                    void updateSelectedKfBeat(val);
                  }}
                />
                b
              </label>
            </div>
          {:else if activeSpec}
            <div class="row">
              <span style:color={activeSpec.pointColor}>{activeSpec.label}</span>
              <span class="muted">{activeSpec.rangeLabel}</span>
            </div>
            <div class="muted">
              No-effect default: {activeSpec.defaultLabel}. Click lane twice to draw first ramp.
            </div>
          {:else}
            <div class="muted">
              Showing all active curves. Select a parameter above to add new points.
            </div>
          {/if}
        </div>
      </section>
    </div>
  {/if}
</aside>

<style>
  .dock {
    width: 240px;
    max-width: 60vw;
    flex-shrink: 0;
    background: var(--bg-panel);
    border-right: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
    user-select: none;
  }

  @media (prefers-reduced-motion: no-preference) {
    .dock {
      transition: width 120ms ease-out;
    }
  }

  .dock.collapsed {
    width: 36px;
    overflow: hidden;
  }

  .dock.resizing {
    transition: none;
  }

  .dock-header {
    height: 26px;
    flex-shrink: 0;
    padding: 0 8px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-secondary);
  }

  .collapse-btn {
    background: transparent;
    border: 1px solid transparent;
    border-radius: 3px;
    color: var(--text-secondary);
    cursor: pointer;
    padding: 1px 5px;
    font-size: 12px;
  }

  @media (hover: hover) {
    .collapse-btn:hover {
      background: var(--bg-control);
      color: var(--text-primary);
    }
  }

  .rail-icons {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 6px;
    padding: 8px 3px;
  }

  .rail-btn {
    width: 28px;
    height: 26px;
    padding: 0;
    font-size: 9px;
    font-weight: 600;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .dock-body {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow-y: auto;
    overflow-x: hidden;
  }

  .dock-body.library-body {
    overflow: hidden;
  }

  .lib-top-panel {
    flex-shrink: 0;
  }

  .section {
    padding: 9px 10px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .section.no-border {
    border-bottom: none;
  }

  .sec-title {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-secondary);
  }

  .badges {
    display: flex;
    gap: 4px;
  }

  .badge {
    font-size: 10px;
    padding: 1px 5px;
    border-radius: 3px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    color: var(--text-secondary);
    text-transform: none;
    letter-spacing: 0;
  }

  .badge.key {
    color: var(--accent-success);
    border-color: rgba(52, 211, 153, 0.35);
  }

  .clip-card,
  .empty-card {
    min-height: 162px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    padding: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .empty-card {
    border-style: dashed;
    justify-content: center;
    align-items: stretch;
    text-align: center;
    color: var(--text-muted);
    font-size: 11px;
    line-height: 1.35;
  }

  .empty-card p {
    margin: 0 0 4px 0;
  }

  .amber-hint {
    color: #fde68a;
  }

  .clip-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }

  .clip-name {
    display: flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    flex: 1;
    font-size: 11px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .clip-meta-badges {
    display: flex;
    align-items: center;
    gap: 4px;
    flex-shrink: 0;
  }

  .clip-swatch {
    width: 8px;
    height: 8px;
    border-radius: 2px;
    flex-shrink: 0;
  }

  .clip-title-text {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .del-btn {
    height: 20px;
    padding: 0 6px;
    font-size: 10px;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  @media (hover: hover) {
    .del-btn:hover {
      border-color: var(--accent-danger);
      color: var(--accent-danger);
    }
  }

  .row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }

  .lbl {
    font-size: 11px;
    color: var(--text-secondary);
  }

  .bpm-ctrl {
    display: flex;
    align-items: center;
    gap: 3px;
  }

  .step-btn {
    height: 23px;
    padding: 0 5px;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    color: var(--text-secondary);
    font-size: 10px;
    cursor: pointer;
  }

  .step-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .bpm-input {
    width: 64px;
    height: 23px;
    text-align: right;
  }

  .seg-group {
    display: flex;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    padding: 1px;
    gap: 1px;
  }

  .seg-btn {
    flex: 1;
    min-width: 24px;
    height: 21px;
    padding: 0 6px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 3px;
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .seg-btn[aria-pressed='true'] {
    background: var(--bg-control);
    border-color: var(--border-strong);
    color: var(--text-primary);
    font-weight: 500;
  }

  .seg-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .action-row {
    display: flex;
    gap: 5px;
  }

  .fx-clear-box {
    margin-top: 2px;
    padding-top: 6px;
    border-top: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .fx-clear-track {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
    font-size: 10px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .fx-clear-track .badge {
    margin-left: auto;
    flex-shrink: 0;
  }

  .fx-clear-hint {
    font-size: 10px;
    color: var(--text-muted);
  }

  .fx-clear-row {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .fx-select {
    flex: 1;
    min-width: 0;
    height: 21px;
    padding: 0 4px;
    font-size: 10px;
  }

  .del-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  @media (hover: hover) {
    .del-btn:disabled:hover {
      border-color: var(--border-strong);
      color: var(--text-secondary);
    }
  }

  .half {
    flex: 1;
    font-size: 11px;
    padding: 0 6px;
  }

  .loop-box {
    border-top: 1px solid var(--border-subtle);
    padding-top: 5px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .loop-readout {
    font-size: 10px;
    color: #fde68a;
  }

  .loop-controls {
    display: flex;
    align-items: center;
    gap: 4px;
  }

  .count-input {
    width: 46px;
    height: 23px;
    padding: 0 4px;
    text-align: center;
  }

  .all-pill {
    height: 20px;
    padding: 0 6px;
    font-size: 10px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 3px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .all-pill[aria-pressed='true'] {
    background: rgba(37, 99, 235, 0.22);
    border-color: var(--accent-bright);
    color: var(--text-primary);
  }

  .cat-lbl {
    font-size: 9px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--text-muted);
    margin-top: 2px;
  }

  .pill-grid {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 4px;
  }

  .param-pill {
    height: 23px;
    padding: 0 6px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 4px;
    min-width: 0;
  }

  .param-pill.has-pts {
    background: #17171d;
    color: var(--text-primary);
    border-color: var(--border-strong);
  }

  .param-pill[aria-pressed='true'] {
    background: rgba(37, 99, 235, 0.24);
    border-color: var(--accent-bright);
    color: #ffffff;
  }

  .param-left {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }

  .param-name {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    border: 1.5px solid transparent;
    flex-shrink: 0;
  }

  .pt-count {
    font-size: 9px;
    color: var(--text-muted);
  }

  .kf-footer {
    margin-top: 4px;
    padding: 6px 7px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    font-size: 10px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    line-height: 1.35;
  }

  .fx-box {
    margin: 2px 0 4px 0;
    padding: 7px 8px;
    min-height: 118px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-strong);
    border-radius: 4px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .fx-box-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-secondary);
  }

  .fx-box-name {
    margin-left: auto;
    text-transform: none;
    letter-spacing: 0;
    font-size: 11px;
  }

  /* Small enough not to change the header row's height. */
  .fx-deselect {
    margin-left: 6px;
    width: 16px;
    height: 16px;
    padding: 0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: 13px;
    line-height: 1;
    color: var(--text-muted);
    background: transparent;
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    cursor: pointer;
  }

  .fx-deselect:hover {
    color: var(--text-primary);
    background: var(--bg-control-hover);
  }

  .fx-empty {
    margin: auto 0;
    text-align: center;
    font-size: 11px;
    line-height: 1.35;
    color: var(--text-muted);
  }

  .fx-ctl {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .fx-val {
    font-size: 11px;
    color: var(--accent-bright);
  }

  .keyshift-presets .seg-btn {
    min-width: 0;
    padding: 0 2px;
    font-size: 10px;
  }

  .keyshift-apply {
    display: flex;
    gap: 4px;
  }

  .keyshift-apply .ui-btn {
    flex: 1;
    min-width: 0;
    padding: 0 4px;
    font-size: 11px;
  }

  .fx-slider {
    width: 100%;
    cursor: pointer;
    accent-color: #3b82f6;
  }

  .muted {
    color: var(--text-muted);
  }

  .beat-edit {
    display: inline-flex;
    align-items: center;
    gap: 3px;
  }

  .beat-input {
    width: 62px;
    height: 20px;
    padding: 0 4px;
    font-size: 10px;
    text-align: right;
  }

  .dock-tabs {
    display: flex;
    align-items: center;
    gap: 2px;
    min-width: 0;
  }

  .dock-tab {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 22px;
    padding: 0 7px;
    border-radius: 3px;
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-muted);
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.04em;
    text-transform: uppercase;
    cursor: pointer;
  }

  .dock-tab[aria-selected='true'] {
    background: var(--bg-control);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .lib-dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: var(--accent-primary);
  }

  .lib-action {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 6px 8px;
    border-radius: 4px;
    background: color-mix(in srgb, var(--accent-primary) 14%, var(--bg-canvas));
    border: 1px solid color-mix(in srgb, var(--accent-primary) 55%, transparent);
  }

  .lib-action-text {
    flex: 1;
    font-size: 11px;
    line-height: 1.35;
  }

  .lib-add-btn.action {
    border-color: var(--accent-primary);
    color: var(--accent-primary);
  }

  .lib-progress {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: 6px 7px;
    border-radius: 4px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
  }

  .lib-progress-head {
    display: flex;
    justify-content: space-between;
    gap: 6px;
    font-size: 10px;
    color: var(--text-secondary);
  }

  .lib-progress-head > span:first-child {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lib-progress-bar {
    height: 4px;
    border-radius: 999px;
    background: var(--bg-control);
    overflow: hidden;
  }

  .lib-progress-fill {
    height: 100%;
    background: var(--accent-primary);
    transition: width 150ms ease;
  }

  .lib-filter-row {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .lib-search {
    width: 100%;
    height: 24px;
    font-size: 11px;
  }

  .lib-sort {
    display: flex;
    gap: 4px;
  }

  .lib-sort .all-pill[aria-pressed='true'] {
    background: var(--accent-primary);
    border-color: var(--accent-primary);
    color: #fff;
  }

  .lib-tree-section {
    flex-shrink: 0;
    padding-top: 4px;
    padding-bottom: 4px;
  }

  .tree-toggle {
    display: flex;
    gap: 4px;
    width: 100%;
    border: none;
    background: none;
    color: var(--text-secondary);
    cursor: pointer;
    font: inherit;
    font-size: 11px;
    text-align: left;
    padding: 2px 0;
    white-space: nowrap;
  }

  .tree-where {
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .lib-tree {
    max-height: 240px;
    overflow-y: auto;
    margin: 0 -6px;
  }

  .lib-list-wrap {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    overflow-x: hidden;
  }

  .lib-empty {
    min-height: 96px;
    font-size: 11px;
    color: var(--text-muted);
    line-height: 1.4;
  }

  .lib-list {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .lib-item {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 6px 7px;
    border-radius: 4px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    cursor: grab;
  }

  .lib-item:hover {
    border-color: var(--border-strong);
  }

  .lib-meta {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .lib-title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 4px;
  }

  .lib-title {
    font-size: 11px;
    font-weight: 500;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lib-artist {
    font-size: 10px;
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .lib-badges {
    display: flex;
    flex-wrap: wrap;
    gap: 3px;
    margin-top: 2px;
  }

  .badge.status-busy {
    color: var(--accent-primary);
    border-color: rgba(59, 130, 246, 0.4);
  }

  .badge.status-err {
    color: var(--accent-danger);
    border-color: rgba(248, 113, 113, 0.4);
  }

  .lib-rm {
    opacity: 0;
    padding: 0 3px;
    background: transparent;
    border: none;
    color: var(--text-muted);
    font-size: 12px;
    line-height: 1;
    cursor: pointer;
  }

  .lib-item:hover .lib-rm,
  .lib-rm:focus-visible {
    opacity: 1;
  }

  .lib-rm:hover {
    color: var(--accent-danger);
  }

  .lib-add-btn {
    flex-shrink: 0;
    height: 24px;
    padding: 0 7px;
    border-radius: 4px;
    border: 1px solid var(--border-strong);
    background: var(--bg-control);
    color: var(--text-primary);
    font-size: 11px;
    font-weight: 600;
    cursor: pointer;
  }

  .lib-add-btn:hover:not(:disabled) {
    background: var(--accent-primary);
    border-color: var(--accent-primary);
    color: #fff;
  }

  .lib-add-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .lib-progress-fill.stem-fill {
    background: #ec4899;
  }

  .stem-ready-btn,
  .stem-split-btn {
    cursor: pointer;
    font-family: inherit;
  }

  .stem-ready-btn {
    color: #f472b6;
    border-color: rgba(236, 72, 153, 0.45);
  }

  .stem-split-btn:hover,
  .stem-ready-btn:hover {
    border-color: var(--accent-primary);
    color: var(--text-primary);
  }

  .lib-stems-drawer {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 4px;
    margin-top: 4px;
    padding-top: 4px;
    border-top: 1px dashed var(--border-subtle);
  }

  .lib-stem-chip {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 2px 4px;
    border-radius: 3px;
    background: var(--bg-panel);
    border: 1px solid var(--border-subtle);
    font-size: 10px;
    cursor: grab;
  }

  .stem-chip-lbl {
    flex: 1;
    color: var(--text-primary);
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .stem-chip-add {
    padding: 0 4px;
    height: 16px;
    border-radius: 2px;
    border: 1px solid var(--border-strong);
    background: var(--bg-control);
    color: var(--text-secondary);
    font-size: 9px;
    cursor: pointer;
  }

  .stem-chip-add:hover:not(:disabled) {
    background: var(--accent-primary);
    border-color: var(--accent-primary);
    color: #fff;
  }

  .stems-card {
    border-top: 1px solid var(--border-subtle);
    padding-top: 6px;
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  .stem-mixer {
    display: flex;
    flex-direction: column;
    gap: 3px;
  }

  .stem-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }

  .stem-lane-btn {
    flex: 1;
    display: flex;
    align-items: center;
    gap: 5px;
    height: 21px;
    padding: 0 6px;
    border-radius: 3px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-panel);
    color: var(--text-primary);
    font-size: 10px;
    cursor: pointer;
    text-align: left;
  }

  .stem-lane-btn[aria-pressed='true'] {
    border-color: var(--accent-bright);
    background: rgba(37, 99, 235, 0.22);
  }

  .stem-btns {
    display: flex;
    gap: 3px;
  }

  .stem-ms-btn {
    width: 21px;
    height: 21px;
    padding: 0;
    border-radius: 3px;
    border: 1px solid var(--border-strong);
    background: var(--bg-panel);
    color: var(--text-secondary);
    font-size: 10px;
    font-weight: 700;
    cursor: pointer;
  }

  .stem-ms-btn.mute[aria-pressed='true'] {
    background: rgba(239, 68, 68, 0.25);
    border-color: #f87171;
    color: #fecaca;
  }

  /* Muted by the one-stem rule: dashed, so it reads as automatic. */
  .stem-ms-btn.mute.auto[aria-pressed='true'] {
    border-style: dashed;
    background: rgba(239, 68, 68, 0.12);
  }

  .stem-hint {
    margin-top: 4px;
    font-size: 10px;
  }

  .stem-ms-btn.solo[aria-pressed='true'] {
    background: rgba(245, 158, 11, 0.25);
    border-color: #fbbf24;
    color: #fde68a;
  }
</style>
