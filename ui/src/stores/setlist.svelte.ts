import { message } from '@tauri-apps/plugin-dialog';
import { EXPORT_CANCELLED, backendIpc } from '../ipc/client';
import type { BundleExported, ChainEdit, ExportFormat, SetlistEdit, SetlistExported, SetlistView } from '../ipc/types';
import { fmtBars } from '../lib/format';
import { liveZones, moveTarget, type LiveZones } from '../lib/setlistMoves';
import { projectStore } from './project.svelte';
import { transportStore } from './transport.svelte';

/**
 * The three screens: the setlist (songs in order and the transitions between them), the
 * transition editor (one transition's two songs and its clips, in the timeline), and the set
 * (the whole set built from its transitions, in the timeline: changes there are not kept).
 */
export type AppView = 'setlist' | 'transition' | 'set';

/** The timeline's undo history for the transition being edited, kept while the set is shown. */
type EditorHistory = { workspace: string; script: string; undo: string[]; redo: string[] };

class SetlistStore {
  /** Always the setlist at launch: the other two need a transition open or the set built. */
  view = $state<AppView>('setlist');
  /**
   * How far down the setlist view was scrolled, per setlist file: the view is rebuilt on
   * coming back from the editor, and picks up where it was left.
   */
  readonly setlistScroll = new Map<string, number>();
  setlist = $state<SetlistView | null>(null);
  /** What is in progress, in words (null when idle). */
  busy = $state<string | null>(null);
  error = $state<string | null>(null);
  /** What an import or a transition save could not keep, under a heading. */
  notes = $state<string[]>([]);
  notesTitle = $state('');
  /** The path of the setlist mix the timeline is playing, when it is. */
  previewPath = $state<string | null>(null);
  /** The song waiting for a library pick to replace it. */
  replacingUid = $state<number | null>(null);
  /** Album art thumbnails by song fingerprint: a data URL, or null for none. */
  art = $state<Record<string, string | null>>({});
  private artAsked = new Set<string>();
  /** Larger art for the Now Playing card, by song fingerprint (null: none). */
  covers = $state<Record<string, string | null>>({});
  private coversAsked = new Set<string>();

  /** Fetches a song's art once; it lands in `art`. */
  requestArt(song: { hash: string; path: string | null }) {
    if (!song.path || this.artAsked.has(song.hash)) return;
    this.artAsked.add(song.hash);
    backendIpc
      .songArt(song.hash, song.path)
      .then((url) => (this.art[song.hash] = url))
      .catch(() => (this.art[song.hash] = null));
  }

  /** Fetches a song's cover-size art once; it lands in `covers`. */
  requestCover(song: { hash: string; path: string | null }) {
    if (!song.path || this.coversAsked.has(song.hash)) return;
    this.coversAsked.add(song.hash);
    backendIpc
      .songCover(song.hash, song.path)
      .then((url) => (this.covers[song.hash] = url))
      .catch(() => (this.covers[song.hash] = null));
  }

  /** Shows `view` as it is: whatever the timeline has loaded stays loaded. See [`show`]. */
  setView(view: AppView) {
    // Leaving the editor stops the transition playing there (a playing setlist plays on).
    if (this.view === 'transition' && view !== 'transition') {
      void this.stopTransition();
      if (this.editingInTimeline) this.restoreLoop();
    }
    this.view = view;
  }

  /** Whether the Transition view has a transition to show. */
  get canShowTransition(): boolean {
    return Boolean(this.setlist?.editing);
  }

  /** Whether the Set view can build the set. */
  get canShowSet(): boolean {
    return Boolean(this.setlist && this.setlist.songs.length > 0 && !this.setlist.error);
  }

  private editorHistory: EditorHistory | null = null;

