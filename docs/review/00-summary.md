# DjMixScripter code review: how to fix what was found

Dec 7, 2026 · @Landon

## Summary

Eight reviewers each examined one aspect of DjMixScripter, at commit `b501844` on the `v2` branch. Together they found 131 issues: 2 critical, 29 high, 66 medium and 34 low.

The foundations are sound. The DSL, setlist model and DSP are well structured, and the Rust and TypeScript IPC types match today. Most findings come from four recurring problems:

1. **Heavy work in the wrong place.** Export, compile-time analysis and stem decoding run on the main thread, under the engine lock, or on the real-time audio thread. This causes freezes, multi-second stalls, and stems dropping out mid-set.
2. **Edits without order or identity.** Async edits overlap with no queue, the engine has one global document known only by its path, and nothing tracks unsaved changes. Edits get lost, or land in the wrong setlist or transition.
3. **Shared files are trusted.** The DSL has no recursion or size limits, saves follow symlinks, and names flow into generated script unescaped. One crafted file can crash the app on every launch or overwrite another file.
4. **No safety net.** The only CI workflow can't pass, macOS never runs the Rust tests, and the tests mostly check code against itself. Confirmed bugs such as overlapping tempo ramps pass the whole suite.

One high finding is a regression from the latest commit, which split the app into three views. On a fresh install there is no way to import songs (UI-1). It is a small fix and the first thing to do.

| Area | Critical | High | Medium | Low | Total |
| --- | --- | --- | --- | --- | --- |
| Architecture | 0 | 4 | 10 | 2 | 16 |
| Rust core correctness | 0 | 4 | 9 | 3 | 16 |
| UI correctness | 0 | 5 | 8 | 6 | 19 |
| Audio and concurrency | 0 | 6 | 10 | 4 | 20 |
| Performance | 2 | 3 | 6 | 4 | 15 |
| Security | 0 | 1 | 6 | 5 | 12 |
| Tests | 0 | 5 | 7 | 4 | 16 |
| Maintainability and build | 0 | 1 | 10 | 6 | 17 |
| **Total** | **2** | **29** | **66** | **34** | **131** |

- **How the review was done.** Eight agents ran in parallel, one per area, and each wrote a full report to `docs/review/`. They were told to check every claim against the source and to keep experiments in a scratchpad, away from the repo and the user's data folders. Before including a section, I checked its most serious claims against the code: ARCH-4, ARCH-6, CORE-2, CORE-4, UI-1, UI-2, AUD-1, AUD-2, AUD-4, PERF-1, PERF-2, SEC-1, SEC-3, MAINT-1 and MAINT-8. All of them held.
- **Duplicates.** Some problems were found by two reviewers, for example AUD-1 and PERF-7, CORE-1 and SEC-2, and MAINT-1 and TEST-2. Each section notes the pair, and the order of work lists each once.
- **How to read this doc.** *Fix first* lists every critical and high finding. *Suggested order of work* groups all 131 into seven batches. The area sections give each finding's file references and fix.

## Fix first: the 31 critical and high findings

These are every critical and high finding, grouped by what the user would experience, most urgent first. Most of them are small. The four architecture items at the end are the exception: they are the long-term cure for several bugs above them, but they should be planned rather than rushed. The area sections below give file and line references for each.

| Group | ID | Problem | Fix | Effort |
| --- | --- | --- | --- | --- |
| Can't start | UI-1 | A fresh install has no way to import songs (a regression from the three-view split). | Add Import files/folder to the setlist library panel and reword the empty state. | S |
| Work lost | SEC-1 | Saves and exports follow planted symlinks, which allows overwriting any file. | One `write_replace` helper using an O\_EXCL temp file and rename, for every write. | M |
| Work lost | CORE-4 | CLI `render` truncates its input when the output names the same file another way. | Compare canonical paths, and copy through a temp file. | S |
| Work lost | UI-5 | Opening another transition discards unsaved edits without asking. | Dirty tracking plus a Save / Don't save / Cancel prompt. | M |
| Work lost | UI-3 | Overlapping setlist edits lose changes. | One promise queue in the store, sequence numbers, controls disabled while busy, plus AUD-11's backend lock. | M |
| Work lost | UI-2 | The transition being edited follows you into other setlists. | Scope `editing` to its own setlist, in the UI and in `open_path`. | S |
| Work lost | CORE-2 | Saving from the transition editor resets the tempo change. | Always keep the tempo statement in the workspace, even when the tempos match. | M |
| Work lost | UI-4 | Stem Solo/Unsolo deletes statements by stale ids. | Gather all ids from one snapshot and send one delete. | S |
| Crash or freeze | CORE-1 | A self-applying template overflows the stack and aborts the app (same as SEC-2). | Depth limits in the parser and compiler, and a template recursion check. | S |
| Crash or freeze | AUD-2 | Export renders on the main thread under the engine lock. | `async` plus `spawn_blocking` on a snapshot, with progress and cancel. | S |
| Crash or freeze | AUD-5 | Compiling analyses uncached songs on the main thread, under the lock. | Split compile into prepare (outside the lock) and commit (inside it). | M |
| Crash or freeze | PERF-1 | After the first Play, every edit decodes all placed songs' stems: about a 7 s stall and 5.4 GB. | Decode stems for warm tracks only. | S |
| Crash or freeze | PERF-2 | Waveform peaks in a deep `$state`: about 98 MB of heap per song. | `$state.raw` for peaks, `snapshot` and `library`. | S |
| Breaks mid-set | AUD-1 | Every edit wipes the playing engine's stems (same as PERF-7). | Merge the stem maps instead of replacing them. | S |
| Breaks mid-set | AUD-3 | Playback stops silently while the UI still says playing, and a missing song ends the set. | Report producer errors through `get_cursor`, and play missing sources as silence. | M |
| Breaks mid-set | AUD-4 | Frames are dropped when the device rate is more than twice the mix rate. | Size the free-space check by the resampler's maximum output, and keep the remainder. | S |
| Breaks mid-set | AUD-6 | Audio is held as `f64` and stems are never evicted: about 1 GB per song (same as PERF-5). | `f32` storage and one byte-budgeted LRU. | M |
| Breaks mid-set | CORE-3 | Overlapping tempo ramps build a corrupt tempo map. | Reject overlapping segments in `from_segments`, and resolve overlaps in `build_tempo_map`. | M |
| Slow edits | PERF-3 | Every compile re-parses each song's \~3 MB analysis JSON. | An in-memory analysis cache, with peaks in a separate file. | M |
| Slow edits | PERF-4 | Every snapshot carries a \~6.5 MB tempo lookup table the UI never reads. | `#[serde(skip)]` the LUT and rebuild it on load. | S |
| Slow edits | PERF-5 | Decoded audio cache, as AUD-6. | Fixed with AUD-6. | M |
| No safety net | MAINT-1 | The only CI workflow can't pass, and macOS is never tested (same as TEST-2). | A `ci.yml` on push and PR, Linux and macOS, Node 22, `ui/dist` built first. | S |
| No safety net | TEST-2 | No tests run on push, and the test job isn't sandboxed. | Fixed with MAINT-1, plus a temp `HOME` check. | S |
| No safety net | TEST-1 | One test takes 293 s because DSP runs unoptimised. | `opt-level = 3` for the DSP crates in dev builds, and small fixtures. | S |
| No safety net | TEST-3 | Tempo maths is only tested against itself, so CORE-3 passes. | Property tests with an integral oracle. | S |
| No safety net | TEST-4 | 64 commands and every DTO are mirrored by hand, with no check. | A Node contract test reading the Rust sources, then shared JSON fixtures. | S–M |
| No safety net | TEST-5 | No tests or runner for the UI stores. | Vitest with `mockIPC`, starting with `setlistStore`. | M |
| Structure | ARCH-1 | One global engine document, identified by path; `publish` writes to whatever is loaded. | Give the document an identity (`DocRef` with a generation), and make publish compare it. | M |
| Structure | ARCH-2 | v2 compiles to v1 script text, and every consumer re-parses it. | Return `CompiledSet { script, mix }` from `compile_setlist`. | L |
| Structure | ARCH-3 | The transition editor is the full v1 editor on a lossy round trip; its rules are checked only at save. | A backend `EditPolicy` per document kind, checked on every edit. | M |
| Structure | ARCH-4 | `main.rs` re-implements DSL text edits three to five times, with diverging semantics. | Move them into `mix-dsl::edit` and test them there (TEST-10). | M |

## Architecture and module boundaries

The lower crates are cleanly layered. The risk sits higher up, in three places:

- one global engine "document" that every view shares, keyed only by its file path;
- v2 compiling to v1 script text and re-parsing it;
- DSL text surgery copied several times into `mix-tauri/src/main.rs`.

