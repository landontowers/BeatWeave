<script lang="ts">
  import {
    DECK_MAX_HEIGHT,
    DECK_MIN_HEIGHT,
    draggedDeckHeight,
  } from '../lib/deckLayout';
  import { PEAK_TEXEL, peakCount, peakValue } from '../lib/peakTexels';
  import { projectStore } from '../stores/project.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import { tutorial } from '../tutorials/tutorial.ts';

  const decks = $derived(projectStore.snapshot?.compiled.decks ?? ['A', 'B']);

  let deckDrag: { idx: number; startY: number; startHeight: number } | null = null;
  let resizingIdx = $state<number | null>(null);

  function handleDeckResizeDown(e: PointerEvent, idx: number) {
    if (e.button !== 0) return;
    e.stopPropagation();
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    deckDrag = { idx, startY: e.clientY, startHeight: uiStore.laneHeight };
    resizingIdx = idx;
    uiStore.laneResizing = true;
  }

  function handleDeckResizeMove(e: PointerEvent) {
    if (!deckDrag) return;
    uiStore.setLaneHeight(
      draggedDeckHeight(deckDrag.startHeight, e.clientY - deckDrag.startY, deckDrag.idx),
    );
  }

  function handleDeckResizeUp(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
    if (!deckDrag) return;
    deckDrag = null;
    resizingIdx = null;
    uiStore.laneResizing = false;
    uiStore.setLaneHeight(uiStore.laneHeight, true);
  }

  function handleDeckResizeReset(e: MouseEvent) {
    const scrollWrap = (e.currentTarget as HTMLElement).closest('.decks-scroll');
    uiStore.resetLaneHeight(scrollWrap?.clientHeight, decks.length);
  }

  function handleDeckResizeKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 32 : 8;
    if (e.key === 'ArrowUp') uiStore.setLaneHeight(uiStore.laneHeight - step, true);
    else if (e.key === 'ArrowDown') uiStore.setLaneHeight(uiStore.laneHeight + step, true);
    else if (e.key === 'Home') uiStore.setLaneHeight(DECK_MIN_HEIGHT, true);
    else if (e.key === 'End') uiStore.setLaneHeight(DECK_MAX_HEIGHT, true);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  function handleImportToDeck(deck: string) {
    uiStore.openLibraryForDeck(deck);
  }

  async function handleRemoveLastDeck(deck: string) {
    const snap = projectStore.snapshot;
    if (!snap || decks.length <= 1) return;
    const hasClips = snap.compiled.placements.some((p) => p.deck === deck);
    if (hasClips) {
      projectStore.statusMessage = `Move or delete clips on Deck ${deck} before removing deck`;
      return;
    }
    await projectStore.setDeckCount(decks.length - 1);
  }

  function deckMeterLevel(deck: string): number {
    const snap = projectStore.snapshot;
    if (!snap || !transportStore.isPlaying) return 0;
    if (transportStore.soloDeck !== null && transportStore.soloDeck !== deck) return 0;
    if (transportStore.mutedDecks.includes(deck)) return 0;

    const curBeat = transportStore.cursorBeat;
    let level = 0;
    for (const p of snap.compiled.placements) {
      if (p.deck !== deck) continue;
      if (curBeat < p.set_start_beat || curBeat > p.set_start_beat + p.duration_beats) continue;
      const peaks = projectStore.peaksByTrack[p.track_id];
      const asset = snap.compiled.tracks[p.track_id];
      if (!peaks || peakCount(peaks) === 0 || !asset || asset.sample_rate <= 0) continue;

      const totalBeats = ((asset.duration_samples / asset.sample_rate) * asset.beatgrid.bpm) / 60;
      const downbeatBeats = (asset.beatgrid.first_downbeat_sec * asset.beatgrid.bpm) / 60;
      const sourceBeat = downbeatBeats + p.track_cue_in_beat + (curBeat - p.set_start_beat);
      const frac = Math.min(0.9999, Math.max(0, sourceBeat / Math.max(1, totalBeats)));
      const idx = Math.floor(frac * peakCount(peaks));
      level = Math.max(level, Math.min(1, peakValue(peaks, idx, PEAK_TEXEL.rms) * 2.6));
    }
    return level;
  }
</script>

