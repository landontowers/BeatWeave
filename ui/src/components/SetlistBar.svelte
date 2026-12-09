<script lang="ts">
  import { tutorial } from '../tutorials/tutorial.ts';
  import { parseNumberField } from '../lib/numberField';
  import { setlistStore } from '../stores/setlist.svelte';

  const editing = $derived(setlistStore.setlist?.editing ?? null);
  let variantOpen = $state(false);
  let variantName = $state('');

  /** Buttons step the length by a phrase's half: 4 bars. */
  const STEP_BARS = 4;
  /** Bars the two songs overlap; negative for a gap (the first stops before the next comes in). */
  const lengthBars = $derived.by(() => {
    const beats = setlistStore.transitionLength;
    return beats === null ? null : Math.round((beats / 4) * 100) / 100;
  });
  /** An overlap stays at least a quarter bar; a gap (or a sliver) may go anywhere. */
  const minBars = $derived(lengthBars !== null && lengthBars >= 0.25 ? 0.25 : -Infinity);
  /** Which end moves when the length changes: the end (A plays on) or the start (B comes in sooner). */
  let moveStart = $state(false);
  let resizing = $state(false);

  async function commitLengthInput(input: HTMLInputElement) {
    const parsed = parseNumberField(input.value);
    if (parsed === null) {
      input.value = String(lengthBars);
      return;
    }
    await setLengthBars(parsed);
  }

  async function setLengthBars(bars: number) {
    if (lengthBars === null || !Number.isFinite(bars)) return;
    const next = Math.max(minBars, Math.round(bars * 4) / 4);
    if (Math.abs(next - lengthBars) < 1e-6 || resizing) return;
    resizing = true;
    try {
      await setlistStore.resizeTransition(next * 4, moveStart);
    } finally {
      resizing = false;
    }
  }

  function songTitle(uid: number): string {
    return setlistStore.setlist?.songs.find((s) => s.uid === uid)?.title ?? '?';
  }

  function startVariant() {
    variantName = editing ? `${editing.name} (variant)` : '';
    variantOpen = true;
  }
</script>

