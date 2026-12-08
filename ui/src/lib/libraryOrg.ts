// Library folders and crates: which songs a selection shows, and the folder tree's shape.

import type { LibraryEntry, LibraryFolder, LibrarySnapshot } from '../ipc/types';

/** What the library lists: everything, songs in no folder, a folder (with its subfolders), or a crate. */
export type LibrarySelection =
  | { kind: 'all' }
  | { kind: 'unfiled' }
  | { kind: 'folder'; id: string }
  | { kind: 'crate'; id: string };

/** The folders directly in `parent` (null: the top level), by name. */
export function childFolders(folders: LibraryFolder[], parent: string | null): LibraryFolder[] {
  return folders
    .filter((f) => f.parent === parent)
    .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true }));
}

/** `id` and every folder inside it. */
export function folderAndDescendants(folders: LibraryFolder[], id: string): Set<string> {
  const out = new Set([id]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const f of folders) {
      if (f.parent !== null && out.has(f.parent) && !out.has(f.id)) {
        out.add(f.id);
        grew = true;
      }
    }
  }
  return out;
}

/** "House / Deep": where a folder is. */
export function folderPath(folders: LibraryFolder[], id: string): string {
  const names: string[] = [];
  const seen = new Set<string>();
  let cur = folders.find((f) => f.id === id);
  while (cur && !seen.has(cur.id)) {
    seen.add(cur.id);
    names.unshift(cur.name);
    cur = cur.parent === null ? undefined : folders.find((f) => f.id === cur!.parent);
  }
  return names.join(' / ');
}

/** Whether `selection` still names something in `lib`. */
export function selectionExists(lib: LibrarySnapshot, selection: LibrarySelection): boolean {
  if (selection.kind === 'folder') return lib.folders.some((f) => f.id === selection.id);
  if (selection.kind === 'crate') return lib.crates.some((c) => c.id === selection.id);
  return true;
}

/**
 * The songs `selection` shows, out of `tracks`. A folder shows its subfolders' songs too; a crate
 * keeps its own order.
 */
export function tracksInSelection(lib: LibrarySnapshot, selection: LibrarySelection, tracks: LibraryEntry[]): LibraryEntry[] {
  const folderOf = (t: LibraryEntry) => (t.content_hash ? lib.song_folders[t.content_hash] : undefined);
  switch (selection.kind) {
    case 'all':
      return tracks;
    case 'unfiled':
      return tracks.filter((t) => !folderOf(t));
    case 'folder': {
      const within = folderAndDescendants(lib.folders, selection.id);
      return tracks.filter((t) => {
        const f = folderOf(t);
        return f !== undefined && within.has(f);
      });
    }
    case 'crate': {
      const crate = lib.crates.find((c) => c.id === selection.id);
      if (!crate) return [];
      const order = new Map(crate.songs.map((h, i) => [h, i]));
      return tracks
        .filter((t) => !!t.content_hash && order.has(t.content_hash))
        .sort((a, b) => order.get(a.content_hash!)! - order.get(b.content_hash!)!);
    }
  }
}

/** How many songs each folder holds, its subfolders' included. */
export function folderCounts(lib: LibrarySnapshot): Map<string, number> {
  const direct = new Map<string, number>();
  const present = new Set(lib.tracks.map((t) => t.content_hash).filter((h): h is string => !!h));
  for (const [hash, folder] of Object.entries(lib.song_folders)) {
    if (present.has(hash)) direct.set(folder, (direct.get(folder) ?? 0) + 1);
  }
  const out = new Map<string, number>();
  for (const f of lib.folders) {
    let n = 0;
    for (const id of folderAndDescendants(lib.folders, f.id)) n += direct.get(id) ?? 0;
    out.set(f.id, n);
  }
  return out;
}

/** A name not yet used among `taken` (ignoring case): `base`, else `base 2`, `base 3`… */
export function freeName(base: string, taken: string[]): string {
  const lower = new Set(taken.map((t) => t.toLowerCase()));
  if (!lower.has(base.toLowerCase())) return base;
  for (let n = 2; ; n++) {
    const name = `${base} ${n}`;
    if (!lower.has(name.toLowerCase())) return name;
  }
}