  /**
   * Goes to `view`, loading what it shows into the timeline: the transition being edited (its
   * working file, with its undo history as it was left), or the set built from its saved
   * transitions. One engine plays both, so switching between them stops what plays.
   */
  async show(view: AppView) {
    if (view === this.view && (view === 'setlist' || this.shows(view))) return;
    if (view === 'setlist') {
      this.setView('setlist');
      return;
    }
    if (view === 'transition') {
      const editing = this.setlist?.editing;
      if (!editing) return;
      if (!this.editingInTimeline) {
        if (transportStore.isPlaying || transportStore.isPaused) await transportStore.stop();
        await projectStore.openProject(editing.workspace);
        if (!this.editingInTimeline) return;
        const h = this.editorHistory;
        if (h && h.workspace === editing.workspace && h.script === projectStore.snapshot?.script_text) {
          projectStore.undoStack = h.undo;
          projectStore.redoStack = h.redo;
        }
        this.editorHistory = null;
        // Opened before this page loaded: changes are counted from here on.
        this.openedTransition ??= {
          name: editing.name,
          workspace: editing.workspace,
          script: projectStore.snapshot?.script_text ?? '',
        };
        this.loopOverlap();
        await transportStore.refreshLoop();
      }
      this.setView('transition');
      return;
    }
    // The set: built afresh, unless it is what is loaded (playing on if it plays).
    if (!this.canShowSet) return;
    if (this.editingInTimeline) {
      this.keepEditorHistory();
      await this.stopTransition(true);
    }
    if (!this.live && !(await this.load())) return;
    this.setView('set');
  }

  /** Whether the timeline has `view`'s script loaded. */
  private shows(view: 'transition' | 'set'): boolean {
    return view === 'transition' ? this.editingInTimeline : this.previewingInTimeline;
  }

  /** Keeps the editor's undo history while the timeline shows something else. */
  private keepEditorHistory() {
    const editing = this.setlist?.editing;
    const script = projectStore.snapshot?.script_text;
    if (!editing || script === undefined) return;
    this.editorHistory = {
      workspace: editing.workspace,
      script,
      undo: projectStore.undoStack,
      redo: projectStore.redoStack,
    };
  }

  /** Whether the timeline shows the transition being edited. */
  get editingInTimeline(): boolean {
    const editing = this.setlist?.editing;
    return Boolean(editing && projectStore.snapshot?.script_path === editing.workspace);
  }

  get previewingInTimeline(): boolean {
    return Boolean(this.previewPath && projectStore.snapshot?.script_path === this.previewPath);
  }

  /** Whether this setlist's mix is loaded and playing or paused: edits then reach the audio. */
  get live(): boolean {
    return this.previewingInTimeline && (transportStore.isPlaying || transportStore.isPaused);
  }

  /** Where the playhead leaves each song and transition, while live. */
  get zones(): LiveZones | null {
    const set = this.setlist;
    if (!set || !this.live) return null;
    return liveZones(
      set.songs,
      set.joints,
      transportStore.cursorBeat,
      transportStore.currentBpm,
      set.live_rules,
    );
  }

  /** The changes waiting their turn, and how many there are. */
  private queue: Promise<unknown> = Promise.resolve();
  private waiting = 0;

  /**
   * Runs `task` once every change asked for before it has finished. Changes reach the backend
   * one at a time, in the order they were made, so none works from a setlist another is about
   * to replace, and an older answer never lands on top of a newer one.
   */
  private async run<T>(label: string, task: () => Promise<T>): Promise<T | undefined> {
    this.waiting++;
    this.busy = label;
    const turn = async (): Promise<T | undefined> => {
      this.busy = label;
      this.error = null;
      try {
        return await task();
      } catch (e) {
        this.error = String(e);
        return undefined;
      }
    };
    const result = this.queue.then(turn, turn);
    this.queue = result.catch(() => undefined);
    try {
      return await result;
    } finally {
      if (--this.waiting === 0) this.busy = null;
    }
  }

  async init() {
    try {
      this.setlist = await backendIpc.setlistCurrent();
    } catch (e) {
      // Outside Tauri, or the last setlist no longer reads.
      if (String(e).includes('invoke')) return;
      this.error = String(e);
    }
  }

  async create(path: string) {
    if (!(await this.settleOpenTransition())) return;
    const name = path.split(/[\\/]/).pop()?.replace(/\.set$/i, '') ?? 'Setlist';
    const view = await this.run('Creating setlist', () => backendIpc.setlistNew(path, name));
    if (view) this.opened(view);
  }

