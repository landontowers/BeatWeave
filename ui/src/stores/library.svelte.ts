// The library's folders and crates in the UI: what is selected, what is open, and the changes.

import { open } from '@tauri-apps/plugin-dialog';
import { backendIpc } from '../ipc/client';
import { FLAC_FILTER } from '../lib/dialogFilters';
import type { LibraryEntry, LibrarySnapshot, OrganizeAction } from '../ipc/types';
import { childFolders, folderPath, freeName, selectionExists, tracksInSelection, type LibrarySelection } from '../lib/libraryOrg';

/** What is dragged when a song is dragged: its path (both library lists use this). */
export const TRACK_MIME = 'application/x-djmix-track-path';
/** A library folder being dragged onto another. */
export const FOLDER_MIME = 'application/x-djmix-folder';

const SELECTION_KEY = 'djmix.librarySelection';
const OPEN_KEY = 'djmix.libraryOpenFolders';

function loadJson<T>(key: string, fallback: T): T {
  try {
    const raw = globalThis.localStorage?.getItem(key);
    return raw ? (JSON.parse(raw) as T) : fallback;
  } catch {
    return fallback;
  }
}

export interface LibraryCallbacks {
  onUpdated?: (snap: LibrarySnapshot) => void;
  onStatus?: (message: string) => void;
  onError?: (message: string) => void;
}

class LibraryStore {
  snapshot = $state.raw<LibrarySnapshot>({
    tracks: [],
    total: 0,
    pending: 0,
    analyzing: null,
    ready: 0,
    failed: 0,
    stem_splitting: null,
    stem_queued: 0,
    folders: [],
    crates: [],
    song_folders: {},
  });
  private unlisten: (() => void) | null = null;
  private unlistenProgress: (() => void) | null = null;
  private callbacks: LibraryCallbacks = {};
  private chosen = $state<LibrarySelection>(loadJson<LibrarySelection>(SELECTION_KEY, { kind: 'all' }));
  /** Folders shown open in the tree. */
  open = $state<string[]>(loadJson<string[]>(OPEN_KEY, []));
  /** The folder or crate whose name is being edited. */
  editing = $state<{ kind: 'folder' | 'crate'; id: string } | null>(null);
  /** Why the last change was refused. */
  error = $state<string | null>(null);

  async init(callbacks: LibraryCallbacks = {}) {
    this.callbacks = callbacks;
    try {
      if (!this.unlisten) {
        this.unlisten = await backendIpc.onLibraryUpdated((snap) => {
          this.snapshot = snap;
          if (snap.error) {
            this.error = snap.error;
            this.callbacks.onError?.(snap.error);
          }
          this.callbacks.onUpdated?.(snap);
        });
      }
      if (!this.unlistenProgress) {
        this.unlistenProgress = await backendIpc.onLibraryProgress((p) => {
          const idx = this.snapshot.tracks.findIndex((t) => t.path === p.path);
          if (idx === -1) return;
          const nextTracks = this.snapshot.tracks.slice();
          nextTracks[idx] = {
            ...nextTracks[idx],
            stem_progress: p.stem_progress,
            stem_stage: p.stem_stage,
            stem_provider: p.stem_provider,
          };
          this.snapshot = { ...this.snapshot, tracks: nextTracks };
        });
      }
      this.snapshot = await backendIpc.getLibrary();
      if (this.snapshot.error) {
        this.error = this.snapshot.error;
        this.callbacks.onError?.(this.snapshot.error);
      }
    } catch {
      // Running outside Tauri WebView
    }
  }

  disposeListener() {
    this.unlisten?.();
    this.unlisten = null;
    this.unlistenProgress?.();
    this.unlistenProgress = null;
  }

  async importPaths(paths: string[], folder: string | null = null) {
    if (paths.length === 0) return;
    this.error = null;
    try {
      const prevFolderIds = new Set(this.snapshot.folders.map((f) => f.id));
      const { snapshot: snap, report } = await backendIpc.importLibraryPaths(paths, folder);
      this.snapshot = snap;
      const toOpen = new Set(this.open);
      let openedNew = false;
      for (const f of snap.folders) {
        if (!prevFolderIds.has(f.id)) {
          if (f.parent && !toOpen.has(f.parent)) {
            toOpen.add(f.parent);
            openedNew = true;
          }
          if (snap.folders.some((c) => c.parent === f.id) && !toOpen.has(f.id)) {
            toOpen.add(f.id);
            openedNew = true;
          }
        }
      }
      if (openedNew) {
        this.open = [...toOpen];
        globalThis.localStorage?.setItem(OPEN_KEY, JSON.stringify(this.open));
      }
      const parts = [`Imported ${report.added} song(s)`];
      if (report.relocated > 0) parts.push(`found ${report.relocated} moved song(s) at their new place`);
      if (report.duplicates.length > 0) {
        parts.push(`skipped ${report.duplicates.length} already in the library`);
        console.info('Skipped duplicates:\n' + report.duplicates.join('\n'));
      }
      if (snap.pending > 0) parts.push(`analyzing ${snap.pending} in the background`);
      this.callbacks.onStatus?.(parts.join('; '));
    } catch (e) {
      this.error = String(e);
      this.callbacks.onError?.(this.error);
    }
  }

  async removeTrack(path: string) {
    this.error = null;
    try {
      this.snapshot = await backendIpc.removeLibraryTrack(path);
    } catch (e) {
      this.error = String(e);
      this.callbacks.onError?.(this.error);
    }
  }

