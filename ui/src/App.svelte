<script lang="ts">
  import { onMount } from 'svelte';
  import { backendIpc } from './ipc/client';
  import { projectStore } from './stores/project.svelte';
  import { selectionStore } from './stores/selection.svelte';
  import { transportStore } from './stores/transport.svelte';
  import {
    DOCK_DEFAULT_WIDTH,
    DOCK_MAX_WIDTH,
    DOCK_MIN_WIDTH,
    uiStore,
  } from './stores/ui.svelte';
  import TopTransportBar from './components/TopTransportBar.svelte';
  import ConsoleDock from './components/ConsoleDock.svelte';
  import TimelineCanvas from './components/TimelineCanvas.svelte';
  import StatusFooter from './components/StatusFooter.svelte';
  import DiagnosticsModal from './components/DiagnosticsModal.svelte';
  import { installGlobalErrorHandlers, logUiPerf } from './lib/diagnostics';
  import SetlistView from './components/SetlistView.svelte';
  import SetlistBar from './components/SetlistBar.svelte';
  import TutorialLayer from './components/TutorialLayer.svelte';
  import { setlistStore } from './stores/setlist.svelte';
  import { libraryStore } from './stores/library.svelte';
  import { applyFxSettingsSchema } from './lib/manipSpecs';

  let topBarRef = $state<ReturnType<typeof TopTransportBar> | null>(null);

  // Console Dock resize handle: drag, arrow keys, double-click to reset.
  let dockDrag: { startX: number; startWidth: number } | null = null;

  function handleDockResizeDown(e: PointerEvent) {
    if (e.button !== 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    dockDrag = { startX: e.clientX, startWidth: uiStore.dockWidth };
    uiStore.dockResizing = true;
  }

  function handleDockResizeMove(e: PointerEvent) {
    if (!dockDrag) return;
    uiStore.setDockWidth(dockDrag.startWidth + e.clientX - dockDrag.startX);
  }

  function handleDockResizeUp(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    if (el.hasPointerCapture(e.pointerId)) el.releasePointerCapture(e.pointerId);
    if (!dockDrag) return;
    dockDrag = null;
    uiStore.dockResizing = false;
    uiStore.setDockWidth(uiStore.dockWidth, true);
  }

  function handleDockResizeKey(e: KeyboardEvent) {
    const step = e.shiftKey ? 64 : 16;
    if (e.key === 'ArrowLeft') uiStore.setDockWidth(uiStore.dockWidth - step, true);
    else if (e.key === 'ArrowRight') uiStore.setDockWidth(uiStore.dockWidth + step, true);
    else if (e.key === 'Home') uiStore.setDockWidth(DOCK_MIN_WIDTH, true);
    else if (e.key === 'End') uiStore.setDockWidth(DOCK_MAX_WIDTH, true);
    else return;
    e.preventDefault();
    e.stopPropagation();
  }

  /** Keys on the setlist screen: its own undo and redo, and Esc to cancel a replace. */
  function handleSetlistKeyDown(e: KeyboardEvent) {
    const t = e.target as HTMLElement | null;
    const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT');
    const mod = e.ctrlKey || e.metaKey;
    const key = e.key.toLowerCase();
    if (e.key === 'Escape' && setlistStore.replacingUid !== null) {
      setlistStore.replacingUid = null;
    } else if (!typing && mod && (key === 'y' || (key === 'z' && e.shiftKey))) {
      e.preventDefault();
      void setlistStore.redo();
    } else if (!typing && mod && key === 'z') {
      e.preventDefault();
      void setlistStore.undo();
    } else if (!typing && e.key === ' ' && !mod && setlistStore.setlist && !setlistStore.setlist.error) {
      if (t?.tagName === 'BUTTON') return;
      e.preventDefault();
      void (setlistStore.live && transportStore.isPlaying ? setlistStore.pause() : setlistStore.playOrResume());
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    uiStore.altHeld = e.altKey;
    uiStore.ctrlHeld = e.ctrlKey || e.metaKey;
    if (e.key === '?' && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const t = e.target as HTMLElement | null;
      const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable);
      if (!typing) {
        e.preventDefault();
        uiStore.setTutorialMode(!uiStore.tutorialMode);
        return;
      }
    }
    // Ctrl+1, 2, 3: the setlist, the transition being edited, the whole set.
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && ['1', '2', '3'].includes(e.key)) {
      e.preventDefault();
      void setlistStore.show(e.key === '1' ? 'setlist' : e.key === '2' ? 'transition' : 'set');
      return;
    }
    if (setlistStore.view === 'setlist') {
      handleSetlistKeyDown(e);
      return;
    }

    if (e.key === 'Escape') {
      // Cancels the most specific thing first; with nothing else to cancel, it deselects the
      // selected effect so clicks go back to selecting and moving songs.
      let cancelled = uiStore.canvasDragActive;
      uiStore.triggerCancelDrag();
      if (selectionStore.loopSelectMode || selectionStore.loopRegion) {
        selectionStore.setLoopSelectMode(false);
        cancelled = true;
      }
      if (uiStore.selectedKeyframe) {
        uiStore.selectedKeyframe = null;
        cancelled = true;
      }
      if (!cancelled && projectStore.libraryAction) {
        projectStore.libraryAction = null;
        cancelled = true;
      }
      const t = e.target as HTMLElement | null;
      const typing = t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable);
      const popoverOpen = Boolean(document.querySelector('[popover]:popover-open'));
      if (!cancelled && !typing && !popoverOpen) {
        if (projectStore.activeManipulation !== 'all') {
          projectStore.deselectEffect();
        } else if (selectionStore.selectedPlacementIds.length > 0) {
          selectionStore.clearPlacementSelection();
        }
      }
      return;
    }

    const target = e.target as HTMLElement | null;
    const inTextInput =
      target &&
      (target.tagName === 'INPUT' ||
        target.tagName === 'TEXTAREA' ||
        target.tagName === 'SELECT' ||
        target.isContentEditable);

    const mod = e.ctrlKey || e.metaKey;
    const keyLower = e.key.toLowerCase();

    if (mod && keyLower === 'a' && !inTextInput) {
      e.preventDefault();
      projectStore.selectAllPlacements();
      return;
    }
    if (mod && !e.shiftKey && !e.altKey && !inTextInput && projectStore.snapshot) {
      // Leave text the user has selected (in the script view, say) to the system clipboard.
      const textSelected = (window.getSelection()?.toString() ?? '') !== '';
      if (keyLower === 'c' && !textSelected && selectionStore.selectedPlacementIds.length > 0) {
        e.preventDefault();
        void projectStore.copySelectedPlacements();
        return;
      }
      if (keyLower === 'x' && !textSelected && selectionStore.selectedPlacementIds.length > 0) {
        e.preventDefault();
        void projectStore.cutSelectedPlacements();
        return;
      }
      if (keyLower === 'v' && selectionStore.clipboard.length > 0) {
        e.preventDefault();
        void projectStore.pasteClipboard(uiStore.snapBeat(transportStore.cursorBeat));
        return;
      }
    }
    if (mod && keyLower === 'z' && !inTextInput) {
      e.preventDefault();
      if (e.shiftKey) {
        void projectStore.redo();
      } else {
        void projectStore.undo();
      }
      return;
    }
    if (mod && keyLower === 'y' && !inTextInput) {
      e.preventDefault();
      void projectStore.redo();
      return;
    }
    if (inTextInput) return;

    if (mod && keyLower === 'e') {
      e.preventDefault();
      topBarRef?.toggleExportPopover();
      return;
    }

    if (e.code === 'Space') {
      if (target?.tagName === 'BUTTON' || target?.tagName === 'SUMMARY' || target?.getAttribute('role') === 'button') {
        return;
      }
      e.preventDefault();
      if (e.shiftKey) {
        void transportStore.stop();
      } else {
        void transportStore.togglePlayPause();
      }
    } else if (e.key === 'Home') {
      e.preventDefault();
      void transportStore.skipToMixStart();
    } else if (e.key === 'End') {
      e.preventDefault();
      void transportStore.skipToMixEnd();
    } else if (e.key === '[' || e.key === 'PageUp') {
      e.preventDefault();
      void transportStore.skipPrevSong();
    } else if (e.key === ']' || e.key === 'PageDown') {
      e.preventDefault();
      void transportStore.skipNextSong();
    } else if (keyLower === 'l') {
      e.preventDefault();
      transportStore.toggleLoop();
    } else if (keyLower === 'f') {
      e.preventDefault();
      uiStore.followPlayhead = !uiStore.followPlayhead;
    } else if (keyLower === 'b') {
      e.preventDefault();
      uiStore.dockCollapsed = !uiStore.dockCollapsed;
    } else if (keyLower === 'z') {
      e.preventDefault();
      uiStore.zoomToFit();
    } else if (keyLower === 'i') {
      e.preventDefault();
      transportStore.setInPointAtCursor();
    } else if (keyLower === 'o') {
      e.preventDefault();
      transportStore.setOutPointAtCursor();
    } else if (e.key === '0') {
      void transportStore.toggleSoloDeck(null);
    } else if (e.key === '1' || e.key === '2' || e.key === '3' || e.key === '4') {
      const idx = Number(e.key) - 1;
      const deck = projectStore.snapshot?.compiled.decks[idx];
      if (deck) {
        void transportStore.toggleSoloDeck(deck);
      }
    } else if (e.key === 'Delete' || e.key === 'Backspace') {
      if (uiStore.selectedKeyframe) {
        e.preventDefault();
        const origin = uiStore.selectedKeyframe.origin;
        uiStore.selectedKeyframe = null;
        void projectStore.patchAst({ kind: 'DeleteKeyframe', origin });
      } else if (selectionStore.selectedPlacementIds.length > 0) {
        e.preventDefault();
        void projectStore.removePlacements([...selectionStore.selectedPlacementIds]);
      }
    }
  }

  function handleKeyUp(e: KeyboardEvent) {
    uiStore.altHeld = e.altKey;
    uiStore.ctrlHeld = e.ctrlKey || e.metaKey;
  }

  function handleWindowBlur() {
    uiStore.altHeld = false;
    uiStore.ctrlHeld = false;
  }

  onMount(() => {
    const uninstallErrors = installGlobalErrorHandlers();
    logUiPerf('ui.mount', performance.now());
    window.addEventListener('keydown', handleKeyDown);
    window.addEventListener('keyup', handleKeyUp);
    window.addEventListener('blur', handleWindowBlur);
    void libraryStore.init({
      onUpdated: (snap) => {
        void projectStore.relinkMissingTracks(snap);
        if (setlistStore.setlist && (setlistStore.setlist.error || setlistStore.setlist.songs.some((s) => !s.found))) {
          void setlistStore.refresh();
        }
      },
      onStatus: (message) => (projectStore.statusMessage = message),
      onError: (message) => (projectStore.error = message),
    });
    void setlistStore.init();
    void backendIpc
      .getFxSettings()
      .then(applyFxSettingsSchema)
      .catch(() => {
        // Running outside Tauri WebView
      });

    let unlisten: (() => void) | undefined;
    backendIpc
      .onProjectUpdated((snap) => {
        void projectStore.adoptSnapshot(snap);
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        // Running outside Tauri WebView
      });

    return () => {
      uninstallErrors();
      window.removeEventListener('keydown', handleKeyDown);
      window.removeEventListener('keyup', handleKeyUp);
      window.removeEventListener('blur', handleWindowBlur);
      unlisten?.();
      libraryStore.disposeListener();
    };
  });