  async createChain(path: string, setPaths: string[]) {
    if (!(await this.settleOpenTransition())) return;
    const name = path.split(/[\\/]/).pop()?.replace(/\.chain$/i, '') ?? 'Set Chain';
    const view = await this.run('Creating set chain', () => backendIpc.chainNew(path, name, setPaths));
    if (view) this.opened(view);
  }

  async editChain(edit: ChainEdit): Promise<boolean> {
    const view = await this.run('Updating set chain', () => backendIpc.chainEdit(edit));
    if (view) this.setlist = view;
    return Boolean(view);
  }

  async open(path: string) {
    // Another setlist: the transition open in this one is settled first (reopening this one keeps it).
    if (path !== this.setlist?.path && !(await this.settleOpenTransition())) return;
    const view = await this.run('Opening setlist', () => backendIpc.setlistOpen(path));
    if (view) this.opened(view);
  }

  private opened(view: SetlistView) {
    this.setlist = view;
    this.notes = [];
    this.exported = null;
    this.bundleExported = null;
    this.replacingUid = null;
    this.setView('setlist');
  }

  async importMix(mixPath: string, setlistPath: string) {
    if (!(await this.settleOpenTransition())) return;
    const done = await this.run('Importing the mix (songs the library has not analysed are analysed now)', () =>
      backendIpc.setlistImport(mixPath, setlistPath),
    );
    if (!done) return;
    this.opened(done.view);
    const grids = done.grids_set > 0 ? `, ${done.grids_set} song grid(s) set` : '';
    this.notesTitle = `Imported: ${done.saved} transition(s) saved, ${done.reused} already in the library${grids}.${done.notes.length > 0 ? ' Not carried over:' : ''}`;
    this.notes = done.notes.length > 0 ? done.notes : [];
    if (done.notes.length === 0) this.notes = ['Everything was carried over.'];
  }

  /** The last transfer bundle written, to show where it went. */
  bundleExported = $state<BundleExported | null>(null);

  async exportBundle(destPath: string, includeSongs: boolean, includeStems: boolean): Promise<BundleExported | undefined> {
    this.bundleExported = null;
    const done = await this.run('Bundling setlist and transition clips', () =>
      backendIpc.setlistExportBundle(destPath, includeSongs, includeStems),
    );
    if (!done) return undefined;
    this.bundleExported = done;
    projectStore.statusMessage = `Bundle saved to ${done.path}`;
    return done;
  }

  async importBundle(bundlePath: string, destDir: string) {
    if (!(await this.settleOpenTransition())) return;
    const done = await this.run(
      'Importing bundle (extracting clips, restoring transitions, and updating setlist)',
      () => backendIpc.setlistImportBundle(bundlePath, destDir),
    );
    if (!done) return;
    this.opened(done.view);
    const parts: string[] = [];
    if (done.songs_extracted > 0) parts.push(`${done.songs_extracted} song(s)`);
    if (done.transitions_saved > 0) parts.push(`${done.transitions_saved} transition(s) saved`);
    if (done.transitions_reused > 0) parts.push(`${done.transitions_reused} transition(s) reused`);
    if (done.media_restored > 0) parts.push(`${done.media_restored} extra clip(s)`);
    if (done.grids_set > 0) parts.push(`${done.grids_set} beat grid(s)`);
    if (done.stems_restored > 0) parts.push(`${done.stems_restored} stem set(s)`);
    this.notesTitle = `Bundle imported (${parts.length > 0 ? parts.join(', ') : 'setlist'}):`;
    this.notes = done.notes.length > 0 ? done.notes : ['Everything was transferred identically.'];
  }

  /** While the set renders to a file: how far along it is (0 to 1). */
  exportProgress = $state<number | null>(null);
  /** The last export, to show where it went. */
  exported = $state<SetlistExported | null>(null);