  entryForPath(path: string): LibraryEntry | null {
    return this.snapshot.tracks.find((t) => t.path === path) ?? null;
  }

  async splitTrackStems(path: string) {
    this.error = null;
    try {
      this.snapshot = await backendIpc.splitTrackStems(path);
      this.callbacks.onStatus?.('Stem separation queued in background…');
    } catch (e) {
      this.error = String(e);
      this.callbacks.onError?.(this.error);
    }
  }

  async splitPlacementStems(placementId: number) {
    this.error = null;
    try {
      this.snapshot = await backendIpc.splitPlacementStems(placementId);
      this.callbacks.onStatus?.('Stem separation queued in background…');
    } catch (e) {
      this.error = String(e);
      this.callbacks.onError?.(this.error);
    }
  }

  /** The selection, or everything when what was selected is gone. */
  get selection(): LibrarySelection {
    return selectionExists(this.snapshot, this.chosen) ? this.chosen : { kind: 'all' };
  }

  select(selection: LibrarySelection) {
    this.chosen = selection;
    globalThis.localStorage?.setItem(SELECTION_KEY, JSON.stringify(selection));
  }

  /** The folder new imports go into: the selected one, else the top level. */
  get importFolder(): string | null {
    const s = this.selection;
    return s.kind === 'folder' ? s.id : null;
  }

  /** Where imports go, in words. */
  get importTarget(): string {
    const id = this.importFolder;
    return id ? `“${folderPath(this.snapshot.folders, id)}”` : 'the Library';
  }

  /** Asks for FLAC files and imports them into `importFolder`. */
  async importFiles() {
    const selected = await open({
      multiple: true,
      filters: [FLAC_FILTER],
    });
    if (!selected) return;
    await this.importPaths(Array.isArray(selected) ? selected : [selected], this.importFolder);
  }

  /** Asks for folders and imports every FLAC in them (subfolders too) into `importFolder`. */
  async importFolders() {
    const selected = await open({ directory: true, multiple: true });
    if (!selected) return;
    await this.importPaths(Array.isArray(selected) ? selected : [selected], this.importFolder);
  }

  /** The crate being shown, if one is. */
  get selectedCrate(): string | null {
    const s = this.selection;
    return s.kind === 'crate' ? s.id : null;
  }

  /** The songs the selection shows, out of `tracks`. */
  filter(tracks: LibraryEntry[]): LibraryEntry[] {
    return tracksInSelection(this.snapshot, this.selection, tracks);
  }

  isOpen(id: string): boolean {
    return this.open.includes(id);
  }

  toggleOpen(id: string, open = !this.isOpen(id)) {
    this.open = open ? [...new Set([...this.open, id])] : this.open.filter((f) => f !== id);
    globalThis.localStorage?.setItem(OPEN_KEY, JSON.stringify(this.open));
  }

  /** Applies a change; returns the id of a folder or crate it made, or null when refused. */
  async apply(action: OrganizeAction): Promise<string | null> {
    this.error = null;
    try {
      const done = await backendIpc.libraryOrganize(action);
      this.snapshot = done.snapshot;
      return done.id ?? '';
    } catch (e) {
      this.error = String(e);
      return null;
    }
  }

  /** Makes a folder in `parent` (the top level when null), opens the way to it, and starts naming it. */
  async newFolder(parent: string | null) {
    const name = freeName(
      'New folder',
      childFolders(this.snapshot.folders, parent).map((f) => f.name),
    );
    const id = await this.apply({ kind: 'create_folder', name, parent });
    if (!id) return;
    if (parent) this.toggleOpen(parent, true);
    this.editing = { kind: 'folder', id };
  }

  async newCrate() {
    const name = freeName('New crate', this.snapshot.crates.map((c) => c.name));
    const id = await this.apply({ kind: 'create_crate', name });
    if (id) this.editing = { kind: 'crate', id };
  }

  async rename(kind: 'folder' | 'crate', id: string, name: string) {
    this.editing = null;
    const current =
      kind === 'folder'
        ? this.snapshot.folders.find((f) => f.id === id)?.name
        : this.snapshot.crates.find((c) => c.id === id)?.name;
    if (!name.trim() || name.trim() === current) return;
    await this.apply(kind === 'folder' ? { kind: 'rename_folder', id, name } : { kind: 'rename_crate', id, name });
  }

  /** The fingerprints of the library songs at `paths` (songs not yet fingerprinted are skipped). */
  hashesFor(paths: string[]): string[] {
    const byPath = new Map(this.snapshot.tracks.map((t) => [t.path, t.content_hash]));
    return paths.map((p) => byPath.get(p)).filter((h): h is string => !!h);
  }

  /** Files the songs at `paths` in `folder` (the top level when null). */
  async moveSongs(paths: string[], folder: string | null) {
    const hashes = this.hashesFor(paths);
    if (hashes.length) await this.apply({ kind: 'move_songs', hashes, folder });
  }

  async addToCrate(id: string, paths: string[]) {
    const hashes = this.hashesFor(paths);
    if (hashes.length) await this.apply({ kind: 'add_to_crate', id, hashes });
  }

  async removeFromCrate(id: string, paths: string[]) {
    const hashes = this.hashesFor(paths);
    if (hashes.length) await this.apply({ kind: 'remove_from_crate', id, hashes });
  }
}

export const libraryStore = new LibraryStore();
