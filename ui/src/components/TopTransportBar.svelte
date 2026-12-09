<script lang="ts">
  import type { ExportFormat } from '../ipc/types';
  import { formatBarBeat, formatTimecode } from '../lib/manipSpecs';
  import { parseNumberField } from '../lib/numberField';
  import { modKey } from '../lib/platform';
  import { projectStore } from '../stores/project.svelte';
  import { transportStore } from '../stores/transport.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import { setlistStore } from '../stores/setlist.svelte';
  import { tutorial } from '../tutorials/tutorial.ts';

  let exportName = $state('mix_export');
  let exportScope = $state<'full' | 'range'>('full');
  let exportFormat = $state<ExportFormat>('flac');
  let includeCue = $state(true);

  const masterBpm = $derived(projectStore.snapshot?.compiled.initial_bpm ?? 128.0);
  let bpmDraft = $state('128.0');
  let editingBpm = $state(false);
  let bpmInputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (!editingBpm) {
      bpmDraft = Number.isInteger(masterBpm) ? `${masterBpm}.0` : Number(masterBpm.toFixed(2)).toString();
    }
  });

  function commitMasterBpm() {
    editingBpm = false;
    const parsed = parseNumberField(bpmDraft);
    if (parsed === null || !projectStore.snapshot) {
      bpmDraft = Number.isInteger(masterBpm) ? `${masterBpm}.0` : Number(masterBpm.toFixed(2)).toString();
      return;
    }
    const clamped = Math.min(240, Math.max(40, parsed));
    bpmDraft = Number.isInteger(clamped) ? `${clamped}.0` : Number(clamped.toFixed(2)).toString();
    if (Math.abs(clamped - masterBpm) > 1e-4) {
      void projectStore.setMasterBpm(clamped);
    }
  }

  function stepMasterBpm(delta: number) {
    if (!projectStore.snapshot) return;
    editingBpm = false;
    void projectStore.setMasterBpm(masterBpm + delta);
  }

  let settingsBtnEl = $state<HTMLButtonElement | null>(null);
  let settingsPopEl = $state<HTMLDivElement | null>(null);
  let exportBtnEl = $state<HTMLButtonElement | null>(null);
  let exportPopEl = $state<HTMLDivElement | null>(null);

  function tempoRampArrow(): string {
    const snap = projectStore.snapshot;
    if (!snap) return '';
    const tempoTrack = snap.compiled.automations.find((a) => a.target === 'MasterTempoBpm');
    if (!tempoTrack || tempoTrack.keyframes.length < 2) return '';
    const b = transportStore.cursorBeat;
    for (let i = 0; i < tempoTrack.keyframes.length - 1; i++) {
      const k0 = tempoTrack.keyframes[i];
      const k1 = tempoTrack.keyframes[i + 1];
      if (b >= k0.time.beat && b <= k1.time.beat) {
        if (k1.value > k0.value + 0.05) return ' \u2197';
        if (k1.value < k0.value - 0.05) return ' \u2198';
      }
    }
    return '';
  }

  function positionFallbackPopover(trigger: HTMLElement | null, pop: HTMLElement | null) {
    if (!trigger || !pop) return;
    if (typeof CSS !== 'undefined' && CSS.supports('position-area', 'block-end')) return;
    const t = trigger.getBoundingClientRect();
    const p = pop.getBoundingClientRect();
    const w = p.width || 276;
    const h = p.height || 180;
    const below = t.bottom + 4 + h <= window.innerHeight;
    pop.style.top = `${below ? t.bottom + 4 : Math.max(4, t.top - h - 4)}px`;
    pop.style.left = `${Math.max(8, Math.min(t.right - w, window.innerWidth - w - 8))}px`;
  }

  export function toggleExportPopover() {
    if (!exportPopEl) return;
    if (typeof exportPopEl.togglePopover === 'function') {
      exportPopEl.togglePopover();
    }
  }

  async function handleStartExport() {
    const sliceOnly = exportScope === 'range' && transportStore.hasValidInOut;
    await projectStore.exportBundle(exportName, sliceOnly, includeCue, exportFormat);
    if (!projectStore.error && exportPopEl && typeof exportPopEl.hidePopover === 'function') {
      exportPopEl.hidePopover();
    }
  }