  /**
   * Renders the set as it plays now to `exports/<name>/` beside the setlist file. Playback and
   * editing carry on meanwhile; an edit made during the export is not in the file. With `songs`
   * (setlist indexes, inclusive), only those songs, as a set of their own.
   */
  async exportSet(
    name: string,
    cueSheet: boolean,
    format: ExportFormat = 'flac',
    songs: { first: number; last: number } | null = null,
  ) {
    if (this.exportProgress !== null) return;
    this.error = null;
    this.exported = null;
    this.exportProgress = 0;
    const unlisten = await backendIpc.onSetlistExportProgress((f) => {
      if (this.exportProgress !== null) this.exportProgress = f;
    });
    try {
      this.exported = await backendIpc.setlistExport(name, cueSheet, format, songs);
      projectStore.statusMessage = `Exported to ${this.exported.dir}`;
    } catch (e) {
      if (String(e).includes(EXPORT_CANCELLED)) projectStore.statusMessage = 'Export cancelled';
      else this.error = `Export failed: ${String(e)}`;
    } finally {
      unlisten();
      this.exportProgress = null;
    }
  }

  /** Shows `path` in Finder. */
  async reveal(path: string) {
    try {
      await backendIpc.revealPath(path);
    } catch (e) {
      this.error = String(e);
    }
  }

  /** Turns the setlist's rendered songs (Combine into file) into clips of the transitions around them. */
  async foldRenders() {
    const done = await this.run('Moving rendered files into their transitions', () => backendIpc.setlistFoldRenders());
    if (!done) return;
    this.setlist = done.view;
    this.notesTitle = 'Rendered files are now clips of the transitions around them (Undo puts them back):';
    this.notes = done.notes.length > 0 ? done.notes : ['Done.'];
  }

  async refresh() {
    if (!this.setlist) return;
    const view = await this.run('Loading', () => backendIpc.setlistCurrent());
    if (view) this.setlist = view;
  }

  async edit(edit: SetlistEdit, label = 'Updating setlist'): Promise<boolean> {
    const view = await this.run(label, () => backendIpc.setlistEdit(edit));
    if (view) this.setlist = view;
    return Boolean(view);
  }

  async undo() {
    if (!this.setlist?.can_undo) return;
    const view = await this.run('Undoing', () => backendIpc.setlistUndo());
    if (view) this.setlist = view;
  }

  async redo() {
    if (!this.setlist?.can_redo) return;
    const view = await this.run('Redoing', () => backendIpc.setlistRedo());
    if (view) this.setlist = view;
  }

  addSongs(paths: string[], index?: number) {
    if (!this.setlist || paths.length === 0) return;
    const at = index ?? this.setlist.songs.length;
    const label = paths.length === 1 ? 'Adding song' : `Adding ${paths.length} songs`;
    void this.edit({ kind: 'insert', index: at, flac_paths: paths }, label);
  }

  /** Replaces the song waiting for a pick, if any; returns whether it did. */
  pickReplacement(path: string): boolean {
    const uid = this.replacingUid;
    if (uid === null) return false;
    this.replacingUid = null;
    void this.edit({ kind: 'replace', uid, flac_path: path }, 'Replacing song');
    return true;
  }

  /** Moves songs `first..=last` (indices) to gap `gap`. */
  moveSongs(first: number, last: number, gap: number) {
    const songs = this.setlist?.songs;
    if (!songs) return;
    const uids = songs.map((s) => s.uid);
    const before = moveTarget(uids, first, last, gap);
    if (before === undefined) return;
    void this.edit({ kind: 'move_range', first: uids[first], last: uids[last], before }, 'Moving');
  }

  /** Builds the setlist's mix and loads it into the engine; returns whether it did. */
  private async load(): Promise<boolean> {
    if (this.editingInTimeline) this.keepEditorHistory();
    const path = await this.run('Building the set', () => backendIpc.setlistPreview());
    if (!path) return false;
    await projectStore.openProject(path);
    this.previewPath = path;
    return projectStore.snapshot?.script_path === path;
  }

  /** Plays the set from `sec` (the start by default), staying on the setlist. Edits made while
   * it plays reach the audio, except to what is playing or about to. */
  async playFrom(sec = 0) {
    if (!(await this.load())) return;
    // A set plays straight through, even if Loop was left on in the timeline.
    transportStore.setLoopEnabled(false);
    await transportStore.play(sec, null);
    if (projectStore.error) this.error = projectStore.error;
  }

  /** Resumes when paused, else plays from the start. */
  async playOrResume() {
    if (this.previewingInTimeline && transportStore.isPaused) {
      await transportStore.togglePlayPause();
      return;
    }
    await this.playFrom(0);
  }

