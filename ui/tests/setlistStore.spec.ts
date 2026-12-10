import { afterEach, describe, expect, test } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';

import type { ProjectSnapshot, SetlistEdit, SetlistView } from '../src/ipc/types';
import { projectStore } from '../src/stores/project.svelte';
import { selectionStore } from '../src/stores/selection.svelte';
import { setlistStore } from '../src/stores/setlist.svelte';
import { transportStore } from '../src/stores/transport.svelte';

function makeSnapshot(scriptPath: string, scriptText = 'initial script'): ProjectSnapshot {
  return {
    script_path: scriptPath,
    script_text: scriptText,
    compiled: {
      sample_rate: 48000,
      target_lufs: -14,
      true_peak_ceiling_db: -1,
      tempo_mode: 'AutoCrossfade',
      initial_bpm: 120,
      default_echo_beats: 1,
      fx_defaults: {
        gate_rate_beats: 0.5,
        gate_duty: 0.5,
        roll_beats: 0.25,
        crush_bits: 8,
        crush_downsample: 2,
        drive_amount: 0.5,
        flanger_rate_hz: 0.4,
        flanger_feedback: 0.5,
        phaser_rate_hz: 0.4,
        phaser_feedback: 0.5,
        chorus_rate_hz: 0.8,
        chorus_depth_ms: 6,
        duck_rate_beats: 1,
        duck_release: 0.5,
        autopan_rate_beats: 2,
        tremolo_rate_beats: 0.5,
        echo_beats: 1,
        echo_feedback: 0.5,
        echo_damping: 0.4,
        reverb_size: 0.7,
        reverb_damping: 0.5,
        shimmer_beats: 4,
        shimmer_feedback: 0.6,
        riser_res: 2,
        riser_style: 0,
        riser_pitch: 0,
        riser_range: 12,
        lpf_res: 0.7,
        hpf_res: 0.7,
      },
      decks: ['A', 'B'],
      fx_buses: ['F1'],
      tracks: {},
      placements: [],
      automations: [],
      markers: [],
    },
  };
}

function makeSetlist(overrides: Partial<SetlistView> = {}): SetlistView {
  return {
    path: '/sets/s.set',
    name: 'Friday Set',
    master_bpm: null,
    total_beats: 512,
    total_sec: 256,
    songs: [
      {
        uid: 1,
        hash: 'aa',
        file: 'aa.flac',
        path: '/music/aa.flac',
        title: 'Song A',
        artist: null,
        found: true,
        rendered: false,
        bpm: 120,
        body_bpm: 120,
        bpm_override: null,
        deck: 'A',
        start_beat: 0,
        start_sec: 0,
        duration_beats: 256,
        duration_sec: 128,
      },
      {
        uid: 2,
        hash: 'bb',
        file: 'bb.flac',
        path: '/music/bb.flac',
        title: 'Song B',
        artist: null,
        found: true,
        rendered: false,
        bpm: 120,
        body_bpm: 120,
        bpm_override: null,
        deck: 'B',
        start_beat: 240,
        start_sec: 120,
        duration_beats: 256,
        duration_sec: 128,
      },
    ],
    joints: [
      {
        from_uid: 1,
        to_uid: 2,
        kind: 'auto',
        choice: 'resolve',
        pinned_id: null,
        transition: {
          id: 't1',
          name: 'Auto',
          length: 16,
          exit: 240,
          entry: 0,
          is_default: false,
          revision: 1,
          effects: 0,
          clips: 0,
        },
        at_beat: 240,
        at_sec: 120,
        variants: [],
      },
    ],
    warnings: [],
    error: null,
    can_undo: false,
    can_redo: false,
    editing: null,
    live_rules: {
      lock_min_beats: 16,
      lock_min_sec: 8,
      started_guard_beats: 2,
    },
    chain: null,
    ...overrides,
  };
}

function resetStores() {
  setlistStore.setlist = null;
  setlistStore.notes = [];
  setlistStore.error = null;
  setlistStore.busy = null;
  setlistStore.replacingUid = null;
  setlistStore.view = 'setlist';
  projectStore.snapshot = null;
  projectStore.undoStack = [];
  projectStore.redoStack = [];
  projectStore.error = null;
  selectionStore.clearPlacementSelection();
  selectionStore.setClipboard([]);
  transportStore.isPlaying = false;
  transportStore.isPaused = false;
  transportStore.setInOutRange(null, null);
  transportStore.setLoopEnabled(false);
  // The store's private record of the open transition and its kept undo history.
  const internals = setlistStore as unknown as { openedTransition: unknown; editorHistory: unknown };
  internals.openedTransition = null;
  internals.editorHistory = null;
}

