# Review 03: UI correctness (Svelte UI and IPC layer)

**Verdict.** The hand-written IPC types match the Rust serde structs exactly, and the rune usage is mostly sound: no effect loops, listeners are cleaned up, and localStorage reads are guarded. The real problems are in the stores' async flows and the v2 screens. Edits are not serialized, and multi-step edits are not atomic. Some session state (the transition being edited) leaks between setlists. In several places user input is silently lost or replaced. A new user also cannot get any songs into the app at all.

`npm test` (31 pass) and `npx svelte-check` (0 errors, 0 warnings) are both clean. None of the issues below are caught by them.

## Summary

| ID | Severity | Title | Location |
|---|---|---|---|
| UI-1 | high | First launch is a dead end: there is no way to import songs | `App.svelte:288-320`, `SetlistView.svelte:1022-1029`, `stores/setlist.svelte.ts:18,73-75,110` |
| UI-2 | high | The transition being edited follows you into other setlists; saving it swaps the screen to the old setlist | `stores/setlist.svelte.ts:68-70,138-141,361-366,486-495`; `v2.rs:405,445-458,1039` |
| UI-3 | high | Overlapping setlist edits lose changes, and older responses overwrite newer ones | `stores/setlist.svelte.ts:159-170,264-286`; `SetlistView.svelte:989-991,1036-1038`; `v2.rs:608-627` |
| UI-4 | high | Stem Solo/Unsolo deletes statements by stale ids | `stores/project.svelte.ts:294-316,371-415` |
| UI-5 | high | Opening another transition silently discards the open one's unsaved edits | `stores/setlist.svelte.ts:375-390`; `SetlistView.svelte:812-839`; `v2.rs:940` |
| UI-6 | medium | Multi-step edits that fail partway leave the UI showing a script the engine no longer has | `stores/project.svelte.ts:335-415,731-854,1029-1097` |
| UI-7 | medium | Clearing a number field commits 0 (40 BPM, a quarter-bar transition, a keyframe at song start) | `SetlistBar.svelte:22-32,64-79`; `TopTransportBar.svelte:23-35`; `ConsoleDock.svelte:1029-1033,1108-1112,1688-1689` |
| UI-8 | medium | Clicking a song's BPM and clicking away pins its tempo | `SetlistView.svelte:140-154,754-775` |
| UI-9 | medium | Timeline undo/redo: key-repeat corrupts redo history; a failed undo loses the step | `stores/project.svelte.ts:1120-1148` |
| UI-10 | medium | Typed drafts are overwritten when an unrelated update lands | `SetlistView.svelte:111-116`; `ConsoleDock.svelte:205-209,1420-1430` |
| UI-11 | medium | The transition picker shows a choice the setlist refused | `SetlistView.svelte:265-267,815-830` |
| UI-12 | medium | The joint actions row is tied to an index, so Rename/Delete can hit a different transition | `SetlistView.svelte:251-273,851-882` |
| UI-13 | medium | Keyboard users can't add library songs, reorder the setlist, or open nested folders | `SetlistView.svelte:675-691,970-991`; `LibraryTree.svelte:142-175` |
| UI-14 | low | Playing the set from the setlist screen wipes the transition editor's undo history | `stores/setlist.svelte.ts:308-324`; `stores/project.svelte.ts:149-167` |
| UI-15 | low | A live setlist edit replaces the timeline script but keeps its undo stack | `stores/project.svelte.ts:1411-1413`; `App.svelte:264-274` |
| UI-16 | low | Overlapping snapshots: the slower peak fetch wins, so a new song's waveform can be blank | `stores/project.svelte.ts:1415-1467` |
| UI-17 | low | The timeline's Export writes into the hidden app-data folder; the tutorial says "beside your .mix file" | `main.rs:2005-2023`; `v2.rs:129-131,410-413,940`; `tutorials/areas/timeline.ts:127` |
| UI-18 | low | Escape in a library folder/crate rename likely commits the rename | `LibraryTree.svelte:86-91,176-185,251-260` |
| UI-19 | low | In the timeline, Space can't activate a focused button, and Ctrl/Cmd+E fires while typing | `App.svelte:181-195` |