  /** Moves the playing (or paused) set to `sec`, and plays on from there. */
  async seek(sec: number) {
    if (!this.live) return;
    transportStore.setLoopEnabled(false);
    await transportStore.play(Math.max(0, sec), null);
    if (projectStore.error) this.error = projectStore.error;
  }

  async pause() {
    if (this.live && transportStore.isPlaying) await transportStore.togglePlayPause();
  }

  async stop() {
    if (this.previewingInTimeline) await transportStore.stop();
  }

  /** Shows the whole set in the timeline (playing on if it is playing). */
  async openInTimeline() {
    await this.show('set');
  }

  /** Opens transition `joint` in the timeline editor. */
  /** Loop as it was before the editor turned it on, to put back on leaving. */
  private loopBeforeEdit: boolean | null = null;

  /** The index of the joint open in the editor, in the setlist shown. */
  get editingJoint(): number | null {
    const e = this.setlist?.editing;
    if (!e || e.kind === 'track') return null;
    const j = this.setlist!.joints.findIndex((x) => x.from_uid === e.from_uid && x.to_uid === e.to_uid);
    return j >= 0 ? j : null;
  }

  /** The song whose track is open in the editor (rather than a transition), if any. */
  get editingTrackUid(): number | null {
    return this.setlist?.editing?.track_uid ?? null;
  }

  /** The song after the one whose track is open, if any. */
  private get nextTrackUid(): number | null {
    const uid = this.editingTrackUid;
    const songs = this.setlist?.songs ?? [];
    const i = songs.findIndex((s) => s.uid === uid);
    return uid !== null && i >= 0 && i + 1 < songs.length ? songs[i + 1].uid : null;
  }

  /** Whether there is a transition (or, editing a track, a song) after the one being edited. */
  get hasNextTransition(): boolean {
    if (this.editingTrackUid !== null) return this.nextTrackUid !== null;
    const j = this.editingJoint;
    return j !== null && j + 1 < (this.setlist?.joints.length ?? 0);
  }

  /**
   * The transition open in the editor and its working mix as it was when opened, to tell whether
   * it has changed. Kept here, not read from the setlist shown: the backend keeps the transition
   * open while another setlist is shown, and that setlist's view leaves it out.
   */
  private openedTransition: { name: string; workspace: string; script: string } | null = null;

  /** Whether the open transition has changes that are not saved, whichever setlist is shown. */
  get transitionDirty(): boolean {
    const o = this.openedTransition;
    if (!o) return false;
    const snap = projectStore.snapshot;
    const now =
      snap?.script_path === o.workspace
        ? snap.script_text
        : this.editorHistory?.workspace === o.workspace
          ? this.editorHistory.script
          : undefined;
    return now !== undefined && now !== o.script;
  }

  /**
   * Before another transition or another setlist replaces the open one: asks what to do with its
   * unsaved changes. Returns whether to go on (saved or dropped), or not (cancelled, or the save
   * failed).
   */
  private async settleOpenTransition(): Promise<boolean> {
    if (!this.transitionDirty) return true;
    const track = this.editingTrackUid !== null;
    const name = this.openedTransition?.name || (track ? 'The open track' : 'The open transition');
    const answer = await message(`${name} has changes that are not saved.`, {
      title: track ? 'Save the track?' : 'Save the transition?',
      kind: 'warning',
      buttons: { yes: 'Save', no: 'Don’t Save', cancel: 'Cancel' },
    });
    if (answer === 'Save' || answer === 'Yes') return Boolean(await this.save(null));
    if (answer === 'Don’t Save' || answer === 'No') {
      await this.stopTransition();
      await this.run('Closing transition', () => backendIpc.transitionCancel());
      this.openedTransition = null;
      this.editorHistory = null;
      return true;
    }
    return false;
  }