Fix ARCH-4 first: one shared text-edit module makes every later step safer.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| ARCH-1 | High | One engine document shared by the Transition and Set views, identified by path. `publish` writes to whatever is loaded, so a Ctrl+2 during a live edit can land in the wrong script, and undo in the Set view replays stale text (v2.rs:72-79, setlist.svelte.ts:138-150). | Add `DocRef { kind, path, generation }` to `ProjectSnapshot`. Make `publish(expected, script)` compare-and-swap under the engine lock. Key UI views on `doc.kind` and ignore snapshots for other docs. Disable or redefine undo in the Set view. | M |
| ARCH-2 | High | `compile_setlist` returns script text that four call sites re-parse; placements lose their identity (compile.rs:101-109). | Return the compiled `CompiledMix` alongside the text. Add `EngineService::load_text` so preview and export skip temp files. Carry a stable placement key (`{uid}/song`) through the IR. | L (steps 1–2 are S/M) |
| ARCH-3 | High | The transition editor is the full v1 editor; workspace rules (decks A/B, no loops or templates) are only checked at save, so work is silently dropped then (import.rs:244,343,360). | Have the backend own an `EditPolicy` per document kind, checked before each edit and sent to the UI to disable controls. Run `read_workspace` as a dry run after each commit and show "will be dropped on save" live. | M |
| ARCH-4 | High | `main.rs` re-implements DSL text surgery 3–5 times with diverging rules, including a second `apply_edits` and a direct `std::fs::write` (main.rs:1263) that bypasses `commit_script_text`. | Move `set_mix_setting`, `remove_scripted_tempo`, `add_song`, `extract_stems`, one `apply_edits` and one track-id generator into a `mix-dsl::edit` module. Route every text change through `commit_script_text`. Split `main.rs` into `commands/*.rs`. | M |
| ARCH-5 | Medium | No application-service layer: the CLI and the app each re-implement paths, setlist loading and export. | Create a `mix-app` crate with `AppPaths`, `SetlistService` (the bodies of the `v2.rs` `*_impl` functions) and `ExportService` with one CUE writer. Make `v2.rs` and the CLI thin adapters. | M |
| ARCH-6 | Medium | `mix-engine` is a grab bag and depends on the v2 domain crate `mix-set`. | Split out `mix-library` (library, org, locate, art). Move `import_mix_file` into `mix-set`, and drop the `mix-set` dependency from `mix-engine`. | M |
| ARCH-7 | Medium | The IPC contract is hand-mirrored in `types.ts`, and wire types double as persisted types (`tempo_map.lut` ships to the UI). | Generate TS bindings with `tauri-specta` or `ts-rs`, with a CI diff check. Add explicit DTOs, and derive `Deserialize` on `AstPatch` to delete `AstPatchDto`. | M |
| ARCH-8 | Medium | Effect parameters (keys, ranges, defaults) are defined in six places across Rust and TS. | One `fx_params` registry in `mix-types`, iterated by the compiler, `set_fx_default` and `mix-set`, and exported to `manipSpecs.ts`. | M |
| ARCH-9 | Medium | The UI performs composite edits as N separately committed IPC calls (N undo steps, partial failure). | Add an `edit_batch(ops)` command that applies them in memory and commits once. Move stem mute/solo/isolate policy to Rust. | M |
| ARCH-10 | Medium | `projectStore` is a 1,500-line god store that other stores write into, via an import-time hook (`bounceBlockedReason`). | Split it into document, transport and selection stores with explicit methods. Replace the hook with the backend `EditPolicy` (ARCH-3). | M |
| ARCH-11 | Medium | `TimelineCanvas.svelte` (3,650 lines) also formats DSL text and re-implements tempo evaluation. | Extract `lib/timeline/geometry.ts`, a gesture state machine and draw passes, one per PR. Let Rust format DSL values; evaluate tempo from segments the backend sends. | L |
| ARCH-12 | Medium | The library index, folders and crates live in the OS cache directory, so clearing the cache loses user data. | Move them to the data directory, with a one-time migration on startup. Keep only regenerable files in the cache. | S |
| ARCH-13 | Medium | "Rendered clip" is a filename convention shared across crates, and fold-renders duplicates the import save loop. | Record `rendered = true` in the track declaration and library entry. Extract one `save_imported_transitions` in `mix-set`. | S |
| ARCH-14 | Medium | Library and stem workers live in the Tauri binary with ad hoc cache instances. | Move them into `mix-library` as a `LibraryService` with an event-sink trait. Share one analysis cache and one stem cache. | M |
| ARCH-15 | Low | Dead v1 project lifecycle (`open_last_project`, `new_project`) is still exposed after the view split. | Delete the commands and store methods, and record in V2\_DESIGN that standalone `.mix` editing is gone. | S |
| ARCH-16 | Low | `DslError` becomes "DSP initialization error", then a bare string. | Add `MixError::Script` and a typed IPC error (`Script{span}`, `Conflict`, `Io`, …). | S |

## Correctness bugs in the Rust core

All 16 bugs were reproduced against the real crates. The worst four are:

- a script that can crash the whole app;
- the transition editor silently changing a saved transition's tempo change;
- a corrupt tempo map;
- a CLI command that empties its own input file.

Every fix below should land with the regression test named in 02-rust-core-correctness.md.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| CORE-1 | High | `apply t(bars = bars)` or a template that applies itself recurses until the stack overflows, which aborts the app; the GUI recompiles on every edit (compiler.rs:900-927, 991-1012). | Evaluate template arguments in the caller's scope before binding (also fixes CORE-9). Track an expansion stack capped at \~32 and return a spanned "template applies itself" error. Test self, mutual and argument recursion. | S |
| CORE-2 | High | Saving from the editor resets the tempo change: with equal BPMs no ramp is written, and a cut is written as constant segments, so read-back invents a full-length S-curve (workspace.rs:189-202, import.rs:394-414). | In `read_workspace`, when the overlap has no ramp and the BPMs are equal, carry `original.tempo` over (scaled if the length changed). Read a step between consecutive segments as a cut. Round-trip test for both cases. | M |
| CORE-3 | High | Overlapping tempo ramps build a corrupt map: time jumps 7.6 s across 0.01 beat. The GUI's own "add tempo point" creates the overlap (tempo.rs:61-88, song\_edit.rs:80-81). | `TempoMap::from_segments` rejects segments that don't meet end to start. `build_tempo_map` reports overlaps with the statement's span. Adding a tempo point inside a ramp splits the ramp or refuses. | M |
| CORE-4 | High | `djmix render` and `set render` truncate the input file to 0 bytes when the output names it differently (`./x.mix` vs `x.mix`) (mix-cli main.rs:266-270, 487-491). | Compare canonical paths, or skip when `(dev, ino)` match. Copy through a temp file and rename (reuse `write_atomic` from mix-analysis). | S |
| CORE-5 | Medium | A `#` comment inside a multi-line effect corrupts the saved `.trans`, which then fails to load (text.rs:110, 125-127). | Re-emit statements from tokens (comments are already dropped by the lexer), keeping string literals intact. | S |
| CORE-6 | Medium | `connect_keyframes` across two songs' blocks copies times onto the wrong song's grid (song\_edit.rs:328-345). | Refuse when the two statements have different owning `play` blocks, or rewrite the time from the compiled mix beat. | S |
| CORE-7 | Medium | `set_track_bpm` on a track declared without `{ }` writes into the path string or breaks parsing (song\_edit.rs:606-611). | Insert `  { bpm = X } ` after the path when there is no block; keep the block span in `TrackDecl`. | S |
| CORE-8 | Medium | Units are ignored: `cue_in = 30s` means 30 beats (compiler.rs:1231, 1241-1266). | Make evaluation return `(value, unit)`. Reject incompatible units with a spanned error, or convert seconds through the tempo map where meaningful. | M |
| CORE-9 | Medium | Template arguments are evaluated in the callee's scope (dynamic scoping). | Evaluate arguments in the parent scope, then bind; evaluate defaults afterwards in the template's scope. | S |
| CORE-10 | Medium | "Unroll template" pastes argument text without parentheses, so `4 + 4` changes meaning (patcher.rs:198-209). | Parenthesize any multi-token value, or substitute the evaluated number. | S |
| CORE-11 | Medium | Shifting effect times treats `+Nb` inside an `at` block as lane time, moving it twice (text.rs:255-324). | Leave relative times inside `at` bodies alone, or reject `at` blocks in lanes (v2 never writes them). | S |
| CORE-12 | Medium | A transition's `fx` value equal to the setlist's is dropped on save, so it changes when the setlist's value changes (workspace.rs:536-541). | Keep a key the original transition had; drop only removed or inherited-and-unchanged keys. Compare numerically. | S |
| CORE-13 | Medium | `sample_rate`, `initial_bpm` and track `bpm` aren't validated; 0 is accepted (compiler.rs:72-83, 266-272). | Validate ranges at compile time with spanned errors (sample rate 8k–384k, BPM 20–400, finite loudness), and in `GridOverrides::open`. | S |
| CORE-14 | Low | Stem lanes don't survive the editor round trip: they come back as `stem.*` effects. | In `read_workspace`, move `stem.<kind>` effects back into a `Lane`. | S |
| CORE-15 | Low | Compile errors point at bytes 0..0, and a backwards tempo ramp reports an unrelated cause. | Pass real spans into `parse_curve_type`; reject `b1 <= b0` with the leg's span. | S |
| CORE-16 | Low | `bar 2.12` is accepted and extra digits are rounded. | Parse the raw token: integer bar ≥ 1 and beat 1–4, else a spanned error. | S |

