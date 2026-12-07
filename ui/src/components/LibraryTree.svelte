<script lang="ts">
  import { tutorial } from '../tutorials/tutorial.ts';
  // The library's folders and crates: pick what the song list shows, and organise.
  // Drag songs onto a folder to move them there, onto a crate to add them to it; drag a folder
  // onto another to nest it. Double-click a name to rename it.
  import type { LibraryFolder } from '../ipc/types';
  import { childFolders, folderCounts, folderPath, type LibrarySelection } from '../lib/libraryOrg';
  import { FOLDER_MIME, TRACK_MIME, libraryStore } from '../stores/library.svelte';
  import { projectStore } from '../stores/project.svelte';

  const lib = $derived(projectStore.library);
  const counts = $derived(folderCounts(lib));
  const unfiled = $derived(lib.tracks.filter((t) => !t.content_hash || !lib.song_folders[t.content_hash]).length);
  const crateCounts = $derived.by(() => {
    const present = new Set(lib.tracks.map((t) => t.content_hash));
    return new Map(lib.crates.map((c) => [c.id, c.songs.filter((h) => present.has(h)).length]));
  });
  const crates = $derived(
    [...lib.crates].sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base', numeric: true })),
  );

  /** Rows of the folder tree as shown: open folders' children follow them. */
  const rows = $derived.by(() => {
    const out: { folder: LibraryFolder; depth: number; hasChildren: boolean }[] = [];
    const walk = (parent: string | null, depth: number) => {
      for (const f of childFolders(lib.folders, parent)) {
        const kids = childFolders(lib.folders, f.id);
        out.push({ folder: f, depth, hasChildren: kids.length > 0 });
        if (kids.length && libraryStore.isOpen(f.id)) walk(f.id, depth + 1);
      }
    };
    walk(null, 0);
    return out;
  });

  let confirmDelete = $state<{ kind: 'folder' | 'crate'; id: string } | null>(null);
  /** The row a drag is over, to highlight it. */
  let dropTarget = $state<string | null>(null);

  function selected(s: LibrarySelection): boolean {
    const cur = libraryStore.selection;
    if (cur.kind !== s.kind) return false;
    return !('id' in s) || ('id' in cur && cur.id === s.id);
  }

  function droppable(e: DragEvent, accepts: string[], key: string) {
    const types = e.dataTransfer?.types ?? [];
    if (!accepts.some((t) => types.includes(t))) return;
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = types.includes(TRACK_MIME) && key.startsWith('crate:') ? 'copy' : 'move';
    dropTarget = key;
  }

  function leave(key: string) {
    if (dropTarget === key) dropTarget = null;
  }

  /** Songs or a folder dropped into folder `folder` (the top level when null). */
  async function dropOnFolder(e: DragEvent, folder: string | null) {
    e.preventDefault();
    dropTarget = null;
    const path = e.dataTransfer?.getData(TRACK_MIME);
    const moved = e.dataTransfer?.getData(FOLDER_MIME);
    if (path) await libraryStore.moveSongs([path], folder);
    else if (moved && moved !== folder) await libraryStore.apply({ kind: 'move_folder', id: moved, parent: folder });
  }

  async function dropOnCrate(e: DragEvent, id: string) {
    e.preventDefault();
    dropTarget = null;
    const path = e.dataTransfer?.getData(TRACK_MIME);
    if (path) await libraryStore.addToCrate(id, [path]);
  }

  async function remove(kind: 'folder' | 'crate', id: string) {
    confirmDelete = null;
    await libraryStore.apply(kind === 'folder' ? { kind: 'delete_folder', id } : { kind: 'delete_crate', id });
  }

  /** Focuses and selects a rename box as it appears. */
  function autofocus(node: HTMLInputElement) {
    node.focus();
    node.select();
  }

  function commitRename(kind: 'folder' | 'crate', id: string, value: string) {
    if (libraryStore.editing?.kind !== kind || libraryStore.editing.id !== id) return;
    void libraryStore.rename(kind, id, value);
  }

  function renameKeys(e: KeyboardEvent, kind: 'folder' | 'crate', id: string) {
    const input = e.currentTarget as HTMLInputElement;
    if (e.key === 'Enter' && !e.isComposing && e.keyCode !== 229) {
      e.preventDefault();
      commitRename(kind, id, input.value);
    } else if (e.key === 'Escape') {
      libraryStore.editing = null;
    }
    e.stopPropagation();
  }

  function parentName(f: LibraryFolder): string {
    return f.parent ? `“${folderPath(lib.folders, f.parent)}”` : 'the top level';
  }