  /** Opens transition `joint` in the timeline editor, with its reach set as the loop range. */
  async editTransition(joint: number) {
    // The transition already open goes back to the editor as it was left, unsaved changes and all.
    if (this.editingJoint === joint) {
      await this.show('transition');
      return;
    }
    if (!(await this.settleOpenTransition())) return;
    const path = await this.run('Opening transition', () => backendIpc.transitionEdit(joint));
    if (!path) return;
    await this.refresh();
    if (transportStore.isPlaying || transportStore.isPaused) await transportStore.stop();
    await projectStore.openProject(path);
    const snap = projectStore.snapshot;
    this.openedTransition =
      snap?.script_path === path
        ? { name: this.setlist?.editing?.name ?? '', workspace: path, script: snap.script_text }
        : null;
    this.editorHistory = null;
    this.loopOverlap();
    this.notes = [];
    this.setView('transition');
  }

  /**
   * Opens song `uid`'s track in the timeline editor: the whole song, with the end of the song
   * before it and the start of the song after it, so both its transitions can be edited too.
   */
  async editTrack(uid: number) {
    if (this.editingTrackUid === uid) {
      await this.show('transition');
      return;
    }
    if (!(await this.settleOpenTransition())) return;
    const path = await this.run('Opening track', () => backendIpc.trackEdit(uid));
    if (!path) return;
    await this.refresh();
    if (transportStore.isPlaying || transportStore.isPaused) await transportStore.stop();
    await projectStore.openProject(path);
    const snap = projectStore.snapshot;
    this.openedTransition =
      snap?.script_path === path
        ? { name: this.setlist?.editing?.name ?? '', workspace: path, script: snap.script_text }
        : null;
    this.editorHistory = null;
    this.notes = [];
    this.setView('transition');
  }

  /**
   * The transition being edited, from the timeline: its signed length in beats (how long decks
   * A and B overlap; negative for a gap, A stopping before B comes in), and its reach in
   * timeline beats (the overlap or gap, and its clips on the other decks).
   */
  private get shape(): { length: number; start: number; end: number } | null {
    // A track's working mix has three songs: no one overlap to measure.
    if (this.editingTrackUid !== null) return null;
    const placements = projectStore.snapshot?.compiled.placements ?? [];
    const a = placements.filter((p) => p.deck === 'A');
    const b = placements.filter((p) => p.deck === 'B');
    if (!a.length || !b.length) return null;
    const bStart = Math.min(...b.map((p) => p.set_start_beat));
    const end = (ps: typeof placements) => Math.max(...ps.map((p) => p.set_start_beat + p.duration_beats));
    const length = Math.min(end(a), end(b)) - bStart;
    let start = bStart + Math.min(0, length);
    let stop = bStart + Math.max(0, length);
    for (const c of placements) {
      if (c.deck === 'A' || c.deck === 'B') continue;
      start = Math.min(start, c.set_start_beat);
      stop = Math.max(stop, c.set_start_beat + c.duration_beats);
    }
    return { length, start, end: stop };
  }

  /** The transition being edited: how many beats its two songs overlap (negative: a gap). */
  get transitionLength(): number | null {
    return this.shape?.length ?? null;
  }

  /** Where the transition being edited reaches, in timeline beats: its overlap or gap, and its clips. */
  get reach(): { start: number; end: number } | null {
    const s = this.shape;
    return s && s.end - s.start >= 0.25 ? { start: s.start, end: s.end } : null;
  }

  /**
   * Makes the transition being edited `beats` long (negative: a gap), its effects stretched to
   * fit. Its end moves (A plays on longer), or with `keepEnd` its start (B comes in sooner). One
   * undo step in the timeline; a loop over the whole transition follows it.
   */
  async resizeTransition(beats: number, keepEnd: boolean) {
    const script = projectStore.snapshot?.script_text;
    const before = this.reach;
    if (!script || !before || !this.editingInTimeline) return;
    this.error = null;
    const { inBeat, outBeat } = transportStore;
    const loopedWhole =
      inBeat === null ||
      outBeat === null ||
      (Math.abs(inBeat - before.start) < 1e-6 && Math.abs(outBeat - before.end) < 1e-6);
    let next: string;
    try {
      next = await backendIpc.transitionResize(script, beats, keepEnd);
    } catch (e) {
      this.error = `Can't change the length: ${String(e)}`;
      return;
    }
    await projectStore.updateScript(next, true);
    if (projectStore.error) {
      this.error = projectStore.error;
      return;
    }
    projectStore.statusMessage =
      beats < 0 ? `Transition is now a ${fmtBars(-beats)} gap` : `Transition is now ${fmtBars(beats)} long`;
    if (loopedWhole) {
      this.loopOverlap();
      await transportStore.refreshLoop();
    }
  }