</script>

{#snippet tutorialToggle()}
  <button
    type="button"
    class="tut-toggle"
    class:on={uiStore.tutorialMode}
    aria-pressed={uiStore.tutorialMode}
    aria-label="Tutorials"
    title={uiStore.tutorialMode ? 'Tutorials on: point at anything to learn about it (?)' : 'Tutorials (?)'}
    use:tutorial={'app.tutorials'}
    onclick={() => uiStore.setTutorialMode(!uiStore.tutorialMode)}
  >
    <span class="tut-mark" aria-hidden="true">?</span>
    {#if uiStore.tutorialMode}<span class="tut-word">Tutorials</span>{/if}
  </button>
{/snippet}

<header class="topbar" role="toolbar" aria-label="Mix transport and project actions">
  <!-- Left Cluster: Project & Undo/Redo -->
  <div class="cluster" role="group" aria-label="Project and history">
    <div class="seg-group view-switch" role="group" aria-label="View">
      <button
        type="button"
        class="seg-btn"
        aria-pressed={setlistStore.view === 'setlist'}
        title={`Setlist: songs in order and the transitions between them (${modKey}1)`}
        use:tutorial={'app.view-setlist'}
        onclick={() => void setlistStore.show('setlist')}>Setlist</button
      >
      <button
        type="button"
        class="seg-btn"
        aria-pressed={setlistStore.view === 'transition'}
        aria-disabled={!setlistStore.canShowTransition}
        title={setlistStore.canShowTransition
          ? `Transition: edit the transition you opened (${modKey}2)`
          : 'Transition: open one first, with Edit on a transition in the setlist'}
        use:tutorial={'app.view-transition'}
        onclick={() => void setlistStore.show('transition')}>Transition</button
      >
      <button
        type="button"
        class="seg-btn"
        aria-pressed={setlistStore.view === 'set'}
        aria-disabled={!setlistStore.canShowSet}
        title={setlistStore.canShowSet
          ? `Set: the whole set in the timeline, built from its transitions (${modKey}3)`
          : 'Set: add songs to a setlist first'}
        use:tutorial={'app.view-set'}
        onclick={() => void setlistStore.show('set')}>Set</button
      >
    </div>
    {#if setlistStore.view !== 'setlist'}
    <span class="sep" role="separator" aria-orientation="vertical"></span>
    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Undo"
      aria-disabled={projectStore.undoStack.length === 0}
      title={`Undo (${projectStore.undoStack.length}) — ${modKey}Z`}
      use:tutorial={'timeline.history'}
      onclick={() => {
        if (projectStore.undoStack.length > 0) void projectStore.undo();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
        <path d="M4 6h6a3.5 3.5 0 1 1 0 7H6" stroke-linecap="round" />
        <path d="M6.5 3.5L4 6l2.5 2.5" stroke-linecap="round" stroke-linejoin="round" />
      </svg>
    </button>
    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Redo"
      aria-disabled={projectStore.redoStack.length === 0}
      title={`Redo (${projectStore.redoStack.length}) — ${modKey}Shift+Z`}
      use:tutorial={'timeline.history'}
      onclick={() => {
        if (projectStore.redoStack.length > 0) void projectStore.redo();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.7" aria-hidden="true">
        <path d="M12 6H6a3.5 3.5 0 1 0 0 7h4" stroke-linecap="round" />
        <path d="M9.5 3.5L12 6 9.5 8.5" stroke-linecap="round" stroke-linejoin="round" />
      </svg>
    </button>
    {/if}
  </div>

  {#if setlistStore.view !== 'setlist'}
  <!-- Center Cluster: 6-Button SVG Transport + Master LCD -->
  <div class="cluster" role="group" aria-label="Playback transport">
    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Skip to mix start"
      aria-disabled={!projectStore.snapshot}
      title="Skip to Mix Start (Home)"
      use:tutorial={'timeline.skip-ends'}
      onclick={() => {
        if (projectStore.snapshot) void transportStore.skipToMixStart();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <path d="M2 3h2v10H2V3zm3.5 5L14 3v10L5.5 8z" />
      </svg>
    </button>
    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Skip to previous song boundary"
      aria-disabled={!projectStore.snapshot}
      title="Skip Back — Song Start / Previous ([)"
      use:tutorial={'timeline.skip-song'}
      onclick={() => {
        if (projectStore.snapshot) void transportStore.skipPrevSong();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <path d="M1 8l7-5v10L1 8zm7 0l7-5v10L8 8z" />
      </svg>
    </button>

    <button
      type="button"
      class="ui-btn primary play-fixed"
      aria-disabled={!projectStore.snapshot}
      title="Play / Pause (Space)"
      use:tutorial={'timeline.play'}
      onclick={() => {
        if (projectStore.snapshot) void transportStore.togglePlayPause();
      }}
    >
      {#if transportStore.isPlaying}
        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <rect x="3" y="2.5" width="3.6" height="11" rx="0.8" />
          <rect x="9.4" y="2.5" width="3.6" height="11" rx="0.8" />
        </svg>
        Pause
      {:else if transportStore.isPaused}
        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M4 2.5l10 5.5-10 5.5V2.5z" />
        </svg>
        Resume
      {:else}
        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
          <path d="M4 2.5l10 5.5-10 5.5V2.5z" />
        </svg>
        Play
      {/if}
    </button>

    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Stop playback"
      aria-disabled={!transportStore.isPlaying && !transportStore.isPaused}
      title="Stop Playback (Shift+Space)"
      use:tutorial={'timeline.stop'}
      onclick={() => {
        if (transportStore.isPlaying || transportStore.isPaused) void transportStore.stop();
      }}
    >
      <svg width="11" height="11" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <rect x="3" y="3" width="10" height="10" rx="1" />
      </svg>
    </button>

    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Skip to next song boundary"
      aria-disabled={!projectStore.snapshot}
      title="Skip Forward — Song End / Next (])"
      use:tutorial={'timeline.skip-song'}
      onclick={() => {
        if (projectStore.snapshot) void transportStore.skipNextSong();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <path d="M15 8L8 13V3l7 5zM8 8L1 13V3l7 5z" />
      </svg>
    </button>
    <button
      type="button"
      class="ui-btn icon-sq"
      aria-label="Skip to mix end"
      aria-disabled={!projectStore.snapshot}
      title="Skip to Mix End (End)"
      use:tutorial={'timeline.skip-ends'}
      onclick={() => {
        if (projectStore.snapshot) void transportStore.skipToMixEnd();
      }}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
        <path d="M12 3h2v10h-2V3zM2 13V3l8.5 5L2 13z" />
      </svg>
    </button>

    <div class="lcd tabular" aria-label="Playback position and current tempo">
      <span class="lcd-cell time" title={`${transportStore.cursorSec.toFixed(2)}s`} use:tutorial={'timeline.position'}>
        {formatTimecode(transportStore.cursorSec)}
      </span>
      <span class="lcd-cell bar" title={`Beat ${transportStore.cursorBeat.toFixed(2)}`} use:tutorial={'timeline.position'}>
        {formatBarBeat(transportStore.cursorBeat)}
      </span>
      <div
        class="lcd-cell bpm"
        title={`Master default BPM: ${masterBpm.toFixed(2)} (Playhead: ${transportStore.currentBpm.toFixed(1)} BPM)`}
        use:tutorial={'timeline.master-bpm'}
      >
        <button
          type="button"
          class="lcd-step"
          disabled={!projectStore.snapshot}
          title="Shift Master BPM down (Click: -1, Shift+Click: -0.5)"
          aria-label="Decrease Master BPM"
          onclick={(e) => stepMasterBpm(e.shiftKey ? -0.5 : -1)}
        >
          &minus;
        </button>
        <input
          bind:this={bpmInputEl}
          type="text"
          inputmode="decimal"
          class="lcd-bpm-input tabular"
          disabled={!projectStore.snapshot}
          aria-label="Master default BPM"
          bind:value={bpmDraft}
          onfocus={() => {
            editingBpm = true;
            bpmInputEl?.select();
          }}
          onblur={() => {
            if (editingBpm) commitMasterBpm();
          }}
          onkeydown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              commitMasterBpm();
              bpmInputEl?.blur();
            } else if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              editingBpm = false;
              bpmDraft = Number.isInteger(masterBpm)
                ? `${masterBpm}.0`
                : Number(masterBpm.toFixed(2)).toString();
              bpmInputEl?.blur();
            } else if (e.key === 'ArrowUp') {
              e.preventDefault();
              stepMasterBpm(e.shiftKey ? 0.5 : 1);
            } else if (e.key === 'ArrowDown') {
              e.preventDefault();
              stepMasterBpm(e.shiftKey ? -0.5 : -1);
            }
          }}
        />
        <span class="lcd-bpm-unit">BPM</span>
        <button
          type="button"
          class="lcd-step"
          disabled={!projectStore.snapshot}
          title="Shift Master BPM up (Click: +1, Shift+Click: +0.5)"
          aria-label="Increase Master BPM"
          onclick={(e) => stepMasterBpm(e.shiftKey ? 0.5 : 1)}
        >
          +
        </button>
        {#if projectStore.snapshot && Math.abs(transportStore.currentBpm - masterBpm) >= 0.05}
          <span class="lcd-live tabular" title="Current playhead BPM" use:tutorial={'timeline.live-bpm'}>
            &rarr;{transportStore.currentBpm.toFixed(1)}{tempoRampArrow()}
          </span>
        {/if}
      </div>
    </div>
  </div>

  <!-- Right Cluster: Session Toggles + Settings & Export Popovers -->
  <div class="cluster" role="group" aria-label="Session toggles and export">
    <button
      type="button"
      class="ui-btn"
      aria-pressed={transportStore.clickTrack}
      title="Toggle metronome click track"
      use:tutorial={'timeline.click'}
      onclick={() => transportStore.toggleClickTrack()}
    >
      Click
    </button>
    <button
      type="button"
      class="ui-btn"
      aria-pressed={transportStore.loopRange}
      title="Loop playback across In–Out range or full mix (L)"
      use:tutorial={'timeline.loop'}
      onclick={() => transportStore.toggleLoop()}
    >
      Loop
    </button>
    <button
      type="button"
      class="ui-btn"
      aria-pressed={uiStore.followPlayhead}
      title="Follow playhead during playback (F — auto-off on manual scroll)"
      use:tutorial={'timeline.follow'}
      onclick={() => (uiStore.followPlayhead = !uiStore.followPlayhead)}
    >
      Follow
    </button>
    <button
      type="button"
      class="ui-btn"
      aria-pressed={uiStore.rippleActive}
      title="Ripple Sync: hold Ctrl while dragging (or toggle here) to shift all songs starting after the dragged song"
      use:tutorial={'timeline.ripple'}
      onclick={() => (uiStore.rippleDrag = !uiStore.rippleDrag)}
    >
      Ripple
    </button>

    <span class="sep" role="separator" aria-orientation="vertical"></span>

    <button
      bind:this={settingsBtnEl}
      type="button"
      class="ui-btn icon-sq settings-trigger"
      aria-label="Project settings and analysis cache"
      title="Project Settings & Cache"
      use:tutorial={'timeline.settings'}
      {...({ popovertarget: 'djmix-settings-popover' } as Record<string, string>)}
    >
      <svg width="13" height="13" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true">
        <circle cx="8" cy="8" r="2.3" />
        <path d="M8 1.5v2M8 12.5v2M1.5 8h2M12.5 8h2M3.4 3.4l1.4 1.4M11.2 11.2l1.4 1.4M12.6 3.4l-1.4 1.4M4.8 11.2l-1.4 1.4" stroke-linecap="round" />
      </svg>
    </button>

    <button
      bind:this={exportBtnEl}
      type="button"
      class="ui-btn primary export-trigger"
      aria-disabled={!projectStore.snapshot}
      title={`Render & Export Mix Bundle (${modKey}E)`}
      use:tutorial={'timeline.export'}
      {...({ popovertarget: 'djmix-export-popover' } as Record<string, string>)}
    >
      {projectStore.isExporting ? 'Exporting…' : 'Export…'}
    </button>
    <span class="sep" role="separator" aria-orientation="vertical"></span>
    {@render tutorialToggle()}
  </div>
  {/if}

  {#if setlistStore.view === 'setlist'}
    <div class="cluster">{@render tutorialToggle()}</div>
  {/if}
</header>

<!-- Anchored Settings & Cache Popover -->
<div
  bind:this={settingsPopEl}
  id="djmix-settings-popover"
  class="anchored-popover settings-pop"
  {...({ popover: 'auto' } as Record<string, string>)}
  ontoggle={(e) => {
    if ((e as ToggleEvent).newState === 'open') {
      positionFallbackPopover(settingsBtnEl, settingsPopEl);
    }
  }}
>
  <div class="pop-header">
    <span>Project &amp; Analysis Cache</span>
  </div>
  <div class="pop-row" use:tutorial={'timeline.settings'}>
    <span>Sample Rate</span>
    <span class="badge tabular">
      {projectStore.snapshot ? `${(projectStore.snapshot.compiled.sample_rate / 1000).toFixed(1)} kHz` : '—'}
    </span>
  </div>
  <div class="pop-row" use:tutorial={'timeline.settings'}>
    <span>Target Loudness</span>
    <span class="badge tabular">
      {projectStore.snapshot ? `${projectStore.snapshot.compiled.target_lufs.toFixed(1)} LUFS` : '—'}
    </span>
  </div>
  <div class="pop-row" use:tutorial={'timeline.settings'}>
    <span>True-Peak Ceiling</span>
    <span class="badge tabular">
      {projectStore.snapshot ? `${projectStore.snapshot.compiled.true_peak_ceiling_db.toFixed(1)} dBTP` : '—'}
    </span>
  </div>
  {#if transportStore.hasValidInOut}
    <button
      type="button"
      class="ui-btn full-w"
      use:tutorial={'timeline.clear-range'}
      onclick={() => transportStore.clearInOutRange()}
    >
      Clear In–Out Range ({transportStore.inBeat!.toFixed(1)}b–{transportStore.outBeat!.toFixed(1)}b)
    </button>
  {/if}
  <button
    type="button"
    class="ui-btn full-w"
    title="Delete cached track beatmarkers, peaks, and metadata JSON files"
    use:tutorial={'timeline.clear-cache'}
    onclick={() => projectStore.clearCache()}
  >
    Clear Track Analysis Cache
  </button>
</div>

<!-- Anchored Export Popover -->
<div
  bind:this={exportPopEl}
  id="djmix-export-popover"
  class="anchored-popover export-pop"
  {...({ popover: 'auto' } as Record<string, string>)}
  ontoggle={(e) => {
    if ((e as ToggleEvent).newState === 'open') {
      if (transportStore.hasValidInOut) {
        exportScope = 'range';
      } else {
        exportScope = 'full';
      }
      positionFallbackPopover(exportBtnEl, exportPopEl);
    }
  }}
>
  <div class="pop-header">
    <span>Render &amp; Export</span>
    <span class="badge tabular">{exportFormat === 'mp3' ? '320 kbps MP3' : '24-bit FLAC'}</span>
  </div>
  <div class="seg-group" role="group" aria-label="Export format">
    <button
      type="button"
      class="seg-btn"
      aria-pressed={exportFormat === 'flac'}
      onclick={() => (exportFormat = 'flac')}
    >
      FLAC (24-bit)
    </button>
    <button
      type="button"
      class="seg-btn"
      aria-pressed={exportFormat === 'mp3'}
      onclick={() => (exportFormat = 'mp3')}
    >
      MP3 (320 kbps)
    </button>
  </div>
  <label class="pop-row" use:tutorial={'timeline.export-name'}>
    <span>Bundle</span>
    <input
      type="text"
      class="ui-input export-input"
      bind:value={exportName}
      placeholder="export_folder"
    />
  </label>
  <div class="seg-group" role="group" aria-label="Export scope" use:tutorial={'timeline.export-scope'}>
    <button
      type="button"
      class="seg-btn"
      aria-pressed={exportScope === 'full'}
      onclick={() => (exportScope = 'full')}
    >
      Full Mix
    </button>
    <button
      type="button"
      class="seg-btn"
      aria-pressed={exportScope === 'range'}
      disabled={!transportStore.hasValidInOut}
      title={transportStore.hasValidInOut
        ? `Export ${transportStore.inBeat!.toFixed(2)}b – ${transportStore.outBeat!.toFixed(2)}b`
        : 'Press I and O (or Shift+Drag on the ruler) to mark an In–Out range'}
      onclick={() => (exportScope = 'range')}
    >
      {transportStore.hasValidInOut
        ? `In–Out (${transportStore.inBeat!.toFixed(1)}–${transportStore.outBeat!.toFixed(1)}b)`
        : 'In–Out Range'}
    </button>
  </div>
  <label class="check-line" use:tutorial={'timeline.export-cue'}>
    <input type="checkbox" bind:checked={includeCue} />
    <span>Include .cue sheet + Tracklist (.json / .txt)</span>
  </label>
  <button
    type="button"
    class="ui-btn primary full-w"
    disabled={!projectStore.snapshot || projectStore.isExporting}
    use:tutorial={'timeline.export-start'}
    onclick={handleStartExport}
  >
    {projectStore.isExporting
      ? `Rendering ${exportFormat === 'mp3' ? 'MP3' : '24-bit FLAC'}… ${Math.floor((projectStore.exportProgress ?? 0) * 100)}%`
      : 'Start Export'}
  </button>
  {#if projectStore.isExporting}
    <button type="button" class="ui-btn full-w" onclick={() => void projectStore.cancelExport()}>
      Cancel export
    </button>
  {/if}
</div>

<style>
  /* Tutorials switch: quiet when off, accent-filled with its name when on. */
  .tut-toggle {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    min-width: 24px;
    padding: 0 6px;
    border: 1px solid var(--border-strong);
    border-radius: 12px;
    background: transparent;
    color: var(--text-muted);
    font-size: 11px;
    cursor: pointer;
  }

  .tut-toggle:hover {
    color: var(--text-primary);
    border-color: var(--text-muted);
  }

  .tut-toggle:focus-visible {
    outline: 1px solid var(--border-focus);
    outline-offset: 1px;
  }

  .tut-mark {
    font-weight: 700;
    font-size: 12px;
    line-height: 1;
  }

  .tut-toggle.on {
    padding: 0 9px 0 7px;
    border-color: var(--accent-bright);
    background: color-mix(in srgb, var(--accent-bright) 18%, transparent);
    color: var(--text-primary);
  }

  .tut-toggle.on .tut-mark {
    color: var(--accent-bright);
  }

  .topbar {
    height: 40px;
    flex-shrink: 0;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 0 10px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
    user-select: none;
  }

  .cluster {
    display: flex;
    align-items: center;
    gap: 5px;
    min-width: 0;
  }

  .sep {
    width: 0;
    height: 18px;
    border-left: 1px solid var(--border-subtle);
    margin: 0 3px;
  }

  .icon-sq {
    padding: 0;
    width: 28px;
  }

  .play-fixed {
    min-inline-size: 84px;
  }


  .lcd {
    height: 26px;
    display: inline-flex;
    align-items: center;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    margin-left: 4px;
    overflow: hidden;
  }

  .lcd-cell {
    height: 100%;
    padding: 0 8px;
    display: inline-flex;
    align-items: center;
    border-right: 1px solid var(--border-subtle);
    font-size: 12px;
  }

  .lcd-cell:last-child {
    border-right: none;
  }

  .lcd-cell.time {
    min-inline-size: 74px;
    justify-content: flex-end;
  }

  .lcd-cell.bar {
    min-inline-size: 76px;
    color: var(--text-secondary);
  }

  .lcd-cell.bpm {
    min-inline-size: 98px;
    gap: 3px;
    padding: 0 5px;
    color: var(--accent-bright);
    font-weight: 600;
  }

  .lcd-bpm-input {
    width: 44px;
    padding: 1px 2px;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 3px;
    color: var(--accent-bright);
    font: inherit;
    font-weight: 600;
    text-align: right;
  }

  .lcd-bpm-input:focus {
    outline: none;
    background: var(--bg-surface);
    border-color: var(--accent-bright);
  }

  .lcd-bpm-input:disabled {
    opacity: 0.5;
    cursor: not-allowed;
  }

  .lcd-bpm-unit {
    font-size: 11px;
    color: var(--accent-bright);
    opacity: 0.9;
  }

  .lcd-step {
    width: 16px;
    height: 18px;
    padding: 0;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 3px;
    color: var(--text-secondary);
    font-size: 11px;
    line-height: 1;
    cursor: pointer;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  @media (hover: hover) {
    .lcd-bpm-input:hover:not(:disabled) {
      border-color: var(--border-strong);
    }

    .lcd-step:hover:not(:disabled) {
      background: var(--bg-control);
      color: var(--text-primary);
      border-color: var(--border-strong);
    }
  }

  .lcd-step:disabled {
    opacity: 0.35;
    cursor: not-allowed;
  }

  .lcd-live {
    margin-left: 2px;
    font-size: 10px;
    color: var(--text-secondary);
    font-weight: 500;
  }

  .settings-trigger {
    anchor-name: --settings-btn;
  }

  .export-trigger {
    anchor-name: --export-btn;
  }

  .anchored-popover {
    background: var(--bg-elevated);
    color: var(--text-primary);
    border: 1px solid var(--border-strong);
    border-radius: 6px;
    padding: 10px 12px;
  }

  .anchored-popover:popover-open {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .settings-pop {
    width: 248px;
    position-anchor: --settings-btn;
  }

  .export-pop {
    width: 288px;
    position-anchor: --export-btn;
  }

  @supports (position-area: block-end) {
    .anchored-popover {
      inset: auto;
      margin: 4px 0 0 0;
      position-area: block-end span-inline-start;
      position-try-fallbacks: flip-block, flip-inline, flip-block flip-inline;
    }
  }

  @supports not (position-area: block-end) {
    .anchored-popover {
      position: fixed;
      inset: auto;
      margin: 0;
    }
  }

  .pop-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10px;
    font-weight: 600;
    letter-spacing: 0.06em;
    text-transform: uppercase;
    color: var(--text-secondary);
  }

  .pop-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    color: var(--text-secondary);
  }

  .export-input {
    width: 176px;
  }

  .badge {
    font-size: 10px;
    padding: 2px 6px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 3px;
    color: var(--text-primary);
  }

  .view-switch {
    flex: 0 0 auto;
  }

  .view-switch .seg-btn {
    padding: 0 10px;
  }

  .seg-group {
    display: flex;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    padding: 2px;
    gap: 2px;
  }

  .seg-btn {
    flex: 1;
    height: 23px;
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

  .seg-btn[aria-disabled='true'] {
    opacity: 0.45;
    cursor: default;
  }

  .seg-btn:disabled {
    opacity: 0.4;
    cursor: not-allowed;
  }

  .check-line {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .full-w {
    width: 100%;
  }
</style>