{#if setlistStore.editingInTimeline && editing}
  <div
    class="bar editing"
    role="region"
    aria-label={editing.track_uid !== null ? 'Track being edited' : 'Transition being edited'}
    use:tutorial={'editor.bar'}
  >
    {#if editing.track_uid !== null}
      <span class="tag">Track</span>
      <span class="what">
        <strong>{songTitle(editing.track_uid)}</strong>
        <span class="muted">· with the transitions either side, saved in this setlist</span>
      </span>
    {:else}
      <span class="tag">Transition</span>
      <span class="what">
        <strong>{songTitle(editing.from_uid)}</strong> → <strong>{songTitle(editing.to_uid)}</strong>
        <span class="muted">
          {editing.kind === 'saved' ? `· ${editing.name}` : '· auto transition: saving makes it a saved one'}
        </span>
      </span>
    {/if}
    {#if lengthBars !== null}
      <span class="length" role="group" aria-label="Transition length" use:tutorial={'editor.length'}>
        <span class="muted">Length</span>
        <button
          type="button"
          class="ui-btn step"
          title={`${STEP_BARS} bars shorter`}
          disabled={resizing || lengthBars - STEP_BARS < minBars}
          onclick={() => void setLengthBars(lengthBars! - STEP_BARS)}>−</button
        >
        {#key lengthBars}
          <input
            class="ui-input bars"
            type="number"
            min={Number.isFinite(minBars) ? minBars : undefined}
            step="1"
            aria-label="Transition length in bars"
            title="Bars the two songs overlap. Effects inside stretch to fit. Negative is a gap: the first song stops that many bars before the next comes in"
            value={lengthBars}
            disabled={resizing}
            onkeydown={(e) => {
              if (e.key === 'Enter') void commitLengthInput(e.currentTarget as HTMLInputElement);
              if (e.key === 'Escape') (e.currentTarget as HTMLInputElement).value = String(lengthBars);
              e.stopPropagation();
            }}
            onblur={(e) => void commitLengthInput(e.currentTarget)}
          />
        {/key}
        <button
          type="button"
          class="ui-btn step"
          title={`${STEP_BARS} bars longer`}
          disabled={resizing}
          onclick={() => void setLengthBars(lengthBars! + STEP_BARS)}>+</button
        >
        <span class="muted">{lengthBars < 0 ? 'bars (gap)' : 'bars'}</span>
        <select
          class="ui-input keep"
          aria-label="Which end moves" use:tutorial={'editor.keep'}
          title="End moves: the first song plays on longer (silence once its audio ends, leaving room for the next song alone), and the rest of the setlist keeps its timing. Start moves: the next song comes in sooner, and the songs after it move earlier with it"
          bind:value={moveStart}
        >
          <option value={false}>end moves</option>
          <option value={true}>start moves</option>
        </select>
      </span>
    {/if}
    {#if editing.track_uid !== null}
      <span
        class="hint"
        title="Effects and clips on the song are saved with it in this setlist. Ones inside a transition are saved with that transition, which every setlist using it shares."
      >
        Song effects stay with this setlist; transition effects go to the transition.
      </span>
    {:else}
    <span
      class="hint"
      use:tutorial={'editor.extra-decks'}
      title="Decks A and B hold the two songs. Extra audio (another song's stems, an acapella, a rendered file) is saved on deck C or D: use + Add Deck, or leave it on A or B and saving moves it to C or D for you."
    >
      Overlap loops (drag the ruler for part of it). Extra audio: + Add Deck, then deck C or D.
    </span>
    {/if}
    <span class="spacer"></span>
    {#if variantOpen}
      <input
        class="ui-input name"
        aria-label="Variant name" use:tutorial={'editor.variant'}
        bind:value={variantName}
        onkeydown={(e) => {
          if (e.key === 'Enter') void setlistStore.saveTransition(variantName);
          if (e.key === 'Escape') {
            e.stopPropagation();
            variantOpen = false;
          }
        }}
      />
      <button
        type="button"
        class="ui-btn primary"
        disabled={Boolean(setlistStore.busy)}
        onclick={() => void setlistStore.saveTransition(variantName)} use:tutorial={'editor.variant'}
      >
        Save variant
      </button>
      <button type="button" class="ui-btn" onclick={() => (variantOpen = false)}>Cancel</button>
    {:else}
      {#if setlistStore.busy}
        <span class="muted" role="status">{setlistStore.busy}…</span>
      {/if}
      <button
        type="button"
        class="ui-btn primary"
        disabled={Boolean(setlistStore.busy)}
        title={editing.track_uid !== null
          ? 'Save the track in this setlist, and either transition if it changed'
          : editing.kind === 'saved'
            ? 'Save over this transition, in every setlist that uses it'
            : 'Save as a new transition in the library'}
        onclick={() => void setlistStore.saveTransition(null)} use:tutorial={'editor.save'}>Save</button
      >
      {#if setlistStore.hasNextTransition}
        <button
          type="button"
          class="ui-btn primary"
          disabled={Boolean(setlistStore.busy)}
          title={editing.track_uid !== null
            ? 'Save, then edit the next track in the setlist'
            : 'Save, then edit the next transition in the setlist (it keeps looping if this one was playing)'}
          use:tutorial={'editor.save-next'}
          onclick={() => void setlistStore.saveAndNext()}>Save &amp; next →</button
        >
      {/if}
      {#if editing.kind === 'saved'}
        <button type="button" class="ui-btn" title="Keep the original and save this as another version" use:tutorial={'editor.variant'} onclick={startVariant}>
          Save as variant…
        </button>
      {/if}
      <button type="button" class="ui-btn" title="Close without saving" use:tutorial={'editor.discard'} onclick={() => void setlistStore.discardTransition()}>
        Discard
      </button>
    {/if}
  </div>
  {#if setlistStore.error}
    <div class="bar error" role="alert">
      <span class="tag err">Error</span>
      <span class="what">{setlistStore.error}</span>
      <span class="spacer"></span>
      <button type="button" class="ui-btn" onclick={() => (setlistStore.error = null)}>Dismiss</button>
    </div>
  {/if}
{:else if setlistStore.previewingInTimeline}
  <div class="bar preview" role="region" aria-label="Playing a setlist" use:tutorial={'editor.preview'}>
    <span class="tag">Set</span>
    <span class="what"><strong>{setlistStore.setlist?.name}</strong></span>
    <span class="hint">
      The whole set, built from its transitions. Try things freely: changes here are not kept. To keep a change, edit
      that transition.
    </span>
    <span class="spacer"></span>
    {#if setlistStore.canShowTransition}
      <button type="button" class="ui-btn" onclick={() => void setlistStore.show('transition')}>Back to the transition</button>
    {/if}
    <button type="button" class="ui-btn" onclick={() => void setlistStore.show('setlist')}>Back to setlist</button>
  </div>
{/if}

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 36px;
    padding: 4px 10px;
    flex-shrink: 0;
    background: var(--bg-panel);
    border-bottom: 1px solid var(--border-subtle);
    font-size: 11px;
  }

  .bar.editing {
    border-bottom-color: var(--accent-bright);
  }

  .tag {
    font-size: 10px;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    padding: 2px 6px;
    border-radius: 3px;
    background: rgba(56, 189, 248, 0.15);
    color: var(--accent-bright);
  }

  .bar.error {
    border-bottom-color: var(--accent-danger, #f87171);
  }

  .bar.error .what {
    white-space: normal;
  }

  .tag.err {
    background: rgba(248, 113, 113, 0.15);
    color: var(--accent-danger, #f87171);
  }

  .preview .tag {
    background: rgba(52, 211, 153, 0.15);
    color: var(--accent-success);
  }

  .what {
    color: var(--text-primary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }

  .muted,
  .hint {
    color: var(--text-muted);
  }

  .hint {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .spacer {
    flex: 1;
  }

  .name {
    width: 240px;
  }

  .length {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    white-space: nowrap;
  }

  .length .step {
    min-width: 22px;
    padding: 0 6px;
  }

  .length .bars {
    width: 52px;
    text-align: center;
  }

  .length .keep {
    width: auto;
  }
</style>