---

## UI-1: First launch is a dead end: there is no way to import songs

- **Severity**: high
- **Location**: `ui/src/stores/setlist.svelte.ts:18` (always starts on `setlist`), `:73-75` and `:110` (`show('set')` needs songs), `:68-70` (`show('transition')` needs an open transition); `ui/src/App.svelte:288-320` (ConsoleDock is only mounted outside the setlist view); `ui/src/components/ConsoleDock.svelte:86-104,544-553` (the only import buttons); `ui/src/components/SetlistView.svelte:1022-1029`; `crates/mix-tauri/tauri.conf.json:16` (`dragDropEnabled: false`); `ui/src/stores/project.svelte.ts:54`.
- **What's wrong**: The library can only be filled from the ConsoleDock's Library tab. That tab is only rendered in the Transition and Set views. To reach those views you need songs in the setlist (`canShowSet`) or an open transition (`canShowTransition`). Songs come only from the library, and the setlist screen accepts only the app's internal drag types (OS file drops are disabled). The empty-state text tells the user to "import songs from the timeline's library panel", but that panel can't be reached. The footer's default status, "Create or open a .mix file to begin", is left over from v1: v2 has no Open-mix action.
- **User scenario**: Fresh install, empty library. Click New setlist and save `friday.set`. The library panel says "The library is empty: import songs from the timeline's library panel." The Set and Transition buttons are greyed out ("add songs to a setlist first"), and Ctrl+3 does nothing. Dragging FLACs from Finder does nothing. The only way forward is "Import a v1 mix…", which needs a `.mix` file the user may not have.
- **Fix**: Add "Import files…" and "Import folder…" to the setlist screen's library panel. Move `handleImportLibraryFiles` and `handleImportLibraryFolder` from ConsoleDock into the library store, and call them from both panels. Reword the empty state, and set the initial `statusMessage` to something true for v2 (or leave it empty).
- **Effort**: S
- **Confidence**: confirmed

## UI-2: The transition being edited follows you into other setlists; saving it swaps the screen to the old setlist

- **Severity**: high
- **Location**: `crates/mix-tauri/src/v2.rs:445-458` (`open_path` keeps `session.editing`), `:405` (every view reports the session's `editing`, whatever setlist it belongs to), `:1039` (save returns the *editing* setlist's view); `ui/src/stores/setlist.svelte.ts:68-70`, `:138-141`, `:361-366`, `:486-495`; `ui/src/components/SetlistView.svelte:812`; `ui/src/components/SetlistBar.svelte:34-36`.
- **What's wrong**: `EditingTransition.setlist` is sent to the UI but never compared with `setlist.path`. Setlist uids are small per-file counters (`crates/mix-set/src/setlist.rs:194-196`), so the `from_uid`/`to_uid` match in `editingJoint` usually finds a joint in the *other* setlist. `save()` then sets `this.setlist = saved.view`, which is the view of the setlist the transition came from. The backend's open setlist (`current_path`) is still the new one.
- **User scenario**: In setlist A, click Edit on the first transition (songs uid 1→2) and change it without saving. Press Ctrl+1, click Open, and pick setlist B. B's first transition shows "In the editor", and Transition is enabled. Press Ctrl+2: A's songs play, but the bar names B's songs. Click Save: the screen now lists setlist A, while the backend still has B open. Remove a song in what looks like A: the `remove {uid}` goes to B and deletes whichever B song has that uid.
- **Fix**:
  - UI: in `canShowTransition`, `editingJoint` and `editingInTimeline`, treat `editing` as present only when `editing.setlist === setlist.path`. After a save, if `saved.view.path !== this.setlist?.path`, call `refresh()` instead of showing the returned view.
  - Backend (one line, Rust lane): have `open_path` either clear `editing` when the path changes, or report it only for its own setlist.
- **Effort**: S
- **Confidence**: confirmed

## UI-3: Overlapping setlist edits lose changes, and older responses overwrite newer ones

