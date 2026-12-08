<script lang="ts">
  import { DEFAULT_SONG_COLOR, buildSongColorMap } from '../lib/songColors';
  import { formatDeckClipLabel } from '../lib/trackLabel';
  import { projectStore } from '../stores/project.svelte';
  import { selectionStore } from '../stores/selection.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { libraryStore } from '../stores/library.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import { tutorial } from '../tutorials/tutorial.ts';

  let trenchEl = $state<HTMLDivElement | null>(null);
  let dragMode = $state<
    | {
        kind: 'pan' | 'left' | 'right';
        startX: number;
        origStart: number;
        origVis: number;
      }
    | null
  >(null);

  const decks = $derived(projectStore.snapshot?.compiled.decks ?? ['A', 'B']);
  const songColors = $derived(buildSongColorMap(projectStore.snapshot?.compiled));
  const maxBeats = $derived(Math.max(1, uiStore.totalBeats()));

  const lensLeftPct = $derived(Math.min(100, Math.max(0, (uiStore.viewStartBeat / maxBeats) * 100)));
  const lensWidthPct = $derived(
    Math.min(100 - lensLeftPct, Math.max(1.5, (uiStore.visibleBeats / maxBeats) * 100)),
  );
  const playheadPct = $derived(
    Math.min(100, Math.max(0, (transportStore.cursorBeat / maxBeats) * 100)),
  );

  function handleTrenchPointerDown(e: PointerEvent) {
    if (!trenchEl) return;
    trenchEl.setPointerCapture(e.pointerId);
    uiStore.followPlayhead = false;

    const rect = trenchEl.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const w = Math.max(1, rect.width);
    const lensX0 = (uiStore.viewStartBeat / maxBeats) * w;
    const lensX1 = ((uiStore.viewStartBeat + uiStore.visibleBeats) / maxBeats) * w;

    if (Math.abs(x - lensX0) <= 6) {
      dragMode = {
        kind: 'left',
        startX: x,
        origStart: uiStore.viewStartBeat,
        origVis: uiStore.visibleBeats,
      };
    } else if (Math.abs(x - lensX1) <= 6) {
      dragMode = {
        kind: 'right',
        startX: x,
        origStart: uiStore.viewStartBeat,
        origVis: uiStore.visibleBeats,
      };
    } else if (x >= lensX0 && x <= lensX1) {
      dragMode = {
        kind: 'pan',
        startX: x,
        origStart: uiStore.viewStartBeat,
        origVis: uiStore.visibleBeats,
      };
    } else {
      const clickedBeat = (x / w) * maxBeats;
      uiStore.viewStartBeat = clickedBeat - uiStore.visibleBeats * 0.5;
      uiStore.clampViewport();
      dragMode = {
        kind: 'pan',
        startX: x,
        origStart: uiStore.viewStartBeat,
        origVis: uiStore.visibleBeats,
      };
    }
  }

  function handleTrenchPointerMove(e: PointerEvent) {
    if (!dragMode || !trenchEl) return;
    const rect = trenchEl.getBoundingClientRect();
    const w = Math.max(1, rect.width);
    const dxBeats = ((e.clientX - rect.left - dragMode.startX) / w) * maxBeats;

    if (dragMode.kind === 'pan') {
      uiStore.viewStartBeat = dragMode.origStart + dxBeats;
      uiStore.clampViewport();
    } else if (dragMode.kind === 'left') {
      const endBeat = dragMode.origStart + dragMode.origVis;
      const newStart = Math.max(0, Math.min(endBeat - 1, dragMode.origStart + dxBeats));
      uiStore.viewStartBeat = newStart;
      uiStore.visibleBeats = endBeat - newStart;
      uiStore.clampViewport();
    } else if (dragMode.kind === 'right') {
      const newEnd = Math.min(maxBeats, Math.max(dragMode.origStart + 1, dragMode.origStart + dragMode.origVis + dxBeats));
      uiStore.visibleBeats = newEnd - dragMode.origStart;
      uiStore.clampViewport();
    }
  }

  function handleTrenchPointerUp(e: PointerEvent) {
    if (trenchEl && trenchEl.hasPointerCapture(e.pointerId)) {
      trenchEl.releasePointerCapture(e.pointerId);
    }
    dragMode = null;
  }