## Correctness bugs in the Svelte UI and IPC layer

The most urgent UI bug is a regression from the recent split into three views: on a fresh install there is no way to import songs. After that, most UI bugs come from async calls that overlap or fail partway, where the UI and the engine stop agreeing about the script.

- **Three fixes cover several bugs at once.** Run every mutating call through one queue (UI-3, UI-9). Track whether the open transition is dirty (UI-5). Scope `editing` to its own setlist (UI-2).
- **Checked and clean.** `types.ts` matches the Rust types. `npm test` (31 tests) and `svelte-check` both pass.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| UI-1 | High | First launch is a dead end. The only import buttons are in ConsoleDock, which the setlist view never shows. The empty state says "import songs from the timeline's library panel", and you can't reach that panel without songs. Drag-drop is off. `SetlistView.svelte:1022-1029`, `ConsoleDock.svelte:86-104,544-553`, `setlist.svelte.ts:18,68-75`. | Move `handleImportLibraryFiles`/`handleImportLibraryFolder` into the library store. Add "Import files…" and "Import folder…" to the setlist library panel. Reword the empty state and the initial `statusMessage`. | S |
| UI-2 | High | The transition being edited follows you into other setlists, and saving it switches the screen back to its own setlist. `open_path` keeps `session.editing`, and every view reports it. `v2.rs:405,445-458,1039`, `setlist.svelte.ts:68-70,138-141,361-366`. | UI: treat `editing` as present only when `editing.setlist === setlist.path`. After a save to a different setlist, call `refresh()` instead of showing the returned view. Backend: report `editing` only for its own setlist. | S |
| UI-3 | High | Overlapping setlist edits lose changes, because an older response can overwrite a newer one. Double-click add, remove, and the busy toast all leave input enabled. `setlist.svelte.ts:159-170,264-286,375-390`, `v2.rs:608-627`. | Run every mutating call through one promise chain (`enqueue`) and clear `busy` only when the queue is empty. Tag requests with sequence numbers and drop stale replies. Disable Edit, Save and the setlist controls while busy. | M |
| UI-4 | High | Stem Solo/Unsolo deletes statements by stale ids. Each delete renumbers the ids, so the second stem's delete hits the wrong line or fails. `project.svelte.ts:371-415` (loop at 385-390). | Collect the ids for all four stems from one snapshot. Send a single `DeleteStatements`, then add the mutes, as `isolateStems` already does (`:1079-1081`). | S |
| UI-5 | High | Opening another transition throws away the open one's unsaved edits without asking. Every transition shares `workspace/transition.mix`. `setlist.svelte.ts:375-390`, `SetlistView.svelte:812-839`, `v2.rs:940`. | Track dirtiness: the opened text against the current `script_text`, or a non-empty undo stack. When dirty, ask Save / Don't save / Cancel before opening another joint or discarding. Disable Edit while busy. | M |
| UI-6 | Medium | A multi-step edit that fails partway leaves the UI showing a script the engine no longer has, and later byte-range patches can land in the wrong place. `project.svelte.ts:335-415,731-854,1029-1097`. | Hoist `curSnap` out of the `try`. On failure, if any step succeeded, apply that snapshot and push `prev` to undo. Later: send a script version with each patch so the backend can refuse stale ones. | M |
| UI-7 | Medium | Clearing a number field commits 0: tempo 40 BPM (after clamping), a quarter-bar transition, or a keyframe at beat 0. `SetlistBar.svelte:22-32,74,78`, `TopTransportBar.svelte:25`, `ConsoleDock.svelte:1032,1111,1689`. | Add `parseNumberField(raw): number \| null` that returns null for blank input. On null, restore the old value and send nothing. Use it in all six inputs. | S |
| UI-8 | Medium | Clicking a song's BPM and then clicking away pins its tempo as an override. `SetlistView.svelte:140-154,754-775`. | Skip the commit when the text hasn't changed. Or start the draft from `bpm_override`, empty when there is none, with the detected tempo as placeholder. | S |
| UI-9 | Medium | Timeline undo/redo: holding the key down corrupts redo history, and a failed undo loses the step. `project.svelte.ts:1120-1148`, `App.svelte:167-180`. | Ignore undo/redo while one is in flight (a `historyBusy` flag, or UI-3's queue). Change the stacks only after the call succeeds. | S |
| UI-10 | Medium | Text being typed is overwritten when an unrelated update arrives: setlist name, tempo, manual BPM. `SetlistView.svelte:111-116`, `ConsoleDock.svelte:205-209,1420-1430`. | Track focus in `onfocus`/`onblur` and skip the sync while the field is being edited, as `TopTransportBar` does. | S |
| UI-11 | Medium | The transition picker keeps showing a choice the setlist refused, because its value is one-way. `SetlistView.svelte:265-267,815-830`. | After a failed edit, set `e.currentTarget.value = jointValue(j)`. Or bump a version counter and wrap the select in `{#key}`. | S |
| UI-12 | Medium | The joint actions row is tracked by index. After a reorder, Rename or Delete can hit a different transition. `SetlistView.svelte:251-273,851-882`. | Key the row by `transition.id` (or `from_uid`/`to_uid`). Close it when that joint is gone or its transition changes. | S |
| UI-13 | Medium | Keyboard users can't add library songs, reorder the setlist, or open nested folders. `SetlistView.svelte:675-691,970-991`, `LibraryTree.svelte:98,147,160-175`. | Enter on a library song adds it. Alt+↑/↓ on a setlist row moves it. In the tree, → and ← open and close folders, and the container gets `role="tree"`. | M |
| UI-14 | Low | Playing the set from the setlist screen wipes the transition editor's undo history. `setlist.svelte.ts:308-324`. | In `load()`, call `keepEditorHistory()` when `editingInTimeline` is true, as `show('set')` does. | S |
| UI-15 | Low | A live setlist edit replaces the timeline script but keeps the old undo stack, so undo restores a script from before the edit. `project.svelte.ts:1411-1413`, `App.svelte:264-274`. | Clear both stacks in `adoptSnapshot`, or push a barrier that undo can't cross. | S |
| UI-16 | Low | When two snapshots overlap, the slower peak fetch wins, so a new song's waveform can come up blank. `project.svelte.ts:1415-1467`. | Use a generation counter and keep a result only when it belongs to the newest fetch. Or merge peaks per track instead of replacing the map. | S |
| UI-17 | Low | The timeline's Export writes into the hidden app-data `workspace/` folder. The tutorial says "beside your .mix file". `main.rs:2005-2023`, `v2.rs:129-131,410-413`, `tutorials/areas/timeline.ts:127`. | For the workspace and set preview, export beside the setlist file, as the setlist export already does. Add Show in Finder and fix the tutorial text. Same root cause as MAINT-6 below. | S |
| UI-18 | Low | Pressing Escape in a library folder or crate rename probably still commits the rename, because blur calls `rename` unconditionally. Not reproduced: it depends on whether WebKit fires blur on removal. `LibraryTree.svelte:86-91,176-185,251-260`. | In `onblur`, return unless `libraryStore.editing` still names this row. | S |
| UI-19 | Low | In the timeline, Space can't press a focused button, and Ctrl/Cmd+E fires while you're typing. `App.svelte:181-195`. | Skip `BUTTON` targets in the Space branch, as the setlist branch does (`:72`). Move Ctrl/Cmd+E after the `inTextInput` check. | S |

## Audio engine, threading and real-time safety

Playback mostly works, but there are four ways a set can go wrong mid-performance:

- stems vanish after an edit;
- the app freezes on Export or on a cold analysis;
- playback stops while the UI still says "playing";
- frames are dropped on high-rate interfaces.

The common cause is heavy work done in the wrong place. It runs on the main thread, under the engine lock, or on the real-time producer thread.

- **One rule for commands.** Anything that can take more than a few milliseconds runs in `spawn_blocking`. It takes a snapshot under the lock and does the work after dropping the lock. `setlist_export` and `bounce_placements` already work this way.
- **Overlaps with other sections.** AUD-6 and PERF-1 are the same memory growth and share one fix. AUD-11's backend lock is the server half of UI-3.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| AUD-1 | High | Every live edit, and every finished stem split, wipes the playing engine's stems. The engine replaces its whole stem map with the service's map, which only has the stems decoded at Play. A muted stem (for example in a bass swap) comes back mid-song, and the song's next restart decodes four files on the producer thread. `renderer.rs:941-950`, `service.rs:250-253,397-400`. | Merge the service map into `stems_cache` instead of replacing it, and never drop stems that a live placement uses. Bump `live_stems` only when the stem set actually changed. | S |
| AUD-2 | High | Export (`render_bundle`) is a sync command. It renders the whole mix on the main thread while holding the engine lock, so the window freezes for the length of the render. `main.rs:2025-2061`. | Make it `async`. Take a `snapshot()` under the lock, drop the lock, and render in `spawn_blocking` with progress events and a cancel `AtomicBool`. Stream ranges through `render_mix_to_flac` too. | S |
| AUD-3 | High | Playback can stop with no explanation. A producer error is printed, the thread breaks, and the UI stays "playing" with a frozen playhead. A missing song file ends the set when its placement starts, even though `service.rs:24` says missing songs play silent. `player.rs:131-151,238-246`, `renderer.rs:822-834`. | Store the error on `PreviewTransport` and return it from `get_cursor`. Make `is_playing` false once the producer is finished and the ring is empty. Play a failed source as silence and mark it missing instead of erroring. | M |
| AUD-4 | High | Frames are silently dropped from the ring when one block resamples to more than 1024 device frames, which happens when the device rate is more than twice the mix rate. New v1 projects are 44.1 kHz, so a 96 kHz interface crackles. `player.rs:39-52,97,126,294-306`. | Check the free space against the resampler's maximum output (`output_frames_max()`). Make `RingFeeder::push` keep any remainder and assert that the whole block was written. Scale `RING_CAP` with the device rate. | S |
| AUD-5 | High | Compiling a script analyses any uncached track on the main thread, under the engine lock. On the other machine the cache is empty, so opening a project there can freeze the window for minutes. `service.rs:332-366`, `cache.rs:62-74`; callers `main.rs:463-508,1002-1093,1853-1866`. | Split compile into prepare and commit. Prepare runs outside the lock: analyse misses and cache the results in memory, keyed by fingerprint. Commit only reads the cache and uses a "still analysing" placeholder for a miss. | M |
| AUD-6 | High | Decoded audio is kept as `f64`, and the decoded-stems map is never trimmed: about 1 GB per song with stems, growing all session. `flac_io.rs:18-22`, `service.rs:48-49,210-221,383-386`, `renderer.rs:562-564`. | Store samples as `f32` (lossless for 24-bit) and convert per block. Keep sources and stems in one LRU with a byte budget, shared by the service and engine. Free both maps on stop. Shares a fix with PERF-1. | M |
| AUD-7 | Medium | The transport mutex is held while the old producer is joined and the new device is opened and pre-filled. This blocks `get_cursor`, which the UI polls every 33 ms on the main thread. `main.rs:1910-1957`, `player.rs:253-259`, `prefetch.rs:76-86`. | Take the old transport out, drop the lock, then drop it. Build the new one before locking to swap it in. Make the cursor lock-free (`ArcSwapOption` of atomics). Give `Prefetcher::take` a timeout. | S |
| AUD-8 | Medium | The producer thread blocks on file I/O and whole-file decodes when a prefetch misses, so audio drops out. `renderer.rs:478,793-848,1065`, `prefetch.rs:76-86`. | The producer never decodes. On a miss, ask the prefetcher for the source at top priority, play silence until it's ready, then join at the right source position. Use `try_take`. Remember "no stems" so stem-less tracks aren't fingerprinted on every activation. | M |
| AUD-9 | Medium | Output stream errors are only logged. A sample-rate change or an unplugged device stops playback silently. `player.rs:195,268-277`. | Record the error kind in an atomic and report it through `get_cursor`. On `StreamInvalidated` or `DeviceNotAvailable`, rebuild the stream at the new rate while keeping the engine and ring. Choose the sample format from `supported_output_configs()`. | M |
| AUD-10 | Medium | A panic in the GPU stack kills the stem-splitter thread, and the queue stalls until restart. `main.rs:126-231`, `mix-stems/src/engine.rs:228-233`. | Wrap each job in `catch_unwind`, as the analysers already are (`main.rs:100-102`), and recover the poisoned `loaded` mutex. Also wrap `separate_with_listener` so a panic falls back to CPU. | S |
| AUD-11 | Medium | A live setlist edit reads the playhead before a slow analysis, then checks and publishes against that stale position. Edits aren't serialised. `v2.rs:593-626`, `live.rs:23`. | Run `identify` first. Hold a per-setlist mutex from `Loaded::open` to `commit`, and read the playhead inside it. This is the backend half of UI-3. | S |
| AUD-12 | Medium | The async v2 commands run minutes of blocking work (export, analysis, compiles) directly on Tokio worker threads. `v2.rs:497-499,609-611,641-643,740-756,923-958,1047-1055`. | Wrap each body in `spawn_blocking`, storing `V2State` as `Arc`, or use `#[tauri::command(async)]` on sync functions. Add a cancel flag to export. | S |
| AUD-13 | Medium | Library import holds the index mutex for the whole folder walk, so `get_library` and every v2 command wait. `main.rs:241-251,1808-1810`, `library.rs:330-438`. | Walk and fingerprint without the lock, then lock once to merge. Serialise under the lock but write the file after releasing it. | M |
| AUD-14 | Medium | Pause, stop and underruns cut straight to zero, which clicks. `player.rs:168-179`. | Ramp a gain over about 5 ms in the callback, and stop popping from the ring only when the gain reaches 0. Fade the edges of an underrun. | S |
| AUD-15 | Medium | At a loop wrap the audio cuts hard, and when resampling up to 511 zero samples are inserted on every pass. `renderer.rs:888-896,1144`, `resampler.rs:127-138`. | Carry leftover input between resampler calls instead of zero-padding mid-stream. Render about 5 ms past the loop end and crossfade it into the wrap. Don't reset deck DSP state at the wrap. | M |
| AUD-16 | Medium | A poisoned mutex is never recovered, so one panic disables the app until restart. Startup `expect`s can abort. `main.rs:89-137,464,2094-2097`, `prefetch.rs:55`. | Use `parking_lot::Mutex`, or a `lock()` helper that recovers from poisoning. Add `catch_unwind` at command boundaries. Replace the startup `expect`s with a dialog and a temp-dir fallback. | S |
| AUD-17 | Low | IIR and feedback paths have no denormal or NaN guards, which can spike CPU on silence and lets a NaN reach the device. Likely, not profiled. `eq.rs:72-77`, `fx.rs:43-103`, `filter.rs:14-33`, `player.rs:45-46`. | Flush tiny state values to zero, or set FTZ/DAZ on the producer thread. Replace non-finite samples with 0 in `push_slice` and count them. | S |
| AUD-18 | Low | Several changes jump with no smoothing: a placement restarts on edit, the filter switches to bypass, a roll toggles, a send level changes. `renderer.rs:904-925,1440-1452`, `filter.rs:78-81`, `insert_fx.rs:281-315`, `graph.rs:519-536`. | Crossfade an old placement into its replacement for one block. Ramp `DjFilter`'s wet level to 0 before bypassing, as `SweepFilter` does. Smooth send levels and add short fades at roll boundaries. | M |
| AUD-19 | Low | Old prefetch threads keep decoding after every seek. `prefetch.rs:89-144`, `service.rs:228`. | Share one prefetcher per service, or check a cancel flag between FLAC frames. | S |
| AUD-20 | Low | Swallowed errors change what the user hears or hide failures: unreadable stems play the full mix, and persistence and thread-spawn failures are ignored. `renderer.rs:478-491`, `prefetch.rs:126`, `main.rs:82,126,224,303,504-507`, `library.rs:286-314`. | Return errors from `decode_track_stems` and mark the stem status Failed. Surface persistence errors in `LibrarySnapshot`. Propagate thread-spawn failures to setup. | S |

## Performance and memory

On a real 55-song set, two small fixes remove most of the cost of an edit:

- **Decode stems for warm tracks only (PERF-1).** Today, after the first Play, every edit decodes every placed song's stems while holding the engine lock. That is about a 7 s stall, and the decoded stems stay in memory: about 5.4 GB.
- **Put waveform peaks in `$state.raw` (PERF-2).** Today they cost about 98 MB of heap per song and about 2.5 s of main-thread time on open.

After those two, the next costs are the 3 MB analysis JSON re-parsed on every compile and a 6.5 MB tempo table sent with every snapshot.

- **How it was measured.** The reviewer ran standalone benchmarks in the scratchpad: Rust decode and DSP, Rubber Band, and the app's own Svelte runtime under Node. Treat the webview figures as relative; JavaScriptCore will differ from V8 in the numbers, not the shape.
- **Overlaps with the audio section.** PERF-7 is AUD-1, and PERF-5 is AUD-6. Fix each pair once.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| PERF-1 | Critical | After the first Play, every edit decodes the stems of every placed song and keeps them, under the engine lock. `service.rs:388-395`, `renderer.rs:591-615`. | Pass `compile_text` a copy of the mix filtered to warm tracks (those in `decoded_tracks`), as `refresh_stems` does. | S |
| PERF-2 | Critical | Waveform peaks live in a deep `$state` proxy, and the GPU upload reads every bucket through it. `project.svelte.ts:52,1459`, `TimelineCanvas.svelte:1550-1569`, `glWaveform.ts:249-287`. | Use `$state.raw` for `peaksByTrack`; the code already assigns a new object each time. Do the same for `snapshot` (`:51`) and `library` (`:76`). Better still, keep texels in a plain `Map` and a version counter in state. | S |
| PERF-3 | High | Every compile re-reads and re-parses each song's \~3 MB analysis JSON, most of which is peaks: about 4 ms per file, 205–230 ms per edit. `service.rs:331-364`, `cache.rs:43-73`. | Keep an in-memory `HashMap<fingerprint, Arc<TrackAsset>>` in `AnalysisCache`, and memoize `fingerprint_file` by path, length and mtime. Move peaks into a separate binary file that is loaded only for waveforms. This is also the cache AUD-5 needs. | M |
| PERF-4 | High | Every `ProjectSnapshot` serializes the tempo map's lookup table: about 6.5 MB per edit, 97% of the payload, and the UI never reads it. `tempo.rs:33-40,108-146`, `service.rs:19-30,411-417`, `main.rs:63-68`. | Mark `lut` `#[serde(skip)]` and rebuild it on deserialize from the segments, or send the UI a DTO without `tempo_map`. | S |
| PERF-5 | High | Decoded audio and stems are held as `f64`, eight songs per LRU, and the service pins a second copy. `flac_io.rs:148-200`, `renderer.rs:455-517,640`, `service.rs:48-49`. | Same fix as AUD-6: store `f32`, one shared budgeted cache. Also decode a song's stems only when its deck actually has a stem lane. | M |
| PERF-6 | Medium | Play decodes the 30 s window's songs and stems synchronously under the engine lock, and every Play starts from an empty cache. `service.rs:201-233`, `main.rs:1903-1907`. | Share one decoded-track cache between the service, the engines and the prefetcher. Decode outside the lock, and start the transport with only the song under the playhead. | M |
| PERF-7 | Medium | Every edit during playback discards the engine's decoded stems, which are then re-decoded on the producer thread. `service.rs:397-400`, `renderer.rs:793-812,943-951`. | Same as AUD-1: merge instead of replacing, and bump `live_stems` only when the map changed. | S |
| PERF-8 | Medium | Rubber Band R3 runs on every key-locked placement even at ratio 1.0 and pitch 1.0. Roughly half the placements in the test set don't need it. `renderer.rs:73-99`, `rubberband.rs:60-79`. | Add a `Passthrough` stretcher, chosen at activation when the placement's span plays at the song's native BPM with no pitch lane. | M |
| PERF-9 | Medium | Idle insert effects and FX buses run their full per-sample loops every block. `insert_fx.rs:221-488`, `fx.rs:43-385`, `graph.rs:479-561`. | Return early when the effect's mix is 0 and its target is 0, and clear its delay lines. For buses, skip `process_wet` once the input is silent and the tail has decayed. | S |
| PERF-10 | Medium | Timeline redraws and pointer moves rescan automations, the library and every placement, and the lanes effect tracks the whole library. `TimelineCanvas.svelte:599,746,979-984,1075-1076,1571-1604`, `trackLabel.ts:82-97`. | Build `$derived` indexes once per snapshot: automations by deck and kind, placements by deck, song colours, and library entries by path. Cull keyframes to the visible range, and read the library under `untrack`. | M |
| PERF-11 | Medium | Peaks travel as JSON objects, though the GPU only uses 4 bytes per bucket. `project.svelte.ts:1427-1456`, `service.rs:269-315`, `glWaveform.ts:33-40`. | Return the RGBA texels as raw bytes (`tauri::ipc::Response`). That is about 128 KB per song, 24 times smaller, and needs no parsing. Cache them in Rust by fingerprint. | M |
| PERF-12 | Low | Every library change, even one progress tick, broadcasts and re-sorts the whole library and fsyncs `index.json`. `main.rs:89-121,195-207`, `library.rs:307-315,504-557`. | Emit a small per-song progress event and patch the one entry. Send full snapshots only on structural changes. Debounce `persist` to about once a second. | M |
| PERF-13 | Low | Per-block bookkeeping in `next_block` is O(placements + automations). `renderer.rs:1013-1050,1306-1456`. | Precompute each placement's sample span, deck index and asset once per mix revision, sorted by start, and walk a cursor. Resolve automation targets at load. | M |
| PERF-14 | Low | Each setlist command reloads the transition store, grid overrides and library songs, and compiles the setlist two to four times. `v2.rs:304-327,423-434,613-631`, `set_songs.rs:45-56`. | Cache those in `V2State` with a generation counter. Return the tempo map from `compile_setlist` and reuse the `live_before` compile. | M |
| PERF-15 | Low | FLAC decoding uses claxon's per-sample iterator. `flac_io.rs:165-194`. | Decode with `reader.blocks()` and `read_next_or_eof`, extending whole channels per block. | S |

## Security and untrusted input

This is a local desktop app, so the realistic threat is a file someone else gives you: a shared setlist folder, a `.mix`, a `.trans`, or a FLAC. Four problems matter:

- **Symlinks (SEC-1, high).** One shared folder can overwrite any file you own, because saves follow planted symlinks.
- **Comment injection (SEC-3).** A newline in a name breaks out of a `#` comment in the generated script, and the app then crashes on every launch.
- **Unbounded inputs.** The DSL has no recursion or expansion limits, and the FLAC decoder trusts header sizes.
- **Release CI.** The workflow gives signing secrets to every build script.
- **Clean.** There is no `{@html}` or `innerHTML`, and no shell use. `npm audit` reports 0 vulnerabilities. The vendored `block` crate matches `PATCHED.md`. `cargo audit` isn't installed, so Rust advisories weren't checked.
- **How the claims were tested.** The reviewer reproduced SEC-1 to SEC-6 with the CLI against crafted files in the scratchpad, with `HOME` redirected so that no real data was touched. I checked SEC-1 and SEC-3 against the code.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| SEC-1 | High | Writes beside opened files follow planted symlinks. A shared folder containing `party.set.tmp -> ~/.zshrc` gets `.zshrc` overwritten on the first edit. The setlist name passes through `quote()` unescaped, so `$(…)` in it runs at the next shell start. This needs an archive that keeps symlinks. `v2.rs:289-293,771-809,858`, `flac_io.rs:273,311`, `metadata.rs:80`, `text.rs:226-228`. | Add one `write_replace(path, bytes)` helper that creates a unique temp file with `create_new(true)` (O\_EXCL), writes, fsyncs, and renames. Use it for every write beside user files: setlist, undo, CUE, tracklist, grid overrides, the transition store, and `write_atomic`. Reserve FLAC `.part` names the same way. Refuse `exports/` or `combined/` when they are symlinks. | M |
| SEC-2 | Medium | The DSL parser and compiler have no recursion limits. A 117-byte file (`template t() { apply t() }`) overflows the stack and aborts the app. `catch_unwind` can't catch that. `parser.rs:283,616-634,717-721`, `compiler.rs:533-538,900-925,991-1011,1267-1270`. | Track parse depth and fail above about 128. In the compiler, keep a stack of the templates being applied, and reject recursion or nesting deeper than about 16. Evaluate template arguments in the parent's scope so that `x = x` terminates. | S |
| SEC-3 | Medium | A newline in a setlist, transition or FLAC file name ends a `#` comment, and the rest is compiled as script. `open_path` records the setlist as last opened before compiling it, so a crashing script crashes every launch. CUE `clean` has the same gap. `compile.rs:144,451-454,523-528`, `v2.rs:445-457,792`. | Add `one_line()`, which turns control characters into spaces, and use it for every comment, label, CUE field and tracklist line. Make `quote()` escape `\n`. Write `last_setlist.txt` only after `build_view` succeeds, and skip the reopen at startup if the previous launch never finished it. | S |
| SEC-4 | Medium | Template expansion is exponential: a 1.1 KB file takes 6 s and 1.4 GB, and a 2 KB file never finishes, freezing the window. `compiler.rs:533-538,900-925`. | Give compiles a budget, for example about 1 M statements or 100 k keyframes, and fail when it runs out. Move `open_project` and `new_project` off the main thread (see AUD-5). | S |
| SEC-5 | Medium | A 34 KB FLAC of silence drove analysis to 2.36 GB. The decoder preallocates from the header's sample count, and folder import analyses four files at once. `flac_io.rs:161-195`, `analyzer.rs:27-45`, `main.rs:77-80`. | Cap the preallocation (say 4 h × 192 kHz) and abort decoding past it. Reject files whose decoded size exceeds about 50 times the file size. Later, analyse from the streaming reader in `f32` blocks. | S |
| SEC-6 | Medium | Importing a `.mix` can write `bpm = inf` into `song_grids.txt`, after which every setlist command fails, because one bad line fails the whole file. `import.rs:228-235`, `set_songs.rs:190-201`, `grids.rs:31-57,97-118`. | Validate BPM (finite, 40–300) and downbeat (finite, ≥ 0) on import and in `GridOverrides::set`. Have `GridOverrides::open` skip bad lines into a problems list, as `TransitionStore` does. | S |
| SEC-7 | Medium | Release CI grants `contents: write` to every step, pins actions by tag (and Rust by branch), and gives six Apple signing secrets to the whole `tauri build` step, including every npm and cargo build script. `release.yml:14-15,35-100`. | Set top-level `permissions: contents: read`, and grant write only to a separate publish job. Pin actions to commit SHAs with Dependabot. Build unsigned, then sign and notarize in a separate step that alone receives the secrets. | S |
| SEC-8 | Low | Numbers read from files are unbounded: sample rate, BPM, durations. A 400-digit literal becomes `inf`, and the resampler allocates `len × ratio`. `compiler.rs:72-83,651-656`, `lexer.rs:172`, `resampler.rs:157-171`. | Validate in `compile_script`: sample rate 8–192 kHz, initial BPM clamped like `target_bpm` (`:658`), all times finite and under about 24 h. Have the lexer reject non-finite numbers. | S |
| SEC-9 | Low | Album art loading follows symlinks, reads any size, decodes with the default 512 MiB limit, and the UI requests every song's art at once. `art.rs:89-107`, `v2.rs:900-918`, `SetlistView.svelte:45`. | Require a regular file of at most 20 MiB, guess the format, and set image limits (8192 px, 128 MiB). Limit art jobs with a two-permit semaphore. | S |
| SEC-10 | Low | There is no CSP, and every command is callable from the webview. Some commands write any path given to them (`new_project`, `setlist_new`). `tauri.conf.json`, `capabilities/default.json`, `main.rs:471-488`, `v2.rs:480-483`. | Add a strict CSP (`default-src 'self'`, `img-src 'self' data:`, `connect-src ipc: http://ipc.localhost`). Open save and open dialogs from Rust so commands that write never take a raw path from JS, or keep an allowlist of paths the dialogs returned. | S–M |
| SEC-11 | Low | The fingerprint hashes only the length and the first and last 64 KiB, but it serves as content identity for analysis, stems, art and transition media. Two files that differ only in the middle share cached data. `cache.rs:94-113`, `store.rs:203-221`. | Keep the partial hash as a quick lookup key, but verify a full-file BLAKE3 before reusing cached data. Or switch to the full hash and bump the cache version. | M |
| SEC-12 | Low | Some path joins rely on callers to validate: `entry_dir(hash)` feeds `remove_dir_all`, and `.trans` ids from parsed files feed `delete`. `mix-stems/src/cache.rs:51-53,109-133`, `store.rs:150-162,223-225`. | Require 64 hex characters in `entry_dir`, as `locate.rs:118` does. Validate ids in `Transition::parse` with the rule `write` already uses. | S |

## Tests and test infrastructure

The tests mostly check that code agrees with itself, not that it is right. That is why several confirmed bugs pass the whole suite:

- **CORE-3:** overlapping tempo ramps;
- **CORE-2:** a lossy editor save;
- **CORE-1/SEC-2:** recursion crashes.

The suite is also slow for one reason. One export test takes 293 s of `mix-tauri`'s run, because it renders audio in an unoptimised debug build. Making the DSP crates `opt-level = 3` in dev builds was measured to cut the workspace run from 328 s to 48 s. That makes everything else cheap enough to run on every push.

- **Safety check.** No test run wrote to `~/Library/Application Support/DjMixScripter` or `~/.cache/djmixscripter`; the reviewer compared modification times after each run. Three files there changed at 14:21. They point at `examples/Flow Bass.set`, which matches a launch of the release app at that minute, not a test.
- **The reviewer's 15-item test plan**, ordered by value per effort, is at the end of `docs/review/07-tests.md`. Items 1–7 are all small, and together they would have caught CORE-3, an IPC rename, and any change that touches the user's real folders.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| TEST-1 | High | One test (`a_setlist_exports_to_flac_with_a_cue_sheet_and_tracklist`) takes 293 s. It analyses three 128 s songs from an empty cache and renders about 5 minutes of 44.1→48 kHz audio in a debug build. `v2.rs:1424-1447`, `service.rs:360`. | Add `[profile.dev.package]` `opt-level = 3` for rubato, realfft, rustfft, stratum-dsp and the DSP crates (measured: 290 s to 24 s). Use 48 kHz fixtures of about 64 beats and a `seed_analysis` helper that writes a cached analysis tagged with `ANALYSIS_VERSION`. Keep a long export as `#[ignore]`. | S |
| TEST-2 | High | Nothing runs the tests on a push. macOS never runs the Rust tests, and the test job isn't sandboxed from `HOME`. `release.yml:3-8,54,66-74`. | Add the `ci.yml` from MAINT-1. Set `HOME` to a temp dir and fail if anything appears there. Use `cargo test --locked`. | S |
| TEST-3 | High | Tempo maths is only tested for self-consistency (round trips). A property probe confirmed CORE-3, where overlapping ramps make time jump or run backwards, and every existing test passes. `tempo.rs:61-88,284-456`. | Add `proptest` with an integral oracle: time equals the integral of 60/BPM over the segments. Also test monotonicity, round trips, and rejection of overlaps and gaps. Add a DSL-level property that tempo statements always give a monotonic map. | S |
| TEST-4 | High | No IPC contract tests. 64 commands, 3 events and every DTO are mirrored by hand between Rust and TypeScript. They all match today, but nothing checks it. `client.ts`, `main.rs:2114-2179`, `types.ts:196-224,371-394`. | A roughly 40-line Node test that reads `generate_handler!`, the command signatures and `emit`/`listen` names from the Rust sources and compares them with `client.ts`. Then add JSON fixtures that both sides deserialize. Later, generate the types with `tauri-specta`. | S–M |
| TEST-5 | High | There are no tests for the UI stores and components, and no runner that can run them. `setlistStore` has 564 lines and 20 IPC calls. `package.json:10`. | Add Vitest with `happy-dom` and Tauri's `mockIPC`. Start with `setlistStore`: view switching, undo-history restore, out-of-order responses, busy and error states. These tests would catch UI-2, UI-3, UI-5, UI-14 and UI-15. | M |
| TEST-6 | Medium | Editor round-trip tests avoid the hard cases. They clear stems, and use one tempo and one S-curve. `workspace.rs:593,663,735`, `transition.rs:474-494`. | Make the round trip table-driven: stems, a tempo cut, a linear curve, different BPM pairs, `fx` equal to the setlist's, comments, master BPM. This catches CORE-2, CORE-5, CORE-12 and CORE-14. | M |
| TEST-7 | Medium | Import isn't checked against what it imports. `import.rs:445-561`. | For each fixture and `examples/*.mix`, compile the v1 mix and the imported setlist and compare where and when each song plays. | M |
| TEST-8 | Medium | End-to-end render tests assert only "not silent" and "file exists". `end_to_end_mix.rs:132-195`. | Assert exact length, integrated LUFS within ±0.5, onset alignment, the pitch of each source at mixed rates, and CUE `INDEX` times. | S |
| TEST-9 | Medium | There is no golden audio, and the renderer's expected onsets come from the tempo map under test. `renderer.rs:1795-1828,1969-1983`. | Store golden fingerprints, not exact WAVs (ARM and x86 floats differ): length, RMS envelope, onsets, LUFS. Update them with `UPDATE_GOLDEN=1`. | M |
| TEST-10 | Medium | `main.rs` script edits can't be tested without Tauri state and the real cache dir, so none are. `main.rs:510-662,1196-1268,1488,1696`. | Extract each edit as `fn(text, …) -> Result<String>`, as `build_add_song_script` already is, and test the key present, the key absent, and no `set` block at all. Pairs with ARCH-4. | M |
| TEST-11 | Medium | User-folder safety rests on convention. The ignored stems benchmark writes `~/.cache/djmixscripter`, which on macOS switches the app to the legacy cache (MAINT-8). It also downloads 84 MB. `mix-stems/engine.rs:320-358`, `main.rs:2063-2075`. | Add a `DJMIX_CACHE_DIR` override, and panic in `default_cache_dir` under `#[cfg(test)]`. Run the benchmark on a temp root behind `DJMIX_GPU_TESTS=1`. | S |
| TEST-14 | Medium | There is no fuzzing or generator for the three text formats, and mutation alone doesn't find the known crashes. | Write grammar-aware `proptest` generators with properties: parse and compile never panics and finishes in N ms, and `.set` text round-trips. Add `cargo fuzz` targets later. These catch CORE-1, SEC-2 and SEC-4. | M |
| TEST-12 | Low | Temp dirs are named by PID and removed only on success, and leaked dirs were found on this machine. The same pattern appears in 18 places. | Use `tempfile::Builder::new().prefix("djmix-").tempdir()`, which is unique and removed on drop, even after a panic. | S |
| TEST-13 | Low | DSP effect tests are smoke tests with no assertions, and nothing checks reset or block-size behaviour. `insert_fx.rs:664-779`. | One table test over every effect: output is the same at any block size, `reset` restores the initial state, and output stays finite. | S–M |
| TEST-15 | Low | UI tests aren't type-checked, and they need Node 22.6 or later without saying so. `tsconfig.json:13`. | Add `tests/**/*.ts` to `include`, and add `engines` and an `.nvmrc` (shared with MAINT-2). | S |
| TEST-16 | Low | The analyser is tested on two synthetic signals, and its known octave errors aren't pinned. `flac_and_analysis.rs:40-190`. | Generate half- and double-time fixtures, a 174 BPM break, and a 6% drift. Mark the known failures `#[ignore = "known: octave error"]`. Later, add a small hand-annotated corpus. | M |

## Maintainability, build and cross-platform

The largest gap is that nothing checks the code automatically. The only workflow is the tag-triggered release, and it can't pass. Rust tests, clippy and fmt never run on macOS, even though most development happens there. Fix CI first: it makes every other fix in this doc safer.

The rest is drift left by the move to v2:

- dead v1 commands are still registered;
- rules and ranges are copied by hand between Rust and TypeScript;
- export paths now point into the hidden app-data folder;
- the docs describe the old app.
- **Tool runs.** svelte-check: 0 errors and 0 warnings. clippy: 68 warnings, all style lints. `cargo fmt --check`: drift in 51 of 64 files. Cargo.lock: 68 crates appear in more than one version.

| ID | Severity | Issue | How to fix | Effort |
| --- | --- | --- | --- | --- |
| MAINT-1 | High | The only CI workflow can't pass, and macOS is never tested. `release.yml` runs `cargo test --workspace` before `ui/dist` exists, which `tauri-codegen` needs. It pins Node 20, which can't run the `.ts` tests (they need Node 22.18 or later). It triggers only on tags, and none exist. `release.yml:3-8,21-31,54,66-74`. | Add `ci.yml` on push and pull request, with a matrix of `ubuntu-22.04` and `macos-latest`. Steps: `npm ci`, `check`, `test` and `build` in `ui/`, then `cargo fmt --check`, `cargo clippy -D warnings` (after MAINT-16), and `cargo test --workspace`. Use Node 22 in both workflows. | S |
| MAINT-2 | Medium | The README says Rust 1.85 or later, but the locked dependencies need 1.94. The Node minimum is also wrong, and nothing pins either toolchain. `README.md:16`. | Set `rust-version = "1.94"` in `[workspace.package]`. Add `rust-toolchain.toml`. Add `engines.node >= 22.18` and an `.nvmrc`. | S |
| MAINT-3 | Medium | Dead v1 project code is still registered: `new_project`, `open_last_project`, `set_echo_time`, and their client wrappers and store methods. `open_project` still writes `last_project.txt` every time a transition opens. Also: a discarded `compiled()` call in `render_bundle`, an unused `mix-types` dependency in `mix-cli`, and six public functions used only by tests. `main.rs:466,2050-2051`, `client.ts:56`. | Delete them and their registrations, along with `save_last_project`. Fix the `client.ts` comment and the initial status message. | S |
| MAINT-4 | Medium | Effect-setting ranges are written out three times: in the DSL compiler, the Tauri `KEYS` table, and `manipSpecs.ts`. `compiler.rs:101-200`. | Keep one `FX_SETTINGS` table in `mix-types` and loop over it in the compiler. Send it to the UI once, through a command or a generated `.ts` file. | M |
| MAINT-5 | Medium | Live-lock constants and `runAround` are copied by hand from Rust into TypeScript ("mirrors mix\_set::live"), along with `max_decks`. `live.rs:18-27`, `setlistMoves.ts:31-38`. | Have `build_view` compute each song's and joint's live zone, so the UI only reads it. Otherwise, send the constants in the view. | M |
| MAINT-6 | Medium | Helpers are duplicated: `default_cache_dir` exists twice (and a third variant in mix-stems), there are two file-name sanitisers, the "set a key in the `set` block" patch appears five times, and `clock()`/`bpm()` are byte-identical in two components. `main.rs:2063-2090`, `mix-cli/main.rs:170-196`, `mix-stems/engine.rs:328-329`. | Create one `paths` module (`cache_dir`, `data_dir`), one `safe_file_name`, and one `set_block::upsert` patch helper in `mix-dsl`. Move `clock`/`bpm` into `ui/src/lib/`. | M |
| MAINT-7 | Medium | There are three export pipelines. The two CUE writers differ: one writes `FLAC` and the other `WAVE`, and only one escapes quotes. The export checkbox promises `.json` and `.txt` tracklists that are never written. `metadata.rs:26-62`, `v2.rs:771-809`. | Make `mix_engine::metadata` the only CUE and tracklist writer, and add one `export_bundle` used by every export path. Write what the checkbox promises, or change its label. | M |
| MAINT-8 | Medium | User-authored library data (`index.json`, plus folders and crates in `organization.json`) lives in the cache directory. On macOS the app switches to `~/.cache/djmixscripter` whenever that folder exists, and the stems benchmark creates it. After one benchmark run the library appears empty. `main.rs:36,2063-2090`, `library.rs:249`. | Move both files to the data dir, copying them once from the old location. Change the legacy rule to "migrate once if the new dir is empty". Have the benchmark and tests take the directory as a parameter. | M |
| MAINT-9 | Medium | v1 output paths now land in the hidden app-data workspace: the timeline Export and Combine into file. `main.rs:1615,2005-2011`. | When a setlist is open, export to `<setlist folder>/exports/<name>`, as `setlist_export` does. Otherwise, use an audio folder. Show the same reveal button. This is UI-17. | S |
| MAINT-10 | Medium | The README, GUI\_DESIGN, BACKEND\_DESIGN, V2\_DESIGN and some in-app tutorial text describe removed or old behaviour. | Restructure the README around the three views. Mark the v1 design docs historical. Fix the export-path and JSON-tracklist claims. Ship one small example `.set`. | M |
| MAINT-11 | Low | "Show in Finder" appears on Linux, macOS tooltips say Ctrl, and the reveal is basic. | Add `lib/platform.ts` (`isMac`, `modKey`, `fileManagerName`) and use it in every tooltip and label. Use `tauri-plugin-opener` to reveal files. | S |
| MAINT-12 | Low | The Linux file dialog hides `.FLAC` files, because GTK filters are case-sensitive. The code path is confirmed; not run on Linux. | Pass both cases (`['flac','FLAC']`, and the same for `set`/`mix`) through one `dialogFilters` helper. | S |
| MAINT-13 | Medium | There is no `devUrl` and no Cargo profile, so every UI change needs a full release rebuild. `tauri.conf.json:6-9`, `vite.config.ts:7-11`, root `Cargo.toml`. | Add `devUrl` and `beforeDevCommand`, and document `tauri dev`. Add `[profile.dev.package."*"] opt-level = 3` so DSP dependencies run fast in debug builds. | S |
| MAINT-14 | Low | The version is set in three places, the Linux dependency list is partial, and the release artifact globs miss the macOS `.app`. | Drop `version` from `tauri.conf.json`. Complete the deb and rpm dependencies and set explicit targets. Fix the upload globs. | S |
| MAINT-15 | Low | Error messages lack context and follow no single style. | Add a `ctx("writing <path>")` helper and adopt the v2 message style everywhere. | M |
| MAINT-16 | Low | Format and lint drift: 779 rustfmt hunks across 51 files, 68 clippy warnings, and a stray `.DS_Store` that is not in `.gitignore`. | Add `rustfmt.toml` (`max_width = 120`), run `cargo fmt` once in its own commit, run `clippy --fix`, then enforce both in CI. Ignore `.DS_Store`. | S |
| MAINT-17 | Low | Dependency hygiene: some dependencies aren't in `[workspace.dependencies]`, there are 68 duplicate crate versions, and nothing checks licences or unused patches. | Move `cc`, `image` and `base64` into the workspace table. Add `cargo deny` to CI. Fail CI on "patch was not used". | S |

## Suggested order of work

The work splits into seven batches, each small enough for one branch. The safety net goes first, because it is cheap and makes every later batch safer. User-facing damage comes next, then structure. Several findings repeat across reviews; fix each once, as the cross-references below show.

| Batch | What it does | Findings | Effort |
| --- | --- | --- | --- |
| 0. Safety net | Make CI real and the test suite fast. A one-off `cargo fmt` commit, then fmt and clippy enforced. Pin the toolchains. Add a dev loop. | MAINT-1 = TEST-2, TEST-1, MAINT-16, MAINT-2 = TEST-15, MAINT-13, TEST-11, TEST-12 | About a day |
| 1. Don't lose work | Fix the first-run dead end and every path that loses or overwrites data. Move library data out of the cache dir. | UI-1, SEC-1, CORE-4, UI-5, UI-3 + AUD-11, UI-2, CORE-2, UI-4, SEC-3, SEC-6, MAINT-8 = ARCH-12, UI-6 | 3–4 days |
| 2. Don't crash or freeze | Add DSL limits, take heavy work off the main thread and out from under the engine lock, and recover from panics. | CORE-1 = SEC-2, SEC-4, CORE-13 = SEC-8, AUD-2, AUD-12, AUD-5 + PERF-3, AUD-13, AUD-16, AUD-10, SEC-5, PERF-1, PERF-2, PERF-4 | 3–4 days |
| 3. Reliable playback | Keep stems, surface errors, stop frame drops, bound memory, and remove clicks. | AUD-1 = PERF-7, AUD-3, AUD-4, AUD-6 = PERF-5, CORE-3, AUD-7, AUD-8, AUD-9, AUD-14, AUD-15, AUD-17, AUD-18, AUD-19, AUD-20 | About a week |
| 4. Lock it in with tests | Add the tests that would have caught batches 1–3, so they stay fixed. | TEST-3, TEST-4 = ARCH-7, TEST-5, TEST-6, TEST-7, TEST-8, TEST-14 | About a week |
| 5. UI polish | The remaining small UI fixes, which are mostly independent and suit a quick PR each. | UI-7 to UI-19, MAINT-9 = UI-17, MAINT-11, MAINT-12 | 2–3 days |
| 6. Structure | Give engine documents an identity, compile setlists once, move script edits into `mix-dsl`, and enforce workspace rules per edit. Then remove dead v1 code, deduplicate the tables, and split the god store and canvas. | ARCH-1 to ARCH-4, ARCH-5, ARCH-6, ARCH-9 to ARCH-11, ARCH-13, ARCH-14, ARCH-16, MAINT-3 = ARCH-15, MAINT-4 = ARCH-8, MAINT-5, MAINT-6, MAINT-7, TEST-10 | Several weeks, done incrementally |

- **Whatever is left** fits in alongside the batches above:
  - the remaining performance work: PERF-6 and PERF-8 to PERF-15, after batch 3;
  - Rust-core correctness: CORE-5 to CORE-12 and CORE-14 to CORE-16, which pair with the TEST-6 round-trip matrix;
  - small security hardening: SEC-7, SEC-9 to SEC-12;
  - docs and config: MAINT-10, MAINT-14, MAINT-15, MAINT-17;
  - test depth: TEST-9, TEST-13, TEST-16.
- **Effort figures** are rough, for one person who knows the code, and come from the reviewers' S, M and L estimates.

## Appendix: the eight review reports

Each reviewer's full report is beside this file in `docs/review/`. They contain what this doc leaves out: the reasoning behind each finding, reproduction steps and attack scenarios, code sketches for the fixes, and each finding's confidence (confirmed, likely or possible).

| File | Scope | Findings |
| --- | --- | --- |
| [01-architecture.md](01-architecture.md) | Crate boundaries, layering, state ownership, the IPC shape | 16 |
| [02-rust-core-correctness.md](02-rust-core-correctness.md) | DSL parser and compiler, tempo maps, the setlist and transition model, the CLI | 16 |
| [03-ui-correctness.md](03-ui-correctness.md) | Svelte stores and components, the IPC client, keyboard and focus handling | 19 |
| [04-audio-concurrency.md](04-audio-concurrency.md) | The engine, player, prefetcher, threads and locks, real-time safety | 20 |
| [05-performance.md](05-performance.md) | CPU, memory, IPC payload size and UI reactivity, with measured benchmarks | 15 |
| [06-security.md](06-security.md) | Untrusted files, path handling, DSL limits, the CI supply chain | 12 |
| [07-tests.md](07-tests.md) | Coverage, speed, isolation and CI, ending with a 15-step test plan | 16 |
| [08-maintainability-build.md](08-maintainability-build.md) | CI, toolchains, duplication, docs drift, cross-platform behaviour | 17 |

## Progress

| Batch | Fixed | Not yet |
| --- | --- | --- |
| 0. Safety net | MAINT-1 / TEST-2 (`ci.yml` on push and PR, Linux and macOS, sandboxed `HOME`, enforces `fmt --check` and `clippy -D warnings`; `release.yml` builds the UI first, Node 22, CMake), TEST-1 (DSP crates at `opt-level = 3` in dev; the export test pre-seeds its analysis: workspace tests 328 s → 23 s), MAINT-2 / TEST-15 (`rust-version`, `.nvmrc`, `engines`, `ui/tests/*.ts` type-checked via `tsconfig.json`), TEST-11 (one `default_cache_dir` with `DJMIX_CACHE_DIR`; the stems benchmark is opt-in and uses a temp cache), MAINT-13 (`devUrl` / `beforeDevCommand` in `tauri.conf.json`, `[profile.release]` LTO/strip, `tauri dev` documented in `README.md`), MAINT-16 (`rustfmt.toml`, workspace formatted, all clippy warnings fixed, `crates/mix-tauri/gen/schemas/` untracked and `.gitignore`d, `.DS_Store` ignored), TEST-12 (tests use `tempfile::Builder` temp dirs) | — |
| 1. Don't lose work | UI-1, SEC-1 (`mix_types::write_replace` and `create_dir_within` for every write beside user files; FLAC `.part` files reserved with O_EXCL), CORE-4, UI-5, UI-3 + AUD-11 (store queue; backend edit lock; playhead read after analysis), UI-2, CORE-2, UI-4, SEC-3 (`quote_str` escapes line breaks; `one_line` for comments, CUE and tracklists; last setlist remembered only once it opens), SEC-6, MAINT-8 (library index and folders/crates move to the data dir, copied once from the cache; macOS migrates legacy `~/.cache/djmixscripter` once when empty and never switches back), UI-6 | — |
| 2. Don't crash or freeze | CORE-1 = SEC-2, SEC-4, CORE-9 (parser nesting limit 64; template depth 16, self-application and a 2 M statement budget; arguments resolved where the template is applied; range checks on set and track numbers), CORE-13 = SEC-8, PERF-1 + AUD-1 = PERF-7 (stems published only when they change; live stems merged, not replaced), PERF-2 + UI-16 (`$state.raw`; stale peak loads dropped), PERF-4 (tempo maps sent as segments), SEC-5 + PERF-15 (FLAC decode length and expansion caps), AUD-16 (`mix_types::Relock` recovers poisoned locks everywhere in mix-tauri and the prefetcher; `catch_unwind` at every command boundary; startup falls back to a temp cache with a warning dialog), AUD-10 (stem jobs in `catch_unwind`; a panicking GPU split falls back to CPU; a poisoned model is dropped and reloaded), AUD-2 (`render_bundle` is async, renders a snapshot with progress events; `cancel_export` stops it and the setlist export, leaving no file; the bundle now also writes the .json/.txt tracklists its dialog promised), AUD-12 (async v2 commands run in `block_in_place`), AUD-13 (`ImportScan` walks and fingerprints outside the index lock; `LibraryIndex` serializes dirty index/org bytes under the lock and flushes outside it with generation ordering), PERF-3 (in-memory metadata cache checked against file size/time; `<hash>.peaks` stored as compact binary separate from `<hash>.json` and loaded lazily in `get_waveform_peaks`), AUD-5 (`open_project`, `new_project`, `open_last_project`, `update_script_text`, and `extract_stems_to_decks` run off the main thread and call `warm_analysis` outside the engine lock) | — |
| 3. Reliable playback | AUD-1 = PERF-7 (stems merged into live engine), CORE-3 (`TempoMap::from_segments` and DSL compiler reject overlapping/gapped/backwards tempo ramps; timeline edit refuses overlapping tempo points), AUD-3 + AUD-7 + AUD-9 (`TransportHandle` for lock-free cursor/pause/v2 playing checks; transport start/drop outside UI-polled locks; stream/producer errors reported in `PlaybackCursor.error`; `is_playing` false when finished & ring empty; silent missing-track fallback in live play; `StreamInvalidated`/`DeviceNotAvailable` rebuilds stream/feeder; `F32` and `I16` device output), AUD-4 (`RingFeeder::max_output_frames` + remainder loop drops 0 frames at >2x rates; dynamic `ring_cap`), AUD-6 = PERF-5 (`DecodedFlacF32` `f32` audio & stems in 1.5 GiB byte-budgeted LRU; cleared on stop; stems decoded only when a deck has `DeckStem` automation), AUD-8 + AUD-19 (`nonblocking_prefetch` never decodes on the producer thread, `no_stems` avoids repeated fingerprinting, cancellable FLAC decode/resampling on `Drop`/seek), AUD-14 (callback ~5 ms gain ramps on pause, stop, and underrun recovery), AUD-15 (`process_partial_into_buffer` for short final chunks; ~5 ms equal-power loop-wrap crossfade without resetting deck DSP), AUD-17 (`flush_denormal` in IIR/feedback/SVF/limiter paths; NaN sanitization & counter), AUD-18 (1-block equal-power replacement crossfade + `lufs_gain` smoother; `DjFilter` bypass wet ramp; smoothed sends; `BeatRepeatRoll` boundary fades), AUD-20 (`decode_track_stems` propagates cached-stem errors, `LibrarySnapshot.error` surfaces persistence failures, `open_last_project` and `LibraryWorker::start` propagate errors) | — |
| 4. Lock it in with tests | TEST-3 (`proptest` tempo integral oracle against Simpson's rule + round-trip + segment validation in `mix-types` & `mix-dsl`), TEST-4 = ARCH-7 (Node contract test verifying all `invoke`/`listen` signatures + shared JSON DTO fixtures checked by `svelte-check` and `mix-tauri` serde round-trips), TEST-5 (`vitest` + `happy-dom` + `mockIPC` suite for `setlistStore` view transitions, undo/redo history restore, serialized edit queue, error/busy states), TEST-6 (table-driven `mix-set` transition matrix across baseline, BPM changes, tempo cuts/ramps, master BPM/offset, stems), TEST-7 (`mix-set` import round-trip over `MIX`, `COMBINED`, `first.mix`, and `TechHouseSpotifyMix.mix`), TEST-8 (end-to-end mix + transition slice duration, CUE timestamps, Goertzel pitch accuracy across 44.1/48 kHz, grid alignment, LUFS normalization target), TEST-14 (DSL compiler recursion/nesting/fanout rejection + `proptest` grammar fuzzing in `mix-dsl` and `mix-set`) | — |