- **Severity**: high
- **Location**: `ui/src/stores/setlist.svelte.ts:159-170` (`run`), `:264-267` (`edit`), `:281-286` (`addSongs`), `:375-390` (`editTransition`); `ui/src/components/SetlistView.svelte:989-991` (double-click to add), `:717` (remove), `:1036-1038` with `:2053-2065` (the busy toast doesn't block input); `crates/mix-tauri/src/v2.rs:608-627`.
- **What's wrong**: Every setlist action fires its own `invoke`, and nothing waits for an earlier one. `setlist_edit` is an async command, so two of them run in parallel. Each reads the `.set` file, applies its edit and writes it back, with no lock held across the read-modify-write (a Rust-core fix too). On the UI side, `if (view) this.setlist = view` takes whichever response arrives last, even an older one. `run()` also sets `busy = null` when the *first* overlapping task ends, so the toast disappears while a long import is still running. The Edit button is likewise not disabled while busy, so two `transition_edit` calls can race to write the single workspace file (see UI-5).
- **User scenario**: Double-click song X in the library, then song Y about half a second later. Each insert fingerprints its file first. Both edits read the same setlist, so the second write drops the first song: only one of them ends up in the set, and nothing reports it. Another case: during "Importing the mix…", remove a song; the busy toast goes away although the import continues.
- **Fix**: Serialize the store's mutating calls on one promise chain, e.g. `private queue = Promise.resolve(); private enqueue<T>(f: () => Promise<T>) { const p = this.queue.then(f, f); this.queue = p.then(() => {}, () => {}); return p; }`. Use it from `run()`, and keep a count of pending tasks so `busy` clears only at zero. Tag requests with a sequence number and ignore responses older than the last one applied. Disable Edit, Save and the setlist controls while `busy`.
- **Effort**: M
- **Confidence**: confirmed

## UI-4: Stem Solo/Unsolo deletes statements by stale ids

- **Severity**: high
- **Location**: `ui/src/stores/project.svelte.ts:371-415` (loop at 385-390), `:294-316` (`stemStatementIds` reads `this.snapshot`); compare `:1079` ("statement ids are renumbered after each edit").
- **What's wrong**: `toggleClipStemSolo` sends one `DeleteStatements` per stem. Each set of ids comes from `this.snapshot`, which is not updated until the end of the loop. Node ids are parse-order counters (`crates/mix-dsl/src/parser.rs:25-28`), so after the first delete every later statement has a new id. `isolateStems` avoids this by deleting everything in one patch; this function does not.
- **User scenario**: On a song with split stems, click S on Vocals (Drums, Bass and Other get muted). Click S on Vocals again to unsolo. The Drums mutes are deleted and saved. The Bass delete then uses old ids: the backend either refuses with "statement N not found", or (likely) deletes a different statement in the song, such as a user's effect. In the refusal case, Drums is unmuted but Bass and Other stay muted, there's no undo step, and the inspector still shows the old state (see UI-6).
- **Fix**: Gather the ids for all four stems from the same snapshot before any call, send a single `DeleteStatements`, then add the mutes, as `isolateStems` does at `:1080-1081`.
- **Effort**: S
- **Confidence**: confirmed (stale ids); likely (which of the two outcomes happens)

## UI-5: Opening another transition silently discards the open one's unsaved edits

- **Severity**: high
- **Location**: `ui/src/stores/setlist.svelte.ts:375-390`; `ui/src/components/SetlistView.svelte:812-839`; `crates/mix-tauri/src/v2.rs:940` (every transition uses the same `workspace/transition.mix`).
- **What's wrong**: Edits made in the Transition view live only in the workspace file and the timeline's undo stack. Clicking Edit on a different joint overwrites that file and resets `editorHistory`, with no dirty check and no prompt. The "In the editor" tag says unsaved changes are kept, which is only true for the same joint. Discard (`SetlistBar.svelte:157`) also throws edits away with one click and no confirmation.
- **User scenario**: Spend ten minutes shaping transition 2, press Ctrl+1 to check the order, then click Edit on transition 5 to compare. Transition 2's work is gone: its workspace file has been replaced, and Undo can't bring it back.
- **Fix**: Track dirtiness: the opened script text versus `projectStore.snapshot.script_text`, or a non-empty undo stack. When dirty, `editTransition(j)` for a different joint should ask "Save / Don't save / Cancel" and do the same for Discard. Also disable Edit while `busy`.
- **Effort**: M
- **Confidence**: confirmed

## UI-6: Multi-step edits that fail partway leave the UI showing a script the engine no longer has

- **Severity**: medium
- **Location**: `ui/src/stores/project.svelte.ts:335-369` (`setClipStemMute`), `:371-415`, `:731-772` (split loop), `:794-854` (combine loop), `:1029-1045` and `:1048-1069` with `:1076-1097` (`isolateStems` after the user's edit).
- **What's wrong**: These functions await several IPC calls and only call `applySnapshot` and `pushUndo` at the end. Every call commits on the backend and saves to disk (`crates/mix-engine/src/service.rs:118-124`). If a later call throws, the `catch` only sets `error`: the engine has the half-edited script, the UI keeps the old one, and no undo step exists. `UpdateKeyframe` and `ReplaceSpan` send byte offsets taken from the UI's copy (`crates/mix-dsl/src/patcher.rs`, `UpdateKeyframe` arm), so the next drag is applied to different text.
- **User scenario**: Add a stem effect. The edit lands, then `isolateStems` fails on one of its `addEffectKeyframe` calls. The status bar shows an error and the lane shows no new point, but the file has it, with no way to undo it. Then drag a keyframe later in the same song: the byte range now points at shifted text, so the replace lands in the wrong place or fails to compile (likely).
- **Fix**: Declare `let curSnap` outside the `try`. In `catch`, if any step succeeded, still `applySnapshot(curSnap)` and push `prev` to the undo stack, so the UI matches the engine and the partial change can be undone. Longer term, send a script hash or version with byte-range patches and have the backend refuse stale ones.
- **Effort**: M
- **Confidence**: confirmed (desync); likely (wrong-place patch)

## UI-7: Clearing a number field commits 0 (40 BPM, a quarter-bar transition, a keyframe at song start)

- **Severity**: medium
- **Location**: `ui/src/components/SetlistBar.svelte:74,78` → `:22-32`; `ui/src/components/TopTransportBar.svelte:25`; `ui/src/components/ConsoleDock.svelte:1032` (play BPM), `:1111` (file BPM), `:1689` (keyframe beat).
- **What's wrong**: `Number('')` is `0`, which passes every `Number.isFinite` guard. The value is then clamped:
  - Transition length: `Math.max(0.25, 0)` gives a quarter bar, or a cut for a gap. Effects are stretched to fit.
  - Master BPM and play BPM: clamped to 40 (`project.svelte.ts:962,978`).
  - File BPM: clamped to 40 by the backend (`song_edit.rs:590`), which rewrites the song's grid.
  - Keyframe beat: clamped to the song start.
- **User scenario**: In the Transition view, select the Length field, delete "16" to type a new value, then click elsewhere. The transition shrinks to a quarter bar and its effects are squeezed into one beat. Or clear the top bar's BPM field and press Tab: the whole mix drops to 40 BPM.
- **Fix**: Add one helper, `parseNumberField(raw: string): number | null`, that returns null for blank or whitespace. On null, write the current value back into the field and send nothing. Use it for all six inputs.
- **Effort**: S
- **Confidence**: confirmed

## UI-8: Clicking a song's BPM and clicking away pins its tempo

- **Severity**: medium
- **Location**: `ui/src/components/SetlistView.svelte:140-154`, `:754-775`.
- **What's wrong**: The draft starts at `body_bpm ?? bpm`, the tempo the song plays at now, which is usually the set tempo. `commitSongBpm` compares the result with `bpm_override` (usually `null`), so committing an unchanged draft sends `set_song_bpm` with that tempo. The song gets an override and an undo step the user never asked for. Escape is safe; blur and Enter are not.
- **User scenario**: The set is at 128 BPM. Click a song's "124→128" to look at it, then click elsewhere. The song is now pinned at 128. Later, setting the set tempo to 126 moves every song except this one.
- **Fix**: Remember the draft's initial text, and return early when the committed text equals it. Or start the draft from `bpm_override` (empty when there is none) and keep the current tempo as the placeholder, which the markup already provides.
- **Effort**: S
- **Confidence**: confirmed

## UI-9: Timeline undo/redo: key-repeat corrupts redo history; a failed undo loses the step

- **Severity**: medium
- **Location**: `ui/src/stores/project.svelte.ts:1120-1148`; `ui/src/App.svelte:167-180`.
- **What's wrong**: `undo()` pops the stack and pushes `this.snapshot.script_text` onto redo *before* the call. `this.snapshot` changes only when the response arrives. Holding Ctrl+Z repeats the key every ~30 ms, which is faster than a compile, so each queued undo pushes the same stale text onto redo. If `updateScriptText` fails, the popped entry is gone and redo holds a copy of the current text. `redo()` has the same flaw.
- **User scenario**: Make five edits (S1…S5), then hold Ctrl+Z to step back to S2. Redo now holds several copies of S5 instead of S5, S4, S3: the first redo jumps straight to S5 and the rest do nothing. Or undo while the script doesn't compile: the error shows and that undo step is lost.
- **Fix**: Add a `historyBusy` flag (or the queue from UI-3) and ignore undo/redo while one is in flight. Change the stacks only after success, using the text that was current when the call was made.
- **Effort**: S
- **Confidence**: confirmed

## UI-10: Typed drafts are overwritten when an unrelated update lands

- **Severity**: medium
- **Location**: `ui/src/components/SetlistView.svelte:111-116` (name and tempo drafts, `$effect` on `view`); `ui/src/components/ConsoleDock.svelte:205-209` (manual BPM on every snapshot), `:1420-1430`.
- **What's wrong**: These effects copy store values into `bind:value` drafts whenever the store object changes, including while the field is focused. Any setlist response (an add finishing, a refresh) or any snapshot (a live set update, a library relink) resets the user's half-typed text. `TopTransportBar.svelte:13-21` shows the right pattern: it skips the copy while `editingBpm` is true.
- **User scenario**: Double-click a song to add it, then click into the setlist Tempo field and type "12". The add finishes and the field resets to empty. Typing "6" leaves "6", which is under 40, so on blur the field silently reverts. The tempo the user meant to set is lost.
- **Fix**: Track focus (`let editingName = $state(false)` set in `onfocus`/`onblur`) and skip the sync while editing, as the top bar does.
- **Effort**: S
- **Confidence**: confirmed

## UI-11: The transition picker shows a choice the setlist refused

- **Severity**: medium
- **Location**: `ui/src/components/SetlistView.svelte:815-830` (one-way `value={jointValue(j)}`), `:265-267`.
- **What's wrong**: When `set_joint` fails, `setlist` doesn't change, so Svelte never re-applies `value` and the `<select>` keeps the user's pick. Failures include a live set where the joint has become locked, and a variant that doesn't fit.
- **User scenario**: While the set plays, pick "Big drop" for the next transition just as it arms. The error strip appears, but the picker still reads "Big drop" while the set plays the default. The user reads the picker, not the strip.
- **Fix**: After a failed `edit`, reset the select. Either set `e.currentTarget.value = jointValue(j)` in the `onchange` handler once the edit returns undefined, or bump a version `$state` and wrap the select in `{#key}`.
- **Effort**: S
- **Confidence**: confirmed

## UI-12: The joint actions row is tied to an index, so Rename/Delete can hit a different transition

- **Severity**: medium
- **Location**: `ui/src/components/SetlistView.svelte:251-273` (`actionsFor`, `renameDraft`, `confirmDelete`), `:851-882`.
- **What's wrong**: `actionsFor` stores the joint's index. After any change that shifts joints (remove, move, undo, live update), the open row, its rename draft and its pending "Delete from the library, for every setlist?" prompt sit under a different transition. The buttons act on `joints[i]`, the new one.
- **User scenario**: Open ⋯ on transition 3 ("Big drop") and click Delete…. Before confirming, remove song 2 with its × button. The confirmation now sits under the transition that was 4th, and clicking Delete removes that transition from the library, for every setlist. Rename works the same way: the old name in the box is written onto the shifted transition.
- **Fix**: Key the row by `transition.id` (or by `from_uid`/`to_uid`), not by index, and close it when that joint no longer exists or its transition id changes.
- **Effort**: S
- **Confidence**: confirmed

## UI-13: Keyboard users can't add library songs, reorder the setlist, or open nested folders

- **Severity**: medium
- **Location**: `ui/src/components/SetlistView.svelte:970-991` (Enter/click on a library song does nothing unless a replace is pending; adding is `ondblclick` or drag only), `:675-691` (reordering is drag only); `ui/src/components/LibraryTree.svelte:165-175` (twisty is `tabindex="-1"`), `:160-163` (rows handle only Enter and F2), `:98,147` (`role="treeitem"` without a `role="tree"` parent).
- **What's wrong**: The core setlist actions have no keyboard path, and closed folders can't be opened from the keyboard, so their subfolders can't be reached.
- **User scenario**: A keyboard-only user Tabs to "Kungs – Nasty" in the library and presses Enter: nothing happens. There is no way to move song 5 above song 4. A subfolder inside a closed "House" folder can't be selected at all.
- **Fix**:
  - Enter on a library song adds it (or replaces, when a replace is pending).
  - Alt+↑/↓ on a focused song row calls `moveSongs(i, i, i-1 / i+2)`.
  - In the tree, →/← open and close folders, and the container gets `role="tree"`.
- **Effort**: M
- **Confidence**: confirmed

## UI-14: Playing the set from the setlist screen wipes the transition editor's undo history

- **Severity**: low
- **Location**: `ui/src/stores/setlist.svelte.ts:308-324` (`load`, `playFrom`); compare `:111-114` (`show('set')` saves the history with `keepEditorHistory`); `ui/src/stores/project.svelte.ts:149-167` (`openProject` clears the stacks).
- **What's wrong**: Only `show('set')` saves the editor's undo stacks before loading the set. Play set, Space on the setlist screen, and "Play from this song" all go through `load()`, which replaces the project without saving them.
- **User scenario**: Edit a transition, press Ctrl+1, click a song's art to hear the set, then press Ctrl+2. Your edits are there, but the Undo button shows 0.
- **Fix**: In `load()`, call `this.keepEditorHistory()` when `editingInTimeline` is true.
- **Effort**: S
- **Confidence**: confirmed

## UI-15: A live setlist edit replaces the timeline script but keeps its undo stack

- **Severity**: low
- **Location**: `ui/src/stores/project.svelte.ts:1411-1413`; `ui/src/App.svelte:264-274`.
- **What's wrong**: `adoptSnapshot` swaps in the regenerated set without touching `undoStack`/`redoStack`, so those still hold scripts from before the setlist changed.
- **User scenario**: In the Set view, nudge an effect (one undo entry). Press Ctrl+1 and, while the set plays, move a song (the backend pushes the new set). Press Ctrl+3, then Ctrl+Z: the audio goes back to the old song order while the setlist still shows the new one.
- **Fix**: Clear `undoStack` and `redoStack` in `adoptSnapshot`, or push the adopted script as a barrier that undo can't cross.
- **Effort**: S
- **Confidence**: confirmed

## UI-16: Overlapping snapshots: the slower peak fetch wins, so a new song's waveform can be blank

- **Severity**: low
- **Location**: `ui/src/stores/project.svelte.ts:1415-1467`.
- **What's wrong**: Each `applySnapshot` builds its own `nextPeaks` and assigns `peaksByTrack` once its fetches finish. When two snapshots overlap, the slower one assigns last, even if it is the older snapshot.
- **User scenario**: Add a long song to deck A, then quickly add another to deck B. If the first fetch finishes last, deck B's song has no waveform until some later edit.
- **Fix**: Keep a generation counter: `const gen = ++this.peakGen`, and only assign when `gen === this.peakGen`. Or merge results into the current map per track instead of replacing it.
- **Effort**: S
- **Confidence**: confirmed (mechanism)

## UI-17: The timeline's Export writes into the hidden app-data folder; the tutorial says "beside your .mix file"

- **Severity**: low
- **Location**: `crates/mix-tauri/src/main.rs:2005-2023` (exports beside the loaded script); `crates/mix-tauri/src/v2.rs:129-131,410-413,940` (in v2 that script is in `<data dir>/workspace/`); `ui/src/tutorials/areas/timeline.ts:127`; `ui/src/components/TopTransportBar.svelte:84-90`.
- **What's wrong**: In the Transition and Set views, the loaded script is a workspace file. Export… therefore writes to `~/Library/Application Support/DjMixScripter/workspace/exports/<name>/`, a hidden folder. The status line gives the path but offers no Reveal. The card's "beside your .mix file" is not true in any v2 flow.
- **User scenario**: In the Set view, press Ctrl+E, name it "friday" and export. The user looks next to `friday.set` and finds nothing.
- **Fix**: For workspace and preview scripts, export beside the setlist file, as the setlist export already does. Add a Show in Finder button, and update the tutorial text.
- **Effort**: S
- **Confidence**: confirmed

## UI-18: Escape in a library folder/crate rename likely commits the rename

- **Severity**: low
- **Location**: `ui/src/components/LibraryTree.svelte:86-91` (Escape sets `editing = null`), `:176-185,251-260` (`onblur` always calls `rename`); `ui/src/stores/library.svelte.ts:101-109`.
- **What's wrong**: Escape removes the focused input. If the WebView fires `blur` when a focused element is removed, `onblur` saves what was typed. Enter also triggers a second, harmless `rename_folder` call. `SetlistView.commitSongBpm` (`:147`) guards against exactly this; the tree does not.
- **User scenario**: Double-click "House" and type "Hou". Press Escape to cancel: the folder is renamed "Hou".
- **Fix**: In `onblur`, return unless `libraryStore.editing` still names this row. Escape already clears it first.
- **Effort**: S
- **Confidence**: likely (depends on WebKit's blur-on-removal behaviour)

## UI-19: In the timeline, Space can't activate a focused button, and Ctrl/Cmd+E fires while typing

- **Severity**: low
- **Location**: `ui/src/App.svelte:189-195` (Space: `preventDefault`, then play/pause, even on a focused `<button>`; the setlist branch exempts buttons at `:72`), `:181-185` (Ctrl/Cmd+E runs before the `inTextInput` check).
- **What's wrong**: Keyboard users can't press timeline buttons with Space, because it toggles playback instead. Ctrl/Cmd+E opens the export popover from inside text fields.
- **User scenario**: Tab to "Loop" in the top bar and press Space: playback starts and Loop stays off. Or, while typing a variant name, press Ctrl+E: the export popover opens over the field.
- **Fix**: Return early for `BUTTON` targets in the Space branch, as the setlist branch does. Move the Ctrl/Cmd+E handling after the `inTextInput` check.
- **Effort**: S
- **Confidence**: confirmed

---

## Strengths to keep

- `ipc/types.ts` matches the Rust side field for field: `SetlistView`, `SetlistEdit` (`snake_case` tags), `OrganizeAction`, `AstPatchPayload` (PascalCase `kind` tag), `ParamTarget` and `CurveType` (external tagging), `LibraryEntry`, `ProjectSnapshot`. The invoke argument names follow Tauri's camelCase mapping throughout.
- Listener and timer cleanup is consistent: App's `onMount` teardown, the clip menu's capture listeners scoped to an `$effect`, TutorialLayer attaching only while the mode is on, and the cursor poll's in-flight guard.
- localStorage reads are defensive: `savedDockWidth`, `savedLaneHeight`, `clampLibraryWidth(NaN)` and `savedLibrarySort` all fall back cleanly on bad values.
- `isolateStems` already does the right thing, deleting in one patch "because ids are renumbered". It is the template for fixing UI-4.
- The master BPM field in `TopTransportBar` (an `editingBpm` guard; Escape reverts without committing) is the pattern UI-7 and UI-10 should copy.