</script>

<nav class="tree" aria-label="Library folders and crates">
  <button type="button" class="row top" class:on={selected({ kind: 'all' })} use:tutorial={'library.all'} onclick={() => libraryStore.select({ kind: 'all' })}>
    <span class="name">All songs</span><span class="count tabular">{lib.total}</span>
  </button>
  <button
    type="button"
    class="row top"
    class:on={selected({ kind: 'unfiled' })}
    class:drop={dropTarget === 'unfiled'}
    title="Songs in no folder. Drop a song here to take it out of its folder" use:tutorial={'library.unfiled'}
    onclick={() => libraryStore.select({ kind: 'unfiled' })}
    ondragover={(e) => droppable(e, [TRACK_MIME], 'unfiled')}
    ondragleave={() => leave('unfiled')}
    ondrop={(e) => void dropOnFolder(e, null)}
  >
    <span class="name">Not in a folder</span><span class="count tabular">{unfiled}</span>
  </button>

  <div class="tree-body" role="tree" aria-label="Folders and crates">
  <div
    class="head"
    class:drop={dropTarget === 'folders'}
    role="group"
    aria-label="Folders"
    ondragover={(e) => droppable(e, [FOLDER_MIME], 'folders')}
    ondragleave={() => leave('folders')}
    ondrop={(e) => void dropOnFolder(e, null)}
  >
    <span>Folders</span>
    <button
      type="button"
      class="add"
      title={libraryStore.importFolder ? 'New folder inside the selected folder' : 'New folder'} use:tutorial={'library.folders-new'}
      onclick={() => void libraryStore.newFolder(libraryStore.importFolder)}>+</button
    >
  </div>
  {#each rows as { folder, depth, hasChildren } (folder.id)}
    {@const key = `folder:${folder.id}`}
    {#if confirmDelete?.kind === 'folder' && confirmDelete.id === folder.id}
      <div class="row confirm" style:padding-left={`${8 + depth * 14}px`}>
        <span class="name">Delete “{folder.name}”? Its songs and folders move to {parentName(folder)}.</span>
        <button type="button" class="link danger" onclick={() => void remove('folder', folder.id)}>Delete</button>
        <button type="button" class="link" onclick={() => (confirmDelete = null)}>Keep</button>
      </div>
    {:else}
      <div
        class="row"
        class:on={selected({ kind: 'folder', id: folder.id })}
        class:drop={dropTarget === key}
        style:padding-left={`${4 + depth * 14}px`}
        role="treeitem"
        aria-selected={selected({ kind: 'folder', id: folder.id })}
        aria-expanded={hasChildren ? libraryStore.isOpen(folder.id) : undefined}
        tabindex="0"
        draggable={libraryStore.editing?.id !== folder.id}
        ondragstart={(e) => {
          e.dataTransfer?.setData(FOLDER_MIME, folder.id);
          if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
        }}
        ondragover={(e) => droppable(e, [TRACK_MIME, FOLDER_MIME], key)}
        ondragleave={() => leave(key)}
        ondrop={(e) => void dropOnFolder(e, folder.id)}
        onclick={() => libraryStore.select({ kind: 'folder', id: folder.id })} use:tutorial={'library.folder'}
        onkeydown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            libraryStore.select({ kind: 'folder', id: folder.id });
          } else if (e.key === 'ArrowRight') {
            e.preventDefault();
            if (hasChildren && !libraryStore.isOpen(folder.id)) libraryStore.toggleOpen(folder.id);
          } else if (e.key === 'ArrowLeft') {
            e.preventDefault();
            if (hasChildren && libraryStore.isOpen(folder.id)) {
              libraryStore.toggleOpen(folder.id);
            } else if (folder.parent) {
              libraryStore.select({ kind: 'folder', id: folder.parent });
            }
          } else if (e.key === 'F2') {
            libraryStore.editing = { kind: 'folder', id: folder.id };
          }
        }}
      >
        <button
          type="button"
          class="twisty"
          class:hidden={!hasChildren}
          aria-label={libraryStore.isOpen(folder.id) ? 'Close folder' : 'Open folder'}
          tabindex="-1"
          onclick={(e) => {
            e.stopPropagation();
            libraryStore.toggleOpen(folder.id);
          }}>{libraryStore.isOpen(folder.id) ? '▾' : '▸'}</button
        >
        {#if libraryStore.editing?.kind === 'folder' && libraryStore.editing.id === folder.id}
          <input
            class="ui-input rename"
            value={folder.name}
            aria-label="Folder name"
            use:autofocus
            onclick={(e) => e.stopPropagation()}
            onkeydown={(e) => renameKeys(e, 'folder', folder.id)}
            onblur={(e) => commitRename('folder', folder.id, e.currentTarget.value)}
          />
        {:else}
          <span
            class="name"
            title={`${folderPath(lib.folders, folder.id)} · double-click to rename`}
            role="presentation"
            ondblclick={() => (libraryStore.editing = { kind: 'folder', id: folder.id })}>{folder.name}</span
          >
          <span class="count tabular">{counts.get(folder.id) ?? 0}</span>
          <span class="tools">
            <button
              type="button"
              class="tool"
              title="New folder inside" use:tutorial={'library.folder-add'}
              onclick={(e) => {
                e.stopPropagation();
                void libraryStore.newFolder(folder.id);
              }}>+</button
            >
            <button
              type="button"
              class="tool"
              title="Delete folder (its songs stay in the library)" use:tutorial={'library.folder-delete'}
              onclick={(e) => {
                e.stopPropagation();
                confirmDelete = { kind: 'folder', id: folder.id };
              }}>×</button
            >
          </span>
        {/if}
      </div>
    {/if}
  {:else}
    <p class="empty">No folders yet. Importing a folder makes one, or use +.</p>
  {/each}

  <div class="head">
    <span>Crates</span>
    <button type="button" class="add" title="New crate" use:tutorial={'library.crates-new'} onclick={() => void libraryStore.newCrate()}>+</button>
  </div>
  {#each crates as c (c.id)}
    {@const key = `crate:${c.id}`}
    {#if confirmDelete?.kind === 'crate' && confirmDelete.id === c.id}
      <div class="row confirm">
        <span class="name">Delete crate “{c.name}”? Its songs stay in the library.</span>
        <button type="button" class="link danger" onclick={() => void remove('crate', c.id)}>Delete</button>
        <button type="button" class="link" onclick={() => (confirmDelete = null)}>Keep</button>
      </div>
    {:else}
      <div
        class="row crate"
        class:on={selected({ kind: 'crate', id: c.id })}
        class:drop={dropTarget === key}
        role="treeitem"
        aria-selected={selected({ kind: 'crate', id: c.id })}
        tabindex="0"
        ondragover={(e) => droppable(e, [TRACK_MIME], key)}
        ondragleave={() => leave(key)}
        ondrop={(e) => void dropOnCrate(e, c.id)}
        onclick={() => libraryStore.select({ kind: 'crate', id: c.id })} use:tutorial={'library.crate'}
        onkeydown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            libraryStore.select({ kind: 'crate', id: c.id });
          } else if (e.key === 'F2') {
            libraryStore.editing = { kind: 'crate', id: c.id };
          }
        }}
      >
        <span class="crate-mark" aria-hidden="true">▤</span>
        {#if libraryStore.editing?.kind === 'crate' && libraryStore.editing.id === c.id}
          <input
            class="ui-input rename"
            value={c.name}
            aria-label="Crate name"
            use:autofocus
            onclick={(e) => e.stopPropagation()}
            onkeydown={(e) => renameKeys(e, 'crate', c.id)}
            onblur={(e) => commitRename('crate', c.id, e.currentTarget.value)}
          />
        {:else}
          <span
            class="name"
            title="Double-click to rename"
            role="presentation"
            ondblclick={() => (libraryStore.editing = { kind: 'crate', id: c.id })}>{c.name}</span
          >
          <span class="count tabular">{crateCounts.get(c.id) ?? 0}</span>
          <span class="tools">
            <button
              type="button"
              class="tool"
              title="Delete crate (its songs stay in the library)" use:tutorial={'library.crate-delete'}
              onclick={(e) => {
                e.stopPropagation();
                confirmDelete = { kind: 'crate', id: c.id };
              }}>×</button
            >
          </span>
        {/if}
      </div>
    {/if}
  {:else}
    <p class="empty">No crates yet. A song can be in any number of crates: drag songs onto one.</p>
  {/each}
  </div>

  {#if libraryStore.error}
    <p class="error" role="alert">
      {libraryStore.error}
      <button type="button" class="link" onclick={() => (libraryStore.error = null)}>OK</button>
    </p>
  {/if}
</nav>

<style>
  .tree {
    display: flex;
    flex-direction: column;
    gap: 1px;
    font-size: 11px;
    padding: 2px 6px 6px;
  }

  .tree-body {
    display: contents;
  }

  .row {
    display: flex;
    align-items: center;
    gap: 4px;
    min-height: 22px;
    padding: 1px 6px 1px 4px;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--text-secondary);
    text-align: left;
    cursor: pointer;
    font: inherit;
    width: 100%;
  }

  .row.top {
    padding-left: 8px;
  }

  .row.on {
    background: var(--bg-control-active);
    color: var(--text-primary);
  }

  .row.drop,
  .head.drop {
    border-color: var(--accent-bright);
    background: var(--bg-control-hover);
  }

  @media (hover: hover) {
    .row:hover:not(.on):not(.confirm) {
      background: var(--bg-control);
    }
    .row:hover .tools {
      visibility: visible;
    }
  }

  .row:focus-within .tools {
    visibility: visible;
  }

  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .confirm .name {
    white-space: normal;
    color: var(--text-primary);
  }

  .count {
    color: var(--text-muted);
    font-size: 10px;
  }

  .twisty {
    width: 14px;
    padding: 0;
    border: none;
    background: none;
    color: var(--text-muted);
    cursor: pointer;
    font-size: 9px;
  }

  .twisty.hidden {
    visibility: hidden;
  }

  .crate-mark {
    width: 14px;
    text-align: center;
    color: var(--text-muted);
    font-size: 10px;
  }

  .tools {
    visibility: hidden;
    display: inline-flex;
    gap: 2px;
  }

  .tool,
  .add {
    border: none;
    background: none;
    color: var(--text-muted);
    cursor: pointer;
    padding: 0 3px;
    font-size: 13px;
    line-height: 1;
  }

  .tool:hover,
  .add:hover {
    color: var(--text-primary);
  }

  .head {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: 8px;
    padding: 2px 4px 2px 8px;
    border: 1px solid transparent;
    border-radius: 4px;
    color: var(--text-muted);
    text-transform: uppercase;
    letter-spacing: 0.05em;
    font-size: 10px;
  }

  .rename {
    flex: 1;
    min-width: 0;
    height: 20px;
    font-size: 11px;
  }

  .empty {
    margin: 2px 8px;
    color: var(--text-muted);
    line-height: 1.4;
  }

  .error {
    margin: 6px 4px 0;
    color: var(--accent-mute-fg);
    line-height: 1.4;
  }

  .link {
    background: none;
    border: none;
    color: var(--accent-bright);
    cursor: pointer;
    padding: 0 4px;
    font: inherit;
  }

  .link.danger {
    color: var(--accent-danger);
  }
</style>