</script>

<div class="app-shell">
  <TopTransportBar bind:this={topBarRef} />
  {#if setlistStore.view === 'setlist'}
    <SetlistView />
  {:else}
  <SetlistBar />
  <div class="workspace">
    <ConsoleDock />
    {#if !uiStore.dockCollapsed}
      <!-- A focusable separator is the ARIA window-splitter pattern (an interactive widget);
           Svelte's checker treats every separator as static. -->
      <!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
      <div
        class="dock-resizer"
        class:active={uiStore.dockResizing}
        role="separator"
        aria-orientation="vertical"
        aria-controls="console-dock"
        aria-label="Resize Console Dock"
        aria-valuemin={DOCK_MIN_WIDTH}
        aria-valuemax={DOCK_MAX_WIDTH}
        aria-valuenow={uiStore.dockWidth}
        tabindex="0"
        title="Drag to resize the Inspector; double-click to reset"
        onpointerdown={handleDockResizeDown}
        onpointermove={handleDockResizeMove}
        onpointerup={handleDockResizeUp}
        onpointercancel={handleDockResizeUp}
        ondblclick={() => uiStore.setDockWidth(DOCK_DEFAULT_WIDTH, true)}
        onkeydown={handleDockResizeKey}
      ></div>
    {/if}
    <TimelineCanvas />
  </div>
  {/if}
  <StatusFooter />
</div>
<DiagnosticsModal />
<TutorialLayer />

<style>
  .app-shell {
    width: 100vw;
    height: 100vh;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: var(--bg-canvas);
  }

  .workspace {
    flex: 1;
    min-height: 0;
    min-width: 0;
    display: flex;
    overflow: hidden;
  }

  /* Sits over the dock's right border; a thin highlight shows on hover, focus and drag. */
  .dock-resizer {
    flex: 0 0 7px;
    margin: 0 -4px 0 -3px;
    position: relative;
    z-index: 5;
    cursor: col-resize;
    touch-action: none;
  }

  .dock-resizer::after {
    content: '';
    position: absolute;
    top: 0;
    bottom: 0;
    left: 2px;
    width: 3px;
    background: transparent;
  }

  .dock-resizer.active::after,
  .dock-resizer:focus-visible::after {
    background: var(--accent-bright);
  }

  .dock-resizer:focus-visible {
    outline: none;
  }

  @media (hover: hover) {
    .dock-resizer:hover::after {
      background: var(--border-strong);
    }
  }
</style>