</script>

<div class="minimap-bar">
  <!-- Left 104px Gutter Cell: + Add Deck -->
  <div class="gutter-cell">
    <button
      type="button"
      class="add-deck-btn"
      disabled={!projectStore.snapshot || decks.length >= 4}
      title={decks.length >= 4 ? 'Maximum 4 decks reached' : 'Add a new deck lane'}
      use:tutorial={'timeline.add-deck'}
      onclick={() => projectStore.setDeckCount(Math.min(4, decks.length + 1))}
    >
      + Add Deck
    </button>
  </div>

  <!-- Center Overview Minimap Scrollbar -->
  <div
    bind:this={trenchEl}
    class="minimap-trench"
    role="slider"
    tabindex="0"
    aria-label="Timeline overview minimap"
    aria-valuemin={0}
    aria-valuemax={Math.round(maxBeats)}
    aria-valuenow={Math.round(uiStore.viewStartBeat)}
    title="Drag lens to pan freely past playhead; drag lens edges to zoom"
    use:tutorial={'timeline.overview'}
    onpointerdown={handleTrenchPointerDown}
    onpointermove={handleTrenchPointerMove}
    onpointerup={handleTrenchPointerUp}
    onkeydown={(e) => {
      if (e.key === 'ArrowLeft') {
        e.preventDefault();
        uiStore.followPlayhead = false;
        uiStore.viewStartBeat -= uiStore.visibleBeats * 0.15;
        uiStore.clampViewport();
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        uiStore.followPlayhead = false;
        uiStore.viewStartBeat += uiStore.visibleBeats * 0.15;
        uiStore.clampViewport();
      }
    }}
  >
    {#if transportStore.hasValidInOut}
      <div
        class="mm-inout"
        style:left={`${(transportStore.inBeat! / maxBeats) * 100}%`}
        style:width={`${((transportStore.outBeat! - transportStore.inBeat!) / maxBeats) * 100}%`}
      ></div>
    {/if}

    {#if projectStore.snapshot}
      {#each projectStore.snapshot.compiled.placements as p}
        {@const dIdx = Math.max(0, decks.indexOf(p.deck))}
        {@const rowH = 100 / Math.max(1, decks.length)}
        {@const isSelected = selectionStore.isPlacementSelected(p.id)}
        {@const sc = songColors.get(p.track_id) ?? DEFAULT_SONG_COLOR}
        {@const asset = projectStore.snapshot.compiled.tracks[p.track_id]}
        {@const clipPlayBpm =
          p.sync_mode === 'FreeRun'
            ? (asset?.beatgrid.bpm ?? projectStore.snapshot.compiled.initial_bpm)
            : projectStore.snapshot.compiled.tempo_mode === 'Manual'
              ? projectStore.snapshot.compiled.initial_bpm
              : (p.target_bpm ?? projectStore.snapshot.compiled.initial_bpm)}
        {@const clipText = formatDeckClipLabel({
          trackId: p.track_id,
          asset,
          mixBpm: clipPlayBpm,
          libraryTracks: libraryStore.snapshot.tracks,
        }).fullText}
        <div
          class="mm-clip"
          class:selected={isSelected}
          title={`${clipText} (Deck ${p.deck})`}
          style:top={`calc(${dIdx * rowH}% + 2px)`}
          style:height={`calc(${rowH}% - 4px)`}
          style:left={`${(p.set_start_beat / maxBeats) * 100}%`}
          style:width={`${Math.max(0.4, (p.duration_beats / maxBeats) * 100)}%`}
          style:background={isSelected ? sc.minimapSelectedFill : sc.minimapFill}
          style:border-color={sc.hex}
        ></div>
      {/each}
    {/if}

    <div class="mm-playhead" style:left={`${playheadPct}%`}></div>

    <div
      class="mm-lens"
      style:left={`${lensLeftPct}%`}
      style:width={`${lensWidthPct}%`}
    ></div>
  </div>

  <!-- Right Logarithmic Zoom Pod -->
  <div class="zoom-pod tabular" use:tutorial={'timeline.zoom'}>
    <button
      type="button"
      class="zoom-step"
      aria-label="Zoom out"
      title="Zoom Out"
      onclick={() => uiStore.zoomBy(1.25)}
    >
      &minus;
    </button>
    <input
      type="range"
      class="zoom-slider"
      min={0}
      max={1}
      step={0.005}
      value={uiStore.getZoomLogNorm()}
      aria-label="Logarithmic horizontal zoom"
      title="Logarithmic Zoom (1 beat to Full Mix)"
      oninput={(e) => {
        const raw = Number((e.currentTarget as HTMLInputElement).value);
        uiStore.setVisibleBeatsLog(raw);
      }}
    />
    <button
      type="button"
      class="zoom-step"
      aria-label="Zoom in"
      title="Zoom In"
      onclick={() => uiStore.zoomBy(0.8)}
    >
      +
    </button>
    <button
      type="button"
      class="fit-btn"
      title="Zoom to Fit Full Mix (Z)"
      onclick={() => uiStore.zoomToFit()}
    >
      Fit
    </button>
    <span class="vis-readout" title="Visible beats in window">
      {uiStore.visibleBeats < 10
        ? `${uiStore.visibleBeats.toFixed(1)}b`
        : `${Math.round(uiStore.visibleBeats)}b`}
    </span>
  </div>
</div>

<style>
  .minimap-bar {
    height: 52px;
    flex-shrink: 0;
    display: flex;
    align-items: stretch;
    background: var(--bg-panel);
    border-top: 1px solid var(--border-subtle);
    user-select: none;
  }

  .gutter-cell {
    width: 104px;
    flex-shrink: 0;
    padding: 5px 6px;
    border-right: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
  }

  .add-deck-btn {
    width: 100%;
    height: 26px;
    padding: 0 6px;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    font-size: 10px;
    font-weight: 600;
    color: var(--text-secondary);
    cursor: pointer;
  }

  @media (hover: hover) {
    .add-deck-btn:hover:not(:disabled) {
      background: var(--bg-control-hover);
      color: var(--text-primary);
    }
  }

  .add-deck-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .minimap-trench {
    flex: 1;
    margin: 5px 8px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 3px;
    position: relative;
    overflow: hidden;
    cursor: pointer;
  }

  .mm-inout {
    position: absolute;
    top: 0;
    bottom: 0;
    background: rgba(245, 158, 11, 0.18);
    border-left: 1px solid var(--accent-loop);
    border-right: 1px solid var(--accent-loop);
    pointer-events: none;
  }

  .mm-clip {
    position: absolute;
    border: 1px solid transparent;
    border-radius: 2px;
    pointer-events: none;
  }

  .mm-clip.selected {
    box-shadow: inset 0 0 0 1px rgba(248, 250, 252, 0.9);
  }

  .mm-playhead {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 1.5px;
    background: var(--accent-playhead);
    pointer-events: none;
    z-index: 3;
  }

  .mm-lens {
    position: absolute;
    top: 0;
    bottom: 0;
    background: rgba(255, 255, 255, 0.08);
    border: 1px solid var(--accent-bright);
    border-radius: 2px;
    cursor: grab;
    z-index: 2;
  }

  .zoom-pod {
    width: 244px;
    flex-shrink: 0;
    padding: 0 8px;
    border-left: 1px solid var(--border-subtle);
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 11px;
    color: var(--text-secondary);
  }

  .zoom-slider {
    flex: 1;
    min-width: 72px;
    cursor: pointer;
    accent-color: #3b82f6;
  }

  .zoom-step,
  .fit-btn {
    height: 22px;
    min-inline-size: 22px;
    padding: 0 6px;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    font-size: 11px;
    color: var(--text-primary);
    cursor: pointer;
  }

  @media (hover: hover) {
    .zoom-step:hover,
    .fit-btn:hover {
      background: var(--bg-control-hover);
    }
  }

  .vis-readout {
    min-inline-size: 42px;
    text-align: right;
    font-size: 10px;
    color: var(--text-secondary);
  }
</style>