  /** Sets the loop range to the transition's reach (overlap or gap, and clips), and turns looping on. */
  private loopOverlap() {
    const o = this.reach;
    if (!o) return;
    const { start, end } = o;
    transportStore.setInOutRange(start, end);
    if (this.loopBeforeEdit === null) this.loopBeforeEdit = transportStore.loopRange;
    transportStore.setLoopEnabled(true);
  }

  /** Puts Loop back as it was before the editor. */
  private restoreLoop() {
    if (this.loopBeforeEdit === null) return;
    transportStore.setLoopEnabled(this.loopBeforeEdit);
    this.loopBeforeEdit = null;
  }

  /** Stops playback when it is the transition being edited that plays. */
  private async stopTransition(force = false) {
    if ((force || this.editingInTimeline) && (transportStore.isPlaying || transportStore.isPaused)) {
      await transportStore.stop();
    }
  }

  private async save(variantName: string | null) {
    const wasPlayingIt = this.editingInTimeline;
    const track = this.editingTrackUid !== null;
    const saved = track
      ? await this.run('Saving track', () => backendIpc.trackSave())
      : await this.run('Saving transition', () => backendIpc.transitionSave(variantName));
    if (!saved) return undefined;
    this.openedTransition = null;
    await this.stopTransition(wasPlayingIt);
    this.setlist = saved.view;
    this.notes = saved.notes;
    this.notesTitle = track ? 'Track saved. Notes:' : 'Transition saved. Notes:';
    return saved;
  }

  async saveTransition(variantName: string | null) {
    if (!(await this.save(variantName))) return;
    this.restoreLoop();
    this.setView('setlist');
  }

  /** Saves, then opens the next transition in the setlist (looping it if this one was playing). */
  async saveAndNext(variantName: string | null = null) {
    const joint = this.editingJoint;
    const nextTrack = this.nextTrackUid;
    const wasPlaying = this.editingInTimeline && transportStore.isPlaying;
    if (this.editingTrackUid !== null) {
      const saved = await this.save(null);
      if (!saved) return;
      const notes = this.notes;
      if (nextTrack === null || !saved.view.songs.some((s) => s.uid === nextTrack)) {
        this.restoreLoop();
        this.setView('setlist');
        return;
      }
      await this.editTrack(nextTrack);
      if (notes.length > 0) this.notes = notes;
      if (wasPlaying && this.editingInTimeline) await transportStore.play();
      return;
    }
    const saved = await this.save(variantName);
    if (!saved || joint === null) return;
    const next = joint + 1;
    if (next >= saved.view.joints.length) {
      this.restoreLoop();
      this.setView('setlist');
      return;
    }
    const notes = this.notes;
    await this.editTransition(next);
    if (notes.length > 0) this.notes = notes;
    if (wasPlaying && this.editingInTimeline) await transportStore.play();
  }

  async discardTransition() {
    if (this.transitionDirty) {
      const answer = await message('Its changes since it was opened are lost.', {
        title: this.editingTrackUid !== null ? 'Close the track without saving?' : 'Close the transition without saving?',
        kind: 'warning',
        buttons: { ok: 'Close Without Saving', cancel: 'Keep Editing' },
      });
      if (answer !== 'Close Without Saving' && answer !== 'Ok') return;
    }
    this.openedTransition = null;
    await this.stopTransition();
    await this.run('Closing transition', () => backendIpc.transitionCancel());
    await this.refresh();
    this.restoreLoop();
    this.setView('setlist');
  }

  async setDefault(id: string) {
    const view = await this.run('Updating', () => backendIpc.transitionSetDefault(id));
    if (view) this.setlist = view;
  }

  async rename(id: string, name: string) {
    const view = await this.run('Renaming', () => backendIpc.transitionRename(id, name));
    if (view) this.setlist = view;
  }

  async deleteTransition(id: string) {
    const view = await this.run('Deleting', () => backendIpc.transitionDelete(id));
    if (view) this.setlist = view;
  }
}

export const setlistStore = new SetlistStore();
