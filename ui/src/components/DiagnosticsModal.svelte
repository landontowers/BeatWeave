<script lang="ts">
  import { onMount } from 'svelte';
  import { getVersion } from '@tauri-apps/api/app';
  import { save } from '@tauri-apps/plugin-dialog';
  import { backendIpc } from '../ipc/client';
  import type { DiagSummary } from '../ipc/types';
  import { FEEDBACK_FILE_FILTER, LOG_FILE_FILTER } from '../lib/dialogFilters';
  import { revealLabel } from '../lib/platform';
  import { setlistStore } from '../stores/setlist.svelte';
  import { uiStore } from '../stores/ui.svelte';

  const FEEDBACK_CATEGORIES = ['Feature Request', 'Annoyance', 'Bug / Issue', 'Other'] as const;

  let category = $state<string>('Feature Request');
  let title = $state('');
  let details = $state('');
  let feedbackSavedPath = $state<string | null>(null);
  let feedbackCopied = $state(false);
  let feedbackError = $state<string | null>(null);
  let savingFeedback = $state(false);

  let logSummary = $state<DiagSummary | null>(null);
  let logLoading = $state(false);
  let logSavedPath = $state<string | null>(null);
  let logError = $state<string | null>(null);
  let appVersion = $state('0.1.0-alpha.1');

  onMount(() => {
    void getVersion()
      .then((v) => {
        if (v) appVersion = v;
      })
      .catch(() => {
        // Running outside Tauri WebView
      });
  });

  const activeTab = $derived(uiStore.diagnosticsTab);
  const currentArea = $derived(setlistStore.view === 'setlist' ? 'Setlist View' : 'Transition Editor');

  function fileTimestamp(): string {
    const d = new Date();
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}-${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
  }

  async function refreshLogs() {
    logLoading = true;
    logError = null;
    try {
      logSummary = await backendIpc.diagSummary();
    } catch (e) {
      logError = e instanceof Error ? e.message : String(e);
    } finally {
      logLoading = false;
    }
  }

  $effect(() => {
    if (activeTab === 'logs') {
      void refreshLogs();
    }
  });

  function formatFeedbackMarkdown(): string {
    const lines = [
      '# BeatWeave Tester Feedback',
      '',
      `- **Category:** ${category}`,
      `- **Submitted:** ${new Date().toISOString()}`,
      `- **App Version:** v${appVersion}`,
      `- **Area:** ${currentArea}`,
    ];
    if (title.trim()) lines.push(`- **Summary:** ${title.trim()}`);
    lines.push('', '## Details', '', details.trim(), '');
    return lines.join('\n');
  }

  async function copyFeedback() {
    feedbackError = null;
    if (!title.trim() && !details.trim()) {
      feedbackError = 'Enter a summary or details first.';
      return;
    }
    try {
      await navigator.clipboard.writeText(formatFeedbackMarkdown());
      feedbackCopied = true;
      setTimeout(() => {
        feedbackCopied = false;
      }, 2500);
    } catch (e) {
      feedbackError = e instanceof Error ? e.message : String(e);
    }
  }

  const MAX_GITHUB_URL_LEN = 6000;

  async function openGitHubIssue() {
    feedbackError = null;
    if (!title.trim() && !details.trim()) {
      feedbackError = 'Enter a summary or details first.';
      return;
    }
    const issueTitle = title.trim() || `[${category}] Tester feedback`;
    const fullBody = formatFeedbackMarkdown();
    const url = new URL('https://github.com/landontowers/DjMixScripter/issues/new');
    url.searchParams.set('title', issueTitle);
    url.searchParams.set('body', fullBody);

    if (url.toString().length > MAX_GITHUB_URL_LEN) {
      // Truncate body to stay safely under GitHub/OS URL limits, and copy full text to clipboard.
      try {
        await navigator.clipboard.writeText(fullBody);
      } catch {
        // Ignore clipboard failure; still open with truncated body.
      }
      let truncated = fullBody;
      while (truncated.length > 200) {
        truncated = truncated.slice(0, Math.floor(truncated.length * 0.75));
        url.searchParams.set(
          'body',
          `${truncated}\n\n…(truncated to fit URL — full feedback copied to clipboard; paste here to replace)`,
        );
        if (url.toString().length <= MAX_GITHUB_URL_LEN) break;
      }
    }

    try {
      await backendIpc.openExternalUrl(url.toString());
    } catch (e) {
      feedbackError = e instanceof Error ? e.message : String(e);
    }
  }

  async function saveFeedbackFile() {
    feedbackError = null;
    feedbackSavedPath = null;
    if (!title.trim() && !details.trim()) {
      feedbackError = 'Enter a summary or details first.';
      return;
    }
    const dest = await save({
      filters: [FEEDBACK_FILE_FILTER],
      defaultPath: `beatweave-feedback-${fileTimestamp()}.md`,
    });
    if (typeof dest !== 'string') return;
    savingFeedback = true;
    try {
      const saved = await backendIpc.feedbackSave(dest, category, title, details, currentArea);
      feedbackSavedPath = saved;
    } catch (e) {
      feedbackError = e instanceof Error ? e.message : String(e);
    } finally {
      savingFeedback = false;
    }
  }

  async function saveLogsFile() {
    logError = null;
    logSavedPath = null;
    const dest = await save({
      filters: [LOG_FILE_FILTER],
      defaultPath: `beatweave-logs-${fileTimestamp()}.log`,
    });
    if (typeof dest !== 'string') return;
    logLoading = true;
    try {
      logSavedPath = await backendIpc.diagExportLog(dest);
    } catch (e) {
      logError = e instanceof Error ? e.message : String(e);
    } finally {
      logLoading = false;
    }
  }

  function handleKeydown(e: KeyboardEvent) {
    if (activeTab && e.key === 'Escape') {
      e.stopPropagation();
      uiStore.closeDiagnostics();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if activeTab}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div class="modal-backdrop" onclick={() => uiStore.closeDiagnostics()}>
    <div
      class="modal-card"
      role="dialog"
      aria-modal="true"
      aria-label="Tester Feedback and Diagnostic Logs"
      tabindex="-1"
      onclick={(e) => e.stopPropagation()}
    >
      <header class="modal-head">
        <div class="tabs" role="tablist">
          <button
            type="button"
            role="tab"
            class="tab-btn"
            class:active={activeTab === 'feedback'}
            aria-selected={activeTab === 'feedback'}
            onclick={() => uiStore.openDiagnostics('feedback')}
          >
            Send Feedback
          </button>
          <button
            type="button"
            role="tab"
            class="tab-btn"
            class:active={activeTab === 'logs'}
            aria-selected={activeTab === 'logs'}
            onclick={() => uiStore.openDiagnostics('logs')}
          >
            Diagnostic Logs
          </button>
        </div>
        <span class="head-right-meta">
          <span class="ver tabular">v{appVersion}</span>
          <button type="button" class="close-btn" aria-label="Close" onclick={() => uiStore.closeDiagnostics()}>
            &times;
          </button>
        </span>
      </header>

      {#if activeTab === 'feedback'}
        <div class="modal-body">
          <p class="hint">
            Share feature requests, annoyances, bugs, or general notes. Saved separately from diagnostic logs.
          </p>

          <div class="field-row">
            <label for="fb-category">Category</label>
            <select id="fb-category" bind:value={category}>
              {#each FEEDBACK_CATEGORIES as cat}
                <option value={cat}>{cat}</option>
              {/each}
            </select>
          </div>

          <div class="field-row">
            <label for="fb-title">Summary</label>
            <input
              id="fb-title"
              type="text"
              placeholder="Short title (optional)"
              bind:value={title}
            />
          </div>

          <div class="field-col">
            <label for="fb-details">Details (type or use OS dictation)</label>
            <textarea
              id="fb-details"
              rows="7"
              placeholder="Describe what you'd like changed, what felt annoying, or what happened…"
              bind:value={details}
            ></textarea>
          </div>

          {#if feedbackError}
            <p class="msg-err">{feedbackError}</p>
          {/if}
          {#if feedbackSavedPath}
            <p class="msg-ok">
              Saved to <code>{feedbackSavedPath}</code>
              <button type="button" class="inline-btn" onclick={() => void backendIpc.revealPath(feedbackSavedPath!)}>
                {revealLabel}
              </button>
            </p>
          {/if}

          <footer class="modal-actions">
            <button type="button" class="btn-secondary" onclick={() => void copyFeedback()}>
              {feedbackCopied ? 'Copied!' : 'Copy Feedback'}
            </button>
            <button
              type="button"
              class="btn-secondary"
              disabled={savingFeedback}
              onclick={() => void saveFeedbackFile()}
            >
              {savingFeedback ? 'Saving…' : 'Save Feedback File…'}
            </button>
            <button type="button" class="btn-primary" onclick={() => void openGitHubIssue()}>
              Submit on GitHub…
            </button>
          </footer>
        </div>
      {:else}
        <div class="modal-body">
          <p class="hint">
            Single timestamped <code>.log</code> file with errors, warnings, and performance timings from this device.
          </p>

          {#if logSummary}
            <div class="stats-bar tabular">
              <span>Events: <strong>{logSummary.total_events}</strong></span>
              <span>Errors: <strong class:err-num={logSummary.error_count > 0}>{logSummary.error_count}</strong></span>
              <span>Warnings: <strong>{logSummary.warn_count}</strong></span>
              <span>Perf: <strong>{logSummary.perf_count}</strong></span>
            </div>
          {/if}

          <pre class="log-preview scroller">{logSummary?.recent_lines.length
              ? logSummary.recent_lines.join('\n')
              : 'No events logged in this session yet.'}</pre>

          {#if logError}
            <p class="msg-err">{logError}</p>
          {/if}
          {#if logSavedPath}
            <p class="msg-ok">
              Saved to <code>{logSavedPath}</code>
              <button type="button" class="inline-btn" onclick={() => void backendIpc.revealPath(logSavedPath!)}>
                {revealLabel}
              </button>
            </p>
          {/if}

          <footer class="modal-actions">
            <button type="button" class="btn-secondary" disabled={logLoading} onclick={() => void refreshLogs()}>
              Refresh
            </button>
            {#if logSummary?.log_path}
              <button
                type="button"
                class="btn-secondary"
                onclick={() => void backendIpc.revealPath(logSummary!.log_path)}
              >
                {revealLabel}
              </button>
            {/if}
            <button type="button" class="btn-primary" disabled={logLoading} onclick={() => void saveLogsFile()}>
              {logLoading ? 'Saving…' : 'Save Logs…'}
            </button>
          </footer>
        </div>
      {/if}
    </div>
  </div>
{/if}

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 900;
    background: rgba(0, 0, 0, 0.62);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 20px;
  }

  .modal-card {
    width: min(640px, 100%);
    max-height: 85vh;
    display: flex;
    flex-direction: column;
    background: var(--bg-panel);
    border: 1px solid var(--border-strong);
    border-radius: 8px;
    box-shadow: 0 20px 50px rgba(0, 0, 0, 0.55);
    overflow: hidden;
  }

  .modal-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    background: var(--bg-chrome);
    border-bottom: 1px solid var(--border-subtle);
  }

  .tabs {
    display: flex;
    gap: 6px;
  }

  .tab-btn {
    padding: 5px 10px;
    border-radius: 5px;
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    cursor: pointer;
    font-weight: 500;
  }

  .tab-btn.active {
    background: var(--bg-control);
    border-color: var(--border-strong);
    color: var(--text-primary);
  }

  .close-btn {
    background: none;
    border: none;
    color: var(--text-secondary);
    font-size: 18px;
    line-height: 1;
    cursor: pointer;
    padding: 2px 6px;
  }

  .close-btn:hover {
    color: var(--text-primary);
  }

  .head-right-meta {
    display: inline-flex;
    align-items: center;
    gap: 8px;
  }

  .ver {
    font-size: 11px;
    color: var(--text-muted);
  }

  .modal-body {
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    overflow-y: auto;
  }

  .hint {
    margin: 0;
    color: var(--text-secondary);
    font-size: 12px;
  }

  .field-row {
    display: grid;
    grid-template-columns: 88px 1fr;
    align-items: center;
    gap: 8px;
  }

  .field-col {
    display: flex;
    flex-direction: column;
    gap: 5px;
  }

  label {
    color: var(--text-secondary);
    font-size: 11px;
  }

  input[type='text'],
  select,
  textarea {
    width: 100%;
    padding: 6px 8px;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    color: var(--text-primary);
    font-family: inherit;
    font-size: 12px;
  }

  textarea {
    resize: vertical;
    min-height: 120px;
    line-height: 1.45;
  }

  .stats-bar {
    display: flex;
    gap: 16px;
    padding: 6px 10px;
    background: var(--bg-chrome);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    font-size: 11px;
    color: var(--text-secondary);
  }

  .err-num {
    color: var(--accent-danger);
  }

  .log-preview {
    margin: 0;
    padding: 8px 10px;
    height: 220px;
    overflow: auto;
    background: var(--bg-canvas);
    border: 1px solid var(--border-subtle);
    border-radius: 4px;
    font-family: var(--font-mono);
    font-size: 11px;
    line-height: 1.4;
    color: var(--text-secondary);
    white-space: pre;
  }

  .msg-err {
    margin: 0;
    color: var(--accent-danger);
    font-size: 11px;
  }

  .msg-ok {
    margin: 0;
    color: var(--accent-success);
    font-size: 11px;
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }

  .inline-btn,
  .btn-secondary,
  .btn-primary {
    padding: 5px 11px;
    border-radius: 4px;
    cursor: pointer;
    font-size: 12px;
    border: 1px solid var(--border-strong);
  }

  .inline-btn {
    padding: 2px 7px;
    font-size: 11px;
    background: var(--bg-control);
    color: var(--text-primary);
  }

  .btn-secondary {
    background: var(--bg-control);
    color: var(--text-primary);
  }

  .btn-secondary:hover:not(:disabled) {
    background: var(--bg-control-hover);
  }

  .btn-primary {
    background: var(--accent-primary);
    border-color: var(--accent-primary);
    color: #fff;
    font-weight: 500;
  }

  .btn-primary:disabled,
  .btn-secondary:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .modal-actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding-top: 4px;
  }
</style>