describe('setlistStore', () => {
  afterEach(() => {
    clearMocks();
    resetStores();
  });

  test('switching between transition editor and set view stops playback and restores undo/redo history', async () => {
    resetStores();
    const editing = {
      setlist: '/sets/s.set',
      from_uid: 1,
      to_uid: 2,
      kind: 'auto' as const,
      name: 'Auto',
      id: 't1',
      workspace: '/ws/tr.mix',
      track_uid: null,
    };
    const calls: string[] = [];
    let currentWsScript = 'initial script';

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      calls.push(cmd);
      if (cmd === 'setlist_open') return makeSetlist({ editing });
      if (cmd === 'setlist_preview') return '/sets/preview.mix';
      if (cmd === 'open_project') {
        const path = String(a.path);
        return makeSnapshot(path, path === '/ws/tr.mix' ? currentWsScript : 'preview script');
      }
      if (cmd === 'update_script_text') {
        currentWsScript = String(a.text);
        return makeSnapshot('/ws/tr.mix', currentWsScript);
      }
      if (cmd === 'stop_playback') return undefined;
      return null;
    });

    await setlistStore.open('/sets/s.set');
    expect(setlistStore.view).toBe('setlist');

    // Enter transition editor and record an edit on the undo stack.
    await setlistStore.show('transition');
    expect(setlistStore.view).toBe('transition');
    expect(projectStore.snapshot?.script_path).toBe('/ws/tr.mix');

    await projectStore.updateScript('edited v2', true);
    expect(projectStore.undoStack).toEqual(['initial script']);
    expect(projectStore.redoStack).toEqual([]);

    // Simulate active transition playback, then leave editor to inspect the whole set.
    transportStore.isPlaying = true;
    await setlistStore.show('set');
    expect(calls).toContain('stop_playback');
    expect(setlistStore.view).toBe('set');
    expect(projectStore.snapshot?.script_path).toBe('/sets/preview.mix');
    expect(transportStore.isPlaying).toBe(false);

    // Return to the transition editor: workspace script and undo stack are restored.
    await setlistStore.show('transition');
    expect(setlistStore.view).toBe('transition');
    expect(projectStore.snapshot?.script_path).toBe('/ws/tr.mix');
    expect(projectStore.snapshot?.script_text).toBe('edited v2');
    expect(projectStore.undoStack).toEqual(['initial script']);
    expect(projectStore.redoStack).toEqual([]);
  });

  test('switching setlists or opening a transition there settles the open transition first (UI-5)', async () => {
    resetStores();
    const editing = {
      setlist: '/sets/a.set',
      from_uid: 1,
      to_uid: 2,
      kind: 'auto' as const,
      name: 'Auto',
      id: 't1',
      workspace: '/ws/tr.mix',
      track_uid: null,
    };
    const calls: string[] = [];
    let answer = 'Cancel';
    let backendEditing: typeof editing | null = null;
    let wsText = 'ws v1';
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      calls.push(cmd);
      // Like the backend: a view shows the transition open only in its own setlist.
      const view = (path: string) =>
        makeSetlist({ path, editing: backendEditing?.setlist === path ? backendEditing : null });
      if (cmd === 'plugin:dialog|message') return answer;
      if (cmd === 'setlist_open') return view(String(a.path));
      if (cmd === 'setlist_new') return view(String(a.path));
      if (cmd === 'setlist_current') return view('/sets/a.set');
      if (cmd === 'transition_edit') {
        backendEditing = editing;
        wsText = 'ws v1';
        return '/ws/tr.mix';
      }
      if (cmd === 'transition_save') {
        backendEditing = null;
        return { view: view('/sets/a.set'), notes: [] };
      }
      if (cmd === 'transition_cancel') {
        backendEditing = null;
        return null;
      }
      if (cmd === 'open_project') return makeSnapshot(String(a.path), wsText);
      if (cmd === 'update_script_text') {
        wsText = String(a.text);
        return makeSnapshot('/ws/tr.mix', wsText);
      }
      return null;
    });

    await setlistStore.open('/sets/a.set');
    await setlistStore.editTransition(0);
    expect(setlistStore.view).toBe('transition');
    await projectStore.updateScript('ws v2', true);
    expect(setlistStore.transitionDirty).toBe(true);

    // Cancel: setlist A stays open, the edit with it.
    answer = 'Cancel';
    calls.length = 0;
    await setlistStore.open('/sets/b.set');
    expect(calls).not.toContain('setlist_open');
    expect(setlistStore.setlist?.path).toBe('/sets/a.set');
    await setlistStore.create('/sets/c.set');
    expect(calls).not.toContain('setlist_new');

    // Save: the transition is saved into A before B opens.
    answer = 'Save';
    calls.length = 0;
    await setlistStore.open('/sets/b.set');
    expect(calls.indexOf('transition_save')).toBeGreaterThanOrEqual(0);
    expect(calls.indexOf('transition_save')).toBeLessThan(calls.indexOf('setlist_open'));
    expect(setlistStore.setlist?.path).toBe('/sets/b.set');
    expect(setlistStore.transitionDirty).toBe(false);

    // Back in A with an edited transition, opening B with Don't Save closes it unsaved.
    await setlistStore.open('/sets/a.set');
    await setlistStore.editTransition(0);
    await projectStore.updateScript('ws v3', true);
    answer = 'Don’t Save';
    calls.length = 0;
    await setlistStore.open('/sets/b.set');
    expect(calls).toContain('transition_cancel');
    expect(calls).not.toContain('transition_save');
    expect(setlistStore.setlist?.path).toBe('/sets/b.set');

    // The backend still has a transition open in A while B shows (its view hides it): an Edit
    // in B must still ask, rather than overwrite the working file.
    await setlistStore.open('/sets/a.set');
    await setlistStore.editTransition(0);
    await projectStore.updateScript('ws v4', true);
    setlistStore.setlist = makeSetlist({ path: '/sets/b.set' });
    answer = 'Cancel';
    calls.length = 0;
    await setlistStore.editTransition(0);
    expect(calls).toContain('plugin:dialog|message');
    expect(calls).not.toContain('transition_edit');
  });

  test('edits execute sequentially through the store queue so older calls never overwrite newer ones', async () => {
    resetStores();
    const seenNames: string[] = [];
    let releaseFirst: ((v: SetlistView) => void) | null = null;

    mockIPC((cmd, args) => {
      if (cmd !== 'setlist_edit') return null;
      const edit = (args as { edit: SetlistEdit }).edit;
      if (edit.kind === 'rename') {
        seenNames.push(edit.name);
        if (edit.name === 'First') {
          return new Promise<SetlistView>((resolve) => {
            releaseFirst = resolve;
          });
        }
        return makeSetlist({ name: edit.name });
      }
      return makeSetlist();
    });

    const firstDone = setlistStore.edit({ kind: 'rename', name: 'First' });
    const secondDone = setlistStore.edit({ kind: 'rename', name: 'Second' });

    // Give microtasks time to schedule: the queue must hold the second edit until the first settles.
    await Promise.resolve();
    await Promise.resolve();
    expect(seenNames).toEqual(['First']);
    expect(releaseFirst).not.toBeNull();
    expect(setlistStore.busy).not.toBeNull();

    releaseFirst!(makeSetlist({ name: 'First' }));
    await Promise.all([firstDone, secondDone]);

    expect(seenNames).toEqual(['First', 'Second']);
    expect(setlistStore.setlist?.name).toBe('Second');
    expect(setlistStore.busy).toBeNull();
  });

  test('failed edits record error and clear busy, while open clears stale notes and replacingUid', async () => {
    resetStores();
    setlistStore.notes = ['Stale note'];
    setlistStore.replacingUid = 99;

    mockIPC((cmd, args) => {
      if (cmd === 'setlist_open') return makeSetlist();
      if (cmd === 'setlist_edit') {
        const edit = (args as { edit: SetlistEdit }).edit;
        if (edit.kind === 'rename' && edit.name === 'Bad') {
          throw 'disk full';
        }
        return makeSetlist({ name: edit.kind === 'rename' ? edit.name : 'Recovered' });
      }
      return null;
    });

    await setlistStore.open('/sets/s.set');
    expect(setlistStore.notes).toEqual([]);
    expect(setlistStore.replacingUid).toBeNull();

    await setlistStore.edit({ kind: 'rename', name: 'Bad' });
    expect(setlistStore.error).toContain('disk full');
    expect(setlistStore.busy).toBeNull();

    // Queue remains healthy for subsequent edits.
    await setlistStore.edit({ kind: 'rename', name: 'Recovered' });
    expect(setlistStore.error).toBeNull();
    expect(setlistStore.setlist?.name).toBe('Recovered');
  });

  test('playFrom while editing in timeline preserves transition editor undo/redo stacks (UI-14)', async () => {
    resetStores();
    const editing = {
      setlist: '/sets/s.set',
      from_uid: 1,
      to_uid: 2,
      kind: 'auto' as const,
      name: 'Auto',
      id: 't1',
      workspace: '/ws/tr.mix',
      track_uid: null,
    };
    let wsText = 'ws v1';

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === 'setlist_open') return makeSetlist({ editing });
      if (cmd === 'setlist_preview') return '/sets/preview.mix';
      if (cmd === 'open_project') {
        const path = String(a.path);
        return makeSnapshot(path, path === '/ws/tr.mix' ? wsText : 'preview');
      }
      if (cmd === 'update_script_text') {
        wsText = String(a.text);
        return makeSnapshot('/ws/tr.mix', wsText);
      }
      if (cmd === 'play_range' || cmd === 'stop_playback') return undefined;
      return null;
    });

    await setlistStore.open('/sets/s.set');
    await setlistStore.show('transition');
    await projectStore.updateScript('ws v2', true);
    expect(projectStore.undoStack).toEqual(['ws v1']);

    // Simulate switching to setlist and clicking Play from the setlist view.
    setlistStore.setView('setlist');
    await setlistStore.playFrom(0);
    expect(projectStore.snapshot?.script_path).toBe('/sets/preview.mix');

    // Returning to Transition restores the saved editor history.
    await setlistStore.show('transition');
    expect(projectStore.snapshot?.script_path).toBe('/ws/tr.mix');
    expect(projectStore.undoStack).toEqual(['ws v1']);
  });

  test('timeline undo/redo drops key-repeat calls while busy, preserves stacks on failure, and clears on adoptSnapshot (UI-9, UI-15)', async () => {
    resetStores();
    let releaseFirst: ((snap: ProjectSnapshot) => void) | null = null;
    let calls = 0;

    mockIPC((cmd, args) => {
      if (cmd !== 'update_script_text') return null;
      calls += 1;
      const text = String((args as { text: string }).text);
      if (text === 'bad step') throw 'compile error';
      return new Promise<ProjectSnapshot>((resolve) => {
        releaseFirst = resolve;
      });
    });

    projectStore.snapshot = makeSnapshot('/ws/tr.mix', 'v3');
    projectStore.undoStack = ['v1', 'v2'];
    projectStore.redoStack = [];

    const u1 = projectStore.undo();
    const u2 = projectStore.undo(); // key-repeat while u1 is still in flight
    await Promise.resolve();
    expect(calls).toBe(1);
    expect(projectStore.undoStack).toEqual(['v1', 'v2']);
    expect(projectStore.redoStack).toEqual([]);

    releaseFirst!(makeSnapshot('/ws/tr.mix', 'v2'));
    await Promise.all([u1, u2]);
    expect(projectStore.undoStack).toEqual(['v1']);
    expect(projectStore.redoStack).toEqual(['v3']);
    expect(projectStore.snapshot?.script_text).toBe('v2');

    // Failed undo leaves stacks untouched.
    projectStore.undoStack = ['v1', 'bad step'];
    await projectStore.undo();
    expect(projectStore.error).toContain('compile error');
    expect(projectStore.undoStack).toEqual(['v1', 'bad step']);
    expect(projectStore.redoStack).toEqual(['v3']);

    // Live setlist reload replaces the script and clears stale undo/redo history, while
    // snapshots for another document or older generation are ignored.
    projectStore.snapshot = { ...makeSnapshot('/sets/preview.mix', 'cur'), generation: 5 };
    projectStore.undoStack = ['old'];
    await projectStore.adoptSnapshot({ ...makeSnapshot('/ws/other.mix', 'wrong'), generation: 99 });
    expect(projectStore.snapshot?.script_text).toBe('cur');
    await projectStore.adoptSnapshot({ ...makeSnapshot('/sets/preview.mix', 'stale'), generation: 3 });
    expect(projectStore.snapshot?.script_text).toBe('cur');
    await projectStore.adoptSnapshot({ ...makeSnapshot('/sets/preview.mix', 'live set'), generation: 6 });
    expect(projectStore.snapshot?.script_text).toBe('live set');
    expect(projectStore.undoStack).toEqual([]);
    expect(projectStore.redoStack).toEqual([]);
  });

  test('exportBundle and importBundle update setlist store state and notes cleanly', async () => {
    resetStores();
    const importedView = makeSetlist({ name: 'Transferred Set', path: '/dest/Transferred Set/Transferred Set.set' });
    mockIPC((cmd, args) => {
      if (cmd === 'setlist_export_bundle') {
        expect(args).toEqual({ destPath: '/tmp/out.djmix.zip', includeSongs: false, includeStems: true });
        return { path: '/tmp/out.djmix.zip', songs: 0, transitions: 1, media: 1, grids: 1, stems: 1 };
      }
      if (cmd === 'setlist_import_bundle') {
        expect(args).toEqual({ bundlePath: '/tmp/out.djmix.zip', destDir: '/dest' });
        return {
          view: importedView,
          setlist_path: importedView.path,
          songs_extracted: 0,
          transitions_saved: 1,
          transitions_reused: 0,
          media_restored: 1,
          grids_set: 1,
          stems_restored: 1,
          notes: [],
        };
      }
      return null;
    });

    const exported = await setlistStore.exportBundle('/tmp/out.djmix.zip', false, true);
    expect(exported?.songs).toBe(0);
    expect(setlistStore.bundleExported?.path).toBe('/tmp/out.djmix.zip');

    await setlistStore.importBundle('/tmp/out.djmix.zip', '/dest');
    expect(setlistStore.bundleExported).toBeNull();
    expect(setlistStore.setlist?.name).toBe('Transferred Set');
    expect(setlistStore.notesTitle).toContain('1 transition(s) saved');
    expect(setlistStore.notes).toEqual(['Everything was transferred identically.']);
  });

  test('selectionStore and transportStore maintain explicit selection, loop, and deck-mute contracts', async () => {
    resetStores();

    // selectionStore: select, toggle, prune
    selectionStore.selectPlacement(10, 'replace');
    selectionStore.selectPlacement(20, 'add');
    expect(selectionStore.selectedPlacementIds).toEqual([10, 20]);
    expect(selectionStore.selectedPlacementId).toBe(20);
    selectionStore.setLoopRegion({ placementId: 20, startBeat: 4, endBeat: 12 });
    selectionStore.prune(new Set([10]));
    expect(selectionStore.selectedPlacementIds).toEqual([10]);
    expect(selectionStore.loopRegion).toBeNull();

    // transportStore: In-Out validation, cursor preview, playRange forwarding renderOptions
    let lastPlayArgs: Record<string, unknown> | null = null;
    mockIPC((cmd, args) => {
      if (cmd === 'beat_to_seconds') {
        const beat = Number((args as { beat: number }).beat);
        return { sec: beat * 0.5, bpm: 120 };
      }
      if (cmd === 'play_range') {
        lastPlayArgs = args as Record<string, unknown>;
        return undefined;
      }
      if (cmd === 'stop_playback') return undefined;
      return null;
    });

    transportStore.bindDocument(true, [0, 32, 64], { sec: 0, bpm: 120 });
    transportStore.setCursorPreview(16);
    expect(transportStore.cursorBeat).toBe(16);
    expect(transportStore.cursorSec).toBe(8);

    transportStore.setInOutRange(8, 24);
    expect(transportStore.hasValidInOut).toBe(true);
    await transportStore.toggleMuteDeck('B');
    await transportStore.setLoop(true);
    await transportStore.play();
    expect(transportStore.isPlaying).toBe(true);
    expect(lastPlayArgs).toMatchObject({
      startSec: 8,
      endSec: 12,
      loopRange: true,
      loopStartSec: 4,
      options: { solo_deck: null, muted_decks: ['B'], click_track: false },
    });
    // Cursor outside [4, 12) jumps playback start to loopStartSec (4s).
    transportStore.setCursorPreview(0);
    await transportStore.play();
    expect(lastPlayArgs).toMatchObject({ startSec: 4, endSec: 12, loopStartSec: 4 });
    await transportStore.stop();
    expect(transportStore.isPlaying).toBe(false);
  });
});
