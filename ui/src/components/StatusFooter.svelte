<script lang="ts">
  import { formatBarBeat } from '../lib/manipSpecs';
  import { backendIpc } from '../ipc/client';
  import { revealLabel } from '../lib/platform';
  import { projectStore } from '../stores/project.svelte';
  import { libraryStore } from '../stores/library.svelte';
  import { uiStore } from '../stores/ui.svelte';
  import { tutorial } from '../tutorials/tutorial.ts';
</script>

<footer class="status-footer">
  <div class="status-left" use:tutorial={'app.status'}>
    {#if uiStore.tutorialHint && uiStore.tutorialMode}
      <span class="tut-hint">
        Tutorials are on: point at anything to learn about it. Click <strong>?</strong> at the top right (or press ?) to turn them off.
        <button type="button" class="tut-hint-close" aria-label="Close this hint" onclick={() => uiStore.dismissTutorialHint()}>×</button>
      </span>
    {/if}
    <span role="status">{projectStore.statusMessage}</span>
    {#if projectStore.lastExportDir && projectStore.statusMessage === `Exported bundle to ${projectStore.lastExportDir}`}
      <button
        type="button"
        class="reveal-pill"
        onclick={() => void backendIpc.revealPath(projectStore.lastExportDir!)}
      >
        {revealLabel}
      </button>
    {/if}
    {#if projectStore.error}
      <button
        type="button"
        class="err-pill"
        title="Click to dismiss error"
        onclick={() => (projectStore.error = null)}
      >
        Error: {projectStore.error} &times;
      </button>
    {/if}
  </div>

  <div class="telemetry tabular">
    {#if libraryStore.snapshot.analyzing || libraryStore.snapshot.pending > 0}
      <span class="lib-busy" title={libraryStore.snapshot.analyzing ?? 'Queued for background analysis'}>
        Library: {libraryStore.snapshot.ready}/{libraryStore.snapshot.total}
        {libraryStore.snapshot.analyzing ? ` (${libraryStore.snapshot.analyzing})` : ''}
      </span>
    {/if}
    {#if uiStore.hoverBeat !== null}
      <span>
        Hover: {formatBarBeat(uiStore.hoverBeat)} ({uiStore.hoverBeat.toFixed(2)}b)
      </span>
    {/if}
    <span class:free-snap={uiStore.altHeld}>
      {uiStore.altHeld ? 'Snap: Free (Alt)' : `Snap: ${uiStore.currentSnapStep()}b`}
    </span>
    <span class="diag-actions">
      <button
        type="button"
        class="reveal-pill"
        title="Send feature requests, annoyances, or feedback"
        onclick={() => uiStore.openDiagnostics('feedback')}
      >
        Feedback
      </button>
      <button
        type="button"
        class="reveal-pill"
        title="View or save timestamped diagnostic logs"
        onclick={() => uiStore.openDiagnostics('logs')}
      >
        Logs
      </button>
    </span>
  </div>
</footer>

<style>
  .status-footer {
    height: 24px;
    flex-shrink: 0;
    padding: 0 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    background: var(--bg-chrome);
    border-top: 1px solid var(--border-subtle);
    font-size: 11px;
    color: var(--text-secondary);
  }

  .tut-hint {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 0 4px 0 8px;
    border-radius: 9px;
    color: var(--text-primary);
    background: color-mix(in srgb, var(--accent-bright) 18%, transparent);
    white-space: nowrap;
  }

  .tut-hint-close {
    border: none;
    background: none;
    color: var(--text-secondary);
    cursor: pointer;
    font-size: 13px;
    line-height: 1;
    padding: 0 2px;
  }

  .tut-hint-close:hover {
    color: var(--text-primary);
  }

  .status-left {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    overflow: hidden;
    white-space: nowrap;
    text-overflow: ellipsis;
  }

  .reveal-pill {
    height: 18px;
    padding: 0 7px;
    background: var(--bg-control);
    border: 1px solid var(--border-subtle);
    border-radius: 3px;
    color: var(--text-primary);
    font-size: 10px;
    cursor: pointer;
    flex-shrink: 0;
  }

  .reveal-pill:hover {
    background: var(--bg-control-hover);
  }

  .err-pill {
    height: 18px;
    padding: 0 6px;
    background: rgba(248, 113, 113, 0.14);
    border: 1px solid var(--accent-danger);
    border-radius: 3px;
    color: var(--accent-danger);
    font-size: 10px;
    cursor: pointer;
    overflow: hidden;
    text-overflow: ellipsis;
    max-width: 420px;
  }

  .telemetry {
    display: flex;
    align-items: center;
    gap: 14px;
    flex-shrink: 0;
    font-size: 11px;
    user-select: none;
  }

  .free-snap {
    color: var(--accent-bright);
    font-weight: 600;
  }

  .lib-busy {
    color: var(--accent-primary);
    max-width: 240px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .diag-actions {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }
</style>
