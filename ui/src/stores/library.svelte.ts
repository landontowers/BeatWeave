// The library's folders and crates in the UI: what is selected, what is open, and the changes.

import { open } from '@tauri-apps/plugin-dialog';
import { backendIpc } from '../ipc/client';
import type { LibraryEntry, OrganizeAction } from '../ipc/types';
import { childFolders, folderPath, freeName, selectionExists, tracksInSelection, type LibrarySelection } from '../lib/libraryOrg';
import { projectStore } from './project.svelte';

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

class LibraryStore {
  private chosen = $state<LibrarySelection>(loadJson<LibrarySelection>(SELECTION_KEY, { kind: 'all' }));
  /** Folders shown open in the tree. */
  open = $state<string[]>(loadJson<string[]>(OPEN_KEY, []));
  /** The folder or crate whose name is being edited. */
  editing = $state<{ kind: 'folder' | 'crate'; id: string } | null>(null);
  /** Why the last change was refused. */
  error = $state<string | null>(null);

  /** The selection, or everything when what was selected is gone. */
  get selection(): LibrarySelection {
    return selectionExists(projectStore.library, this.chosen) ? this.chosen : { kind: 'all' };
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
    return id ? `“${folderPath(projectStore.library.folders, id)}”` : 'the Library';
  }

  /** Asks for FLAC files and imports them into `importFolder`. */
  async importFiles() {
    const selected = await open({
      multiple: true,
      // Both cases: GTK's file filter is case-sensitive on Linux.
      filters: [{ name: 'FLAC Audio', extensions: ['flac', 'FLAC'] }],
    });
    if (!selected) return;
    await projectStore.importLibraryPaths(Array.isArray(selected) ? selected : [selected], this.importFolder);
  }

  /** Asks for folders and imports every FLAC in them (subfolders too) into `importFolder`. */
  async importFolders() {
    const selected = await open({ directory: true, multiple: true });
    if (!selected) return;
    await projectStore.importLibraryPaths(Array.isArray(selected) ? selected : [selected], this.importFolder);
  }

  /** The crate being shown, if one is. */
  get selectedCrate(): string | null {
    const s = this.selection;
    return s.kind === 'crate' ? s.id : null;
  }

  /** The songs the selection shows, out of `tracks`. */
  filter(tracks: LibraryEntry[]): LibraryEntry[] {
    return tracksInSelection(projectStore.library, this.selection, tracks);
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
      projectStore.library = done.snapshot;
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
      childFolders(projectStore.library.folders, parent).map((f) => f.name),
    );
    const id = await this.apply({ kind: 'create_folder', name, parent });
    if (!id) return;
    if (parent) this.toggleOpen(parent, true);
    this.editing = { kind: 'folder', id };
  }

  async newCrate() {
    const name = freeName('New crate', projectStore.library.crates.map((c) => c.name));
    const id = await this.apply({ kind: 'create_crate', name });
    if (id) this.editing = { kind: 'crate', id };
  }

  async rename(kind: 'folder' | 'crate', id: string, name: string) {
    this.editing = null;
    const current =
      kind === 'folder'
        ? projectStore.library.folders.find((f) => f.id === id)?.name
        : projectStore.library.crates.find((c) => c.id === id)?.name;
    if (!name.trim() || name.trim() === current) return;
    await this.apply(kind === 'folder' ? { kind: 'rename_folder', id, name } : { kind: 'rename_crate', id, name });
  }

  /** The fingerprints of the library songs at `paths` (songs not yet fingerprinted are skipped). */
  hashesFor(paths: string[]): string[] {
    const byPath = new Map(projectStore.library.tracks.map((t) => [t.path, t.content_hash]));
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