<div class="deck-headers" aria-label="Deck headers">
  {#each decks as deck, idx}
    {@const isSolo = transportStore.soloDeck === deck}
    {@const isMuted = transportStore.mutedDecks.includes(deck)}
    {@const meter = deckMeterLevel(deck)}
    <div
      class="deck-header"
      class:dimmed={(transportStore.soloDeck !== null && !isSolo) || isMuted}
      style:height={`${uiStore.laneHeight}px`}
      use:tutorial={'timeline.deck'}
    >
      <div class="title-row">
        <span class="deck-name">Deck {deck}</span>
        {#if decks.length > 1 && idx === decks.length - 1}
          <button
            type="button"
            class="remove-btn"
            aria-label={`Remove Deck ${deck}`}
            title={`Remove Deck ${deck}`}
            use:tutorial={'timeline.deck-remove'}
            onclick={() => handleRemoveLastDeck(deck)}
          >
            &times;
          </button>
        {/if}
      </div>

      <div class="btn-row" role="group" aria-label={`Deck ${deck} controls`}>
        <button
          type="button"
          class="mini-btn solo-btn tabular"
          aria-pressed={isSolo}
          title={`Solo Deck ${deck} (${idx + 1})`}
          use:tutorial={'timeline.solo-mute'}
          onclick={() => transportStore.toggleSoloDeck(deck)}
        >
          S
        </button>
        <button
          type="button"
          class="mini-btn mute-btn tabular"
          aria-pressed={isMuted}
          title={`Mute Deck ${deck}`}
          use:tutorial={'timeline.solo-mute'}
          onclick={() => transportStore.toggleMuteDeck(deck)}
        >
          M
        </button>
        <button
          type="button"
          class="mini-btn import-btn"
          disabled={!projectStore.snapshot}
          aria-label={`Add song from Library onto Deck ${deck}`}
          title={`Add song from Library onto Deck ${deck}`}
          use:tutorial={'timeline.deck-add-song'}
          onclick={() => handleImportToDeck(deck)}
        >
          +
        </button>
      </div>

      <div class="meter" aria-hidden="true">
        <div class="meter-fill" style:height={`${Math.round(meter * 100)}%`}></div>
      </div>

      <!-- Focusable window-splitter separator, matching App.svelte's dock-resizer. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <div
        role="separator"
        aria-orientation="horizontal"
        aria-label={`Resize Deck ${deck} height (applies to all decks)`}
        aria-valuemin={DECK_MIN_HEIGHT}
        aria-valuemax={DECK_MAX_HEIGHT}
        aria-valuenow={uiStore.laneHeight}
        tabindex="0"
        class="deck-resizer"
        class:active={resizingIdx === idx}
        title="Drag edge to resize all decks; double-click to auto-fit"
        use:tutorial={'timeline.deck-resize'}
        onpointerdown={(e) => handleDeckResizeDown(e, idx)}
        onpointermove={handleDeckResizeMove}
        onpointerup={handleDeckResizeUp}
        onpointercancel={handleDeckResizeUp}
        ondblclick={handleDeckResizeReset}
        onkeydown={handleDeckResizeKey}
      ></div>
    </div>
  {/each}
</div>

<style>
  .deck-headers {
    width: 104px;
    flex-shrink: 0;
    height: max-content;
    min-height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--bg-panel);
    border-right: 1px solid var(--border-subtle);
    user-select: none;
  }

  .deck-header {
    flex-shrink: 0;
    padding: 8px 11px 8px 8px;
    border-bottom: 1px solid var(--border-subtle);
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    position: relative;
  }

  .deck-resizer {
    position: absolute;
    left: 0;
    right: 0;
    bottom: -4px;
    height: 8px;
    cursor: row-resize;
    z-index: 4;
    touch-action: none;
  }

  .deck-resizer::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    top: 3px;
    height: 2px;
    background: transparent;
    transition: background-color 120ms ease;
  }

  .deck-resizer.active::after,
  .deck-resizer:focus-visible::after {
    background: var(--accent-primary);
  }

  .deck-resizer:focus-visible {
    outline: none;
  }

  @media (hover: hover) {
    .deck-resizer:hover::after {
      background: var(--accent-primary);
    }
  }

  .deck-header.dimmed .deck-name {
    color: var(--text-muted);
  }

  .title-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }

  .deck-name {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
  }

  .remove-btn {
    background: transparent;
    border: none;
    color: var(--text-muted);
    font-size: 13px;
    line-height: 1;
    padding: 0 3px;
    cursor: pointer;
    border-radius: 3px;
  }

  @media (hover: hover) {
    .remove-btn:hover {
      color: var(--accent-danger);
      background: rgba(248, 113, 113, 0.12);
    }
  }

  .btn-row {
    display: flex;
    gap: 4px;
  }

  .mini-btn {
    min-inline-size: 25px;
    min-block-size: 22px;
    padding: 0 5px;
    background: var(--bg-control);
    border: 1px solid var(--border-strong);
    border-radius: 3px;
    font-size: 10px;
    font-weight: 600;
    color: var(--text-secondary);
    cursor: pointer;
  }

  @media (hover: hover) {
    .mini-btn:hover:not(:disabled) {
      background: var(--bg-control-hover);
      color: var(--text-primary);
    }
  }

  .mini-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .solo-btn[aria-pressed='true'] {
    background: var(--accent-solo-bg);
    border-color: #eab308;
    color: var(--accent-solo-fg);
  }

  .mute-btn[aria-pressed='true'] {
    background: var(--accent-mute-bg);
    border-color: var(--accent-playhead);
    color: var(--accent-mute-fg);
  }

  .import-btn {
    font-size: 13px;
    font-weight: 500;
    color: var(--accent-bright);
  }

  .meter {
    position: absolute;
    right: 2px;
    top: 6px;
    bottom: 6px;
    width: 4px;
    background: var(--bg-canvas);
    border-radius: 2px;
    overflow: hidden;
    display: flex;
    align-items: flex-end;
  }

  .meter-fill {
    width: 100%;
    background: linear-gradient(to top, #10b981 0%, #34d399 75%, #f59e0b 96%);
  }
</style>
