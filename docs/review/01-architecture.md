# Architecture review: crate layering, module boundaries and state ownership

**Verdict.** The bottom of the stack is well layered. `mix-types`, `mix-dsp`, `mix-analysis` and `mix-stems` depend downward only, and v2 reuses the v1 compiler and renderer. That reuse got a working product out with one audio path. It was bought with string round trips: v2 compiles to v1 script text, the transition editor round-trips a "workspace" `.mix`, and the UI composes DSL fragments. On top sits a single global engine "document" that both v2 views share, identified by file path. Above the domain crates there is no application-service layer. Business rules and DSL text surgery have collected in `mix-tauri/src/main.rs`, the CLI, a 1,500-line `projectStore` and a 3,650-line `TimelineCanvas`. The riskiest changes today are anything that touches the shared engine, the DSL text format, or an effect parameter.

## Summary

| ID | Severity | Title | Location |
| :-- | :-- | :-- | :-- |
| ARCH-1 | high | One global engine "document", identified by file path; `publish` writes to whatever is loaded | `crates/mix-tauri/src/v2.rs:52-80,423-434,613-628`; `ui/src/stores/setlist.svelte.ts:84-150` |
| ARCH-2 | high | v2 compiles to v1 script *text*: structure and identity are lost, and every consumer re-parses | `crates/mix-set/src/compile.rs:101-109`; `crates/mix-tauri/src/v2.rs:325-328,775-779,667-673` |
| ARCH-3 | high | The transition editor is the full v1 editor on a lossy round trip; workspace rules are enforced only at save | `crates/mix-set/src/import.rs:244,343,360`; `crates/mix-set/src/workspace.rs:510-522`; `ui/src/stores/setlist.svelte.ts:553-564` |
| ARCH-4 | high | `main.rs` re-implements DSL text surgery 3–5 times, with diverging semantics | `crates/mix-tauri/src/main.rs:510-768,1043-1094,1196-1279,1538-1693` |
| ARCH-5 | medium | No application-service layer: the CLI and the app each re-implement paths, setlist loading and export | `crates/mix-cli/src/main.rs:170-197,329-345,463-496`; `crates/mix-tauri/src/main.rs:1989-2090`; `crates/mix-tauri/src/v2.rs:284-315,730-815` |
| ARCH-6 | medium | `mix-engine` is a grab bag that depends on the v2 domain (`mix-set`) | `crates/mix-engine/Cargo.toml`; `crates/mix-engine/src/lib.rs`; `crates/mix-engine/src/set_songs.rs` |
| ARCH-7 | medium | The IPC contract is duplicated by hand, and wire types double as persistence and internal types | `ui/src/ipc/types.ts`; `crates/mix-types/src/ir.rs:329`; `crates/mix-engine/src/library.rs:32-59,307-315`; `crates/mix-tauri/src/main.rs:343-433` |
| ARCH-8 | medium | The effect-parameter schema is defined in six places | `crates/mix-dsl/src/compiler.rs:101-214,940-990`; `crates/mix-tauri/src/main.rs:553-583`; `crates/mix-set/src/compile.rs:163-193`; `ui/src/lib/manipSpecs.ts` |
| ARCH-9 | medium | The UI orchestrates composite edits as N separately committed IPC calls | `ui/src/stores/project.svelte.ts:335-415,794-855,1048-1098` |
| ARCH-10 | medium | `projectStore` is a god store that other stores mutate directly, through an import-time hook | `ui/src/stores/project.svelte.ts:51-93,777`; `ui/src/stores/setlist.svelte.ts:99-100,466-475,553-564`; `ui/src/stores/library.svelte.ts:36-113` |
| ARCH-11 | medium | `TimelineCanvas.svelte` is a monolith that also formats DSL and re-implements tempo evaluation | `ui/src/components/TimelineCanvas.svelte:282-394,672-1463,1895-2870` |
| ARCH-12 | medium | User data (library index, folders, crates) lives in the OS cache directory | `crates/mix-tauri/src/main.rs:36,450-452`; `crates/mix-engine/src/library.rs:248-250`; `crates/mix-set/src/store.rs:12-24` |
| ARCH-13 | medium | Whether a file is a "rendered clip" is a filename convention shared across crates; fold-renders duplicates the import's save loop | `crates/mix-set/src/import.rs:97-103`; `crates/mix-tauri/src/main.rs:1609-1630`; `crates/mix-tauri/src/v2.rs:645-719` |
| ARCH-14 | medium | Library and stem worker orchestration lives in the Tauri binary, with ad hoc cache instances | `crates/mix-tauri/src/main.rs:23-313,781,834,1024,1586,1642` |
| ARCH-15 | low | Dead v1 surface: the GUI is v2-only, but the v1 project lifecycle is still exposed | `crates/mix-tauri/src/main.rs:450-544`; `ui/src/stores/project.svelte.ts:169-203,449-461` |
| ARCH-16 | low | Error types collapse across layers: `DslError` becomes "DSP initialization error", then a `String` | `crates/mix-engine/src/service.rs:113,318,369`; `crates/mix-types/src/error.rs` |

---

## ARCH-1: One global engine "document", identified by file path; `publish` writes to whatever is loaded

- **Severity**: high
- **Location**: `crates/mix-tauri/src/v2.rs:52-80` (`AppAccess for AppState`), `v2.rs:423-434` (`live_before`, `live_check`), `v2.rs:613-628` (`setlist_edit_impl`); `crates/mix-engine/src/service.rs:117-124`; `ui/src/stores/setlist.svelte.ts:84-150`; `ui/src/App.svelte:91-95,266-267`; `ui/src/stores/project.svelte.ts:1120-1133,1411-1413`

**What's wrong.** `EngineService` holds exactly one script (`script_path`, `script_text`, `compiled`). The v1 timeline, the transition editor's workspace and the Set view's generated mix all load into it in turn. Neither side has a notion of *which* document is loaded. Both infer it from path equality:

```rust
// v2.rs:424 — "is the setlist playing?"
let playing = app.playing().filter(|p| p.script == preview_path(v2, path))?;
```
```ts
// setlist.svelte.ts:140,144 — "what does the timeline show?"
return Boolean(editing && projectStore.snapshot?.script_path === editing.workspace);
return Boolean(this.previewPath && projectStore.snapshot?.script_path === this.previewPath);
```

`AppAccess::publish(&self, script: &str)` (v2.rs:72-79) takes no target. It calls `commit_script_text`, which writes to the engine's *current* `script_path` (service.rs:118-124) and broadcasts `project-updated`. The UI adopts that event unconditionally (App.svelte:266-267).

**Impact.**
- *Race (likely).* `setlist_edit_impl` captures `live` at v2.rs:617. It then runs `apply_edit`, which can analyse a newly added song for seconds (comment at v2.rs:618), and publishes at v2.rs:624. If the user presses Ctrl+2 in that window (App.svelte:93), `show('transition')` stops playback and opens `workspace/transition.mix` (setlist.svelte.ts:94-95). `publish` then writes the whole setlist mix *into the transition workspace file* and pushes it into the timeline. The unsaved transition edits are overwritten, and a later Save reads garbage back.
- *Set view desync (confirmed by reading).* In the Set view, v1 edits and Ctrl+Z (`projectStore.undo` → `update_script_text(prev, save=true)`, project.svelte.ts:1120-1133) bypass `check_live_edit` entirely. `adoptSnapshot` (project.svelte.ts:1411-1413) does not reset the v1 undo stack. After a live setlist edit is published, Ctrl+Z therefore restores the *pre-edit* mix into the playing engine while the `.set` file keeps the edit. The next `live_check` compares against a baseline the engine is no longer playing.
- The documented limitation "Edit is disabled while the set plays, because the editor loads its working mix into the same engine" (V2_DESIGN.md:607) has the same cause.

**Fix.**
1. Give the loaded document an identity. Add `doc: DocRef { kind: Timeline | TransitionWorkspace | SetPreview, path, generation: u64 }` to `ProjectSnapshot` (`crates/mix-engine/src/service.rs`). Bump `generation` on every load or commit.
2. Make publish a compare-and-swap. Change it to `publish(&self, expected: &DocRef, script: &str)`. Under the engine lock it fails with a typed "document changed" error if `kind`/`path` differ (v2.rs:46-49,72-79). Capture `expected` in `live_before`.
3. In the UI, key the views on `snapshot.doc.kind` instead of comparing paths (setlist.svelte.ts:138-150). Have `adoptSnapshot` ignore events for a different `doc`.
4. In `SetPreview` documents, route Ctrl+Z to "rebuild from setlist" or disable it. Either reset `undoStack` on adopt, or reject v1 edits server-side while `kind == SetPreview` and the set is live.
5. Later: hold one `EngineSession` per document, with an explicit `active` pointer. The transition editor can then run while the set plays (the V2_DESIGN.md:607 limitation).

- **Effort**: M
- **Confidence**: confirmed (structure, Set-view undo path); likely (the Ctrl+2 race, which needs timing)

---

## ARCH-2: v2 compiles to v1 script *text*: structure and identity are lost, and every consumer re-parses

- **Severity**: high
- **Location**: `crates/mix-set/src/compile.rs:101-109` (`CompiledSet { script: String, .. }`); re-parse sites: `crates/mix-tauri/src/v2.rs:325-328` (`build_view`), `v2.rs:775-779` (export writes a temp `.mix` and loads it), `v2.rs:667-673` (fold-renders imports its own generated text), `crates/mix-cli/src/main.rs:470-472`, `crates/mix-set/src/import.rs:155-156`, `crates/mix-set/src/workspace.rs:315-316,380-381`; `crates/mix-set/src/transition.rs:77-80,98-101`; `crates/mix-set/src/text.rs:313-323`; `crates/mix-engine/src/renderer.rs:1157-1164`

**What's wrong.** `compile_setlist` returns only `script: String` plus positions. Each consumer turns it back into structure:

```rust
// v2.rs:325-328 — on every SetlistView, just to get seconds
let ast = mix_dsl::parse_script(&c.script).ok()?;
Some(mix_dsl::compile_script(&ast, &HashMap::new()).ok()?.tempo_map)
```

The v2 domain model stores effects as v1 statement strings: `Lane.effects: Vec<String>`, `Clip.effects`, and `props: Vec<(String,String)>` in transition.rs:77-101. It moves them in time by token-span text replacement (`map_effect_times`, text.rs:318-323). Identity does not survive the trip either. Setlist `uid`s become generated track ids and script-order placement ids. The engine has to re-discover "the same placement" by content (`plays_the_same`: track id, start and cue within 1e-6, renderer.rs:1157-1164). The design doc records this as a workaround (V2_DESIGN.md:317,582-583).

**Impact.**
- Any change to v1 syntax, a formatter (`fmt_beats`) or the compiler's ordering can silently change v2 behaviour. Live continuity depends on float-equal content matching. It also depends on `track_id` stability: it is derived from file names (compile.rs:275-291), so inserting an earlier song with the same file stem renames the playing song's id. That last point is likely; I did not run it.
- Errors in generated text surface as line numbers in a script the user never saw (`SetError::from_dsl`, mix-set/src/lib.rs:52-62).
- Every `SetlistView` costs a full compile plus a re-parse and re-compile (performance reviewer's lane).
- Export has to write a temporary `.mix` to disk so `EngineService` can load it (v2.rs:775-779).

**Fix (incremental).**
1. Have `compile_setlist` compile once inside `mix-set` and return `CompiledSet { script, mix: CompiledMix, .. }`. Replace the four re-parse sites with `compiled.mix`.
2. Add `EngineService::load_text(text, base_dir, doc: DocRef)` so export and preview need no temp files. This fits with ARCH-1.
3. Carry a stable key through the IR. Add `TrackPlacement.key: Option<String>`, for example `"{uid}/song"` or `"{uid}/clip/{n}"`. Emit it from `write_script` as a `play` property (`key = "..."`) the compiler copies through. `plays_the_same` then matches by key first, and by content only for v1 scripts.
4. Longer term, replace `Vec<String>` effects with a typed `EffectStmt` (target, keyframes, curve) in `mix-types`. Give `mix-dsl` both a printer and a parser for it. Time shifts become arithmetic instead of text edits.

- **Effort**: L overall (steps 1–2 S/M, step 3 M, step 4 L)
- **Confidence**: confirmed

---

## ARCH-3: The transition editor is the full v1 editor on a lossy round trip; workspace rules are enforced only at save

- **Severity**: high
- **Location**: `crates/mix-set/src/workspace.rs:1-10,184-185,313-324,364,510-522`; `crates/mix-set/src/import.rs:193,244,259,343,360`; `ui/src/stores/setlist.svelte.ts:397-413,553-564`; `ui/src/components/ConsoleDock.svelte:1251-1258`; `crates/mix-tauri/src/main.rs:1029-1089`

**What's wrong.** The editor opens a two-song v1 `.mix` and offers every v1 operation. On Save it reads the file back through the v1 importer, which drops what the transition model cannot hold and lists it as notes:

- "loops and jumps inside the song are not kept" (import.rs:244), but `loop_song_region` is offered in the editor;
- "presets are not carried into transitions yet" (import.rs:343);
- "effect in the song's body not imported" (import.rs:360);
- "only pairs are kept" (import.rs:259).

The editor's core convention lives in three places: decks A and B hold the two songs, C and D hold clips. Those places are `mix-set` (workspace.rs:8,184-185,317,364), the UI's `shape` getter (setlist.svelte.ts:399-400), and the UI guard. Only one v1 operation is guarded, and only by a UI hook (setlist.svelte.ts:553-564). *Extract → A–D* (ConsoleDock.svelte:1256) is not guarded. It deletes the song's `play` and puts four non-library stem files on decks A–D (main.rs:1029-1089). `read_workspace` then refuses them: "is not a library song: decks A and B hold the transition's two songs" (workspace.rs:510-514).

**Impact.** A user can spend time building loops, presets or body effects in the transition editor. They only learn after Save that the work was dropped. Some edits make the transition unsaveable until undone. Each new v1 feature silently widens this gap, because nothing in the type system or the backend says which operations are valid in a workspace.

**Fix.**
1. Make the backend own an `EditPolicy` per document kind (see ARCH-1). For `TransitionWorkspace`: song decks are `["A","B"]` and clip decks `["C","D"]`; disallowed ops are loop, template, preset, body effect, and extract onto A/B. Check it in the v1 command layer before editing (one `fn check(op, &DocRef, &CompiledMix) -> Result<()>`). Return the policy in `ProjectSnapshot` so the UI disables controls instead of installing hooks.
2. Add a cheap `workspace_check` that runs `read_workspace` as a dry run after each commit in a workspace. Surface "will be dropped on save: …" live in `SetlistBar`, not after Save.
3. Retarget *Extract stems* in a workspace to clip decks C/D, or disable it there.
4. Delete `projectStore.bounceBlockedReason` once step 1 exists (see ARCH-10).

- **Effort**: M
- **Confidence**: confirmed (drop notes, single UI guard); likely (the exact failure path of Extract → A–D on save)

---

## ARCH-4: `main.rs` re-implements DSL text surgery 3–5 times, with diverging semantics

- **Severity**: high
- **Location**: `crates/mix-tauri/src/main.rs:510-544` (`set_echo_time`), `547-621` (`set_fx_default`), `623-661` (`patch_deck_count_in_text`), `671-768` (`build_add_song_script`), `1001-1094` (`extract_stems_to_decks`), `1196-1279` (`update_set_tempo`, `apply_edits`), `1538-1693` (`bounce_placements`), `932-972` (`unique_track_id`)

**What's wrong.** `mix-dsl::song_edit` already has a careful edit discipline: parse once, collect edits, apply together, and fail on overlap (song_edit.rs:9-10,1439-1454). The Tauri crate bypasses it with its own copies:

- **"Set a key in `set { }`" is implemented five times.** main.rs:517-543, 593-620, 623-661, 740-756 and 1209-1260 each do find-key, replace span or insert before `}`, or prepend a block.
- **Byte-edit application exists four times, with three behaviours.** `song_edit::apply_edits` errors on overlap. `main.rs::apply_edits` *silently skips* overlapping edits (main.rs:1270-1279), as does the inline loop at 758-766. The loop at 1086-1089 does no checks at all.
- **Track and play declarations are hand-formatted twice** (main.rs:717-722, 1061-1079), although `song_edit::NewSong`/`new_song_edits` exists (song_edit.rs:840-895). They already disagree: `extract_stems_to_decks` omits `hash`.
- **Song length has two formulas in the same file.** `add_song_to_deck` uses `round(max(dur_sec*bpm/60, 4))` from file start (main.rs:686). `prepare_new_song` uses `floor((sec - downbeat)*bpm/60)` from the downbeat (main.rs:850).
- **Track ids are generated three ways** (main.rs:932-972, which knows reserved words; song_edit.rs:1292-1297; mix-set compile.rs:275-291).
- **Persistence protocol is bypassed.** `update_set_tempo` writes the file *before* compiling (main.rs:1262-1265), while `commit_script_text` compiles first (service.rs:118-124).
- **`bounce_placements` is a 155-line pipeline inside a command.** It checks tempo steadiness, renders, trims the tail, names the file, analyses it, picks a deck, edits the script and does an optimistic concurrency check.

**Impact.** A DSL syntax change, or a fix to edit safety, has to be found and repeated in several places. Some edits fail loudly on conflict while others silently drop part of the change. The 44 v1 commands carry logic that has no tests outside Tauri (main.rs has 3 tests).

**Fix.**
1. Add to `mix-dsl/src/song_edit.rs`, or split out a `mix-dsl::edit` module:
   - `set_mix_setting(src, key, value_text) -> Result<String>`;
   - `remove_scripted_tempo(src)`;
   - `add_song(src, mix, &NewSong, deck, start: Option<f64>) -> Result<String>`;
   - `extract_stems(src, mix, placement, &[(StemKind, path)]) -> Result<String>`;
   - one `pub fn apply_edits` and one `pub fn free_track_id(taken, base)`.

   Delete the main.rs copies.
2. Move `bounce_placements`' render and trim logic to `mix-engine` as `bounce::plan_and_render(snapshot, ids, stem_cache) -> BounceResult { file, bpm, start, cue_in, duration, deck }`. The command then only locks, calls it, applies `replace_songs_with_track` and commits.
3. Make every text change go through `EngineService::commit_script_text`. Remove the direct `std::fs::write` at main.rs:1263.
4. Target shape: each v1 command is under ~10 lines (`edit_script(&state, |src, mix| song_edit::…)`). Split `main.rs` into `commands/{timeline,library,transport,export}.rs`.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-5: No application-service layer: the CLI and the app each re-implement paths, setlist loading and export

- **Severity**: medium
- **Location**: `crates/mix-cli/src/main.rs:170-197,329-345,463-496,498-525`; `crates/mix-tauri/src/main.rs:1989-2023,2063-2090`; `crates/mix-tauri/src/v2.rs:284-315,730-815`; `crates/mix-engine/src/metadata.rs:26-63`; `crates/mix-set/src/store.rs:12-24`

**What's wrong.** Both binaries orchestrate the domain crates themselves:
- `default_cache_dir()` is copied verbatim in mix-cli/main.rs:170-197 and mix-tauri/main.rs:2063-2090. The data dir is resolved separately in `mix-set` (store.rs:12-24) with a `DJMIX_DATA_DIR` override. The cache dir has no override.
- `read_setlist` (cli:329-332, v2.rs:284-287) and "open store + grids + library, then compile" (cli:334-345, v2.rs:296-315) are duplicated. So is "re-parse the generated script for its tempo map" (cli:470-472, v2.rs:325-328).
- There are three export-folder policies (main.rs:2005-2023, v2.rs:771, cli:498-525) and two file-name sanitisers (main.rs:1989-2003 keeps `:`; v2.rs:730-733 replaces it).
- There are two CUE writers in different formats. `metadata.rs:26-47` writes `FILE … FLAC`, a fixed title and no quote escaping. v2.rs:790-812 writes `FILE … WAVE` and replaces `"` with `'`. The tracklist text formats differ too.

**Impact.** Behaviour depends on the frontend: a CLI export and an app export of the same set produce different CUE files and folder layouts. Every v2 feature has to be wired twice, and the Tauri copy is the one without tests.

**Fix.** Create a `mix-app` crate, used by both `mix-cli` and `mix-tauri`:
- `AppPaths { cache_dir, data_dir }`, resolved once with env overrides for both;
- `SetlistService`: move the bodies of `v2.rs`'s `*_impl` functions. They already take `&V2State, &dyn AppAccess`, so this is mostly a move.
- `ExportService { render_set, render_timeline, write_cue }`: one CUE/tracklist writer, built on `metadata.rs`.

`v2.rs` then becomes thin `#[tauri::command]` adapters. The CLI `set` subcommands call the same service.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-6: `mix-engine` is a grab bag that depends on the v2 domain (`mix-set`)

- **Severity**: medium
- **Location**: `crates/mix-engine/Cargo.toml` (`mix-set`, `mix-dsl`, `image`, `base64`, `cpal`); `crates/mix-engine/src/lib.rs`; `crates/mix-engine/src/set_songs.rs:1-205`; `crates/mix-engine/src/art.rs:11-12`; `crates/mix-engine/src/library.rs:5-12`; `docs/BACKEND_DESIGN.md:15,25,44-46`

**What's wrong.** One crate holds:
- the real-time renderer and player (`renderer.rs`, `player.rs`, `prefetch.rs`, cpal);
- the document service (`EngineService` loads, compiles and saves scripts);
- the library index and its folders and crates (`library.rs`, `library_org.rs`);
- album art (`art.rs`, using `image` and `base64`);
- the track locator, metadata export, and the v1→v2 import bridge (`set_songs.rs`: `LibrarySongs: mix_set::SongSource`, `import_mix_file`).

Outside tests, `set_songs.rs` is the only user of the `mix-set` dependency (the renderer's use at renderer.rs:2492 is under `#[cfg(test)]`). The engine, which plays IR, thus depends on the setlist domain that sits *above* it. The design doc still shows `mix-engine → {mix-dsl, mix-dsp, mix-analysis, mix-types}` (BACKEND_DESIGN.md:44-46). It calls `mix-types` the home of "DTOs … IPC structs" (line 25), but the DTOs actually live in `mix-engine` and `mix-tauri`.

**Impact.** A change to the setlist model recompiles and re-tests the audio engine. Library or art logic cannot be tested or reused without pulling in cpal. A headless renderer, such as a future render worker, would carry `image` and `mix-set`. Contributors are misled by the stale layering doc.

**Fix.**
1. Create `mix-library`: `library.rs`, `library_org.rs`, `locate.rs`, `art.rs`. It depends on analysis, stems and types.
2. Move `import_mix_file` into `mix-set`, behind a `SongResolver` callback it already half has (`FindSong`). Put `impl SongSource for LibrarySongs` in `mix-app` (ARCH-5), or move the tiny `SongInfo`/`SongSource` into `mix-types`.
3. Drop `mix-set` from `mix-engine/Cargo.toml` (keep it as a dev-dependency for the parity test).
4. Update BACKEND_DESIGN.md §2 to the real graph.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-7: The IPC contract is duplicated by hand, and wire types double as persistence and internal types

- **Severity**: medium
- **Location**: `ui/src/ipc/types.ts:130-144,195-219,224-243`; `ui/src/ipc/client.ts`; `crates/mix-types/src/ir.rs:329`; `crates/mix-types/src/tempo.rs:24-38`; `crates/mix-engine/src/library.rs:32-59,307-315`; `crates/mix-engine/src/set_songs.rs:35-43`; `crates/mix-tauri/src/main.rs:343-433,1136-1142,1757-1771`

**What's wrong.**
- **No generation.** 64 commands and ~40 types are mirrored by hand. They have already drifted. `CompiledMix.tempo_map` is serialised, including its private S-curve lookup table (`lut: Vec<SamplePoint>`, tempo.rs:33-38), but it is absent from `types.ts:130-144`. The UI ships it on every snapshot and then re-implements tempo evaluation (TimelineCanvas.svelte:366-394) or calls `beat_to_seconds` over IPC.
- **One struct, three schemas.** `LibraryEntry` is the on-disk `index.json` schema (library.rs:307-315), the IPC type, and the CLI's input (`LibrarySongs::load`, set_songs.rs:35-43). Transient progress fields (`stem_progress`, `stem_stage`) are therefore persisted and patched up on load (library.rs:219-226).
- **Mixed conventions.** `PlacementMoveInput` is camelCase (main.rs:1136-1142). `AstPatchDto`, `RenderOptionsDto`, `SetlistEdit` and `OrganizeAction` are snake_case.
- **Manual mirrors.** `AstPatchDto` is a 90-line copy of `AstPatch` (main.rs:343-433). The TS side is a loose bag of optionals rather than a discriminated union (types.ts:195-219), so TS cannot check that `UpdateKeyframe` carries `origin` and `replacement`.
- **Stringly typed values.** `set_placement_pitch_mode` takes a `String` and treats anything unknown as `key_lock` (main.rs:1763-1767). Every command returns `Result<_, String>` (see ARCH-16).

**Impact.** Renaming a Rust field breaks the UI at runtime with no compile error, or breaks old `index.json` files. The UI cannot rely on types for half the payload.

**Fix.**
1. Derive TS bindings from Rust with `specta` + `tauri-specta` (which also generates typed command wrappers to replace `client.ts`) or `ts-rs`. Commit the output under `ui/src/ipc/bindings.ts`. Add a CI step that fails on a diff.
2. Add `crates/mix-tauri/src/dto.rs` (or a `mix-app::dto` module) with explicit wire types:
   - `ProjectSnapshotDto` without `tempo_map.lut`, plus a compact `tempo: Vec<TempoSegment>` the UI can evaluate;
   - `LibraryEntryDto` separate from the persisted `LibraryEntry`.
3. Derive `Deserialize` with `#[serde(tag = "kind")]` on `mix_dsl::AstPatch` and delete `AstPatchDto`.
4. Pick one casing (`#[serde(rename_all = "camelCase")]` on every DTO), and use enums for modes.

- **Effort**: M
- **Confidence**: confirmed. Overlaps with maintainability: codegen also removes the `client.ts` boilerplate.

---

## ARCH-8: The effect-parameter schema is defined in six places

- **Severity**: medium
- **Location**:
  - Rust struct: `crates/mix-types/src/ir.rs:241` (`FxDefaults`)
  - TS mirror: `ui/src/ipc/types.ts:95-128`
  - `set { }` keys and clamps: `crates/mix-dsl/src/compiler.rs:101-214`
  - insert-fx defaults by `(fx, param)`: `compiler.rs:940-990`
  - the app's key/range/suffix table: `crates/mix-tauri/src/main.rs:553-583`
  - v2 key→deck-parameter map: `crates/mix-set/src/compile.rs:163-193`
  - UI ranges, labels and `formatDsl`: `ui/src/lib/manipSpecs.ts:19,89-…,217-…`

**What's wrong.** Each effect setting's name, struct field (`echo_time`→`echo_beats`, `gate_rate`→`gate_rate_beats`), range, unit suffix and deck path (`echo.time`) is restated in every table. The ranges must agree by hand. For example `echo_feedback` 0–0.95 appears in compiler.rs:170-172, main.rs:555 and manipSpecs.ts:93.

**Impact.** Adding one effect parameter, or changing a range, is a seven-file change across Rust and TS. A missed table fails quietly. Examples: the UI slider allows a value the compiler clamps, `set_fx_default` rejects a key the compiler accepts, or a transition's `fx` key is not mapped to a deck parameter (compile.rs:192 returns `None`).

**Fix.** Create one registry, `mix-types::fx_params::PARAMS: &[FxParam { key, field, deck_path: (fx, param), min, max, unit, default }]`, with accessor functions on `FxDefaults`. Have `compiler.rs`, `set_fx_default` and `mix-set::fx_param` iterate it. Export it to the UI, either generated (ARCH-7) or through a `get_fx_params` command, so `manipSpecs.ts` keeps only labels and presentation.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-9: The UI orchestrates composite edits as N separately committed IPC calls

- **Severity**: medium
- **Location**: `ui/src/stores/project.svelte.ts:335-369` (`setClipStemMute`), `371-415` (`toggleClipStemSolo`), `794-855` (`combineSelectedPlacements`), `1048-1098` (`addEffectKeyframe` + `isolateStems`), `1153-1156` (`pushUndo`); `ui/src/lib/stemIsolation.ts`; `ui/src/lib/clipSplitSeam.ts`

**What's wrong.** One user action becomes a loop of backend commits. `toggleClipStemSolo` can issue 4 `DeleteStatements` and 6 `addEffectKeyframe`, which is 10 IPC calls. Each one re-parses, re-compiles, re-resolves tracks, writes the `.mix` to disk and bumps `live_mix`. `combineSelectedPlacements` calls `combine_split_placements` in a loop and re-finds placements by start beat within 0.02 between calls. `pushUndo(prev)` runs only after the loop succeeds. Edit policy, such as stem isolation, lives only in TS.

**Impact.**
- If call 5 of 10 fails, the file on disk is half-edited and the undo stack has no entry for it. Ctrl+Z jumps past the partial edit to the previous one.
- The playing engine hears the intermediate states.
- The CLI and backend tests cannot reproduce the "stem isolation" behaviour.

**Fix.**
1. Add `edit_batch(ops: Vec<EditOp>) -> ProjectSnapshot` in the backend. `EditOp` is an enum of the existing `song_edit` operations (delete statements, add keyframe, combine, …). It applies them to text in memory, then compiles and commits once.
2. Move policies server-side: `song_edit::set_stem_mute(src, mix, placement, stem, mute)`, `solo_stem(...)`, `combine_split_chains(src, mix, ids)`, and `isolate_stems(before, after)`, ported from `lib/stemIsolation.ts`.
3. The UI then makes one call per user action and pushes undo once.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-10: `projectStore` is a god store that other stores mutate directly, through an import-time hook

- **Severity**: medium
- **Location**: `ui/src/stores/project.svelte.ts:51-93,777,857-860`; `ui/src/stores/setlist.svelte.ts:99-100,231,321,338,453,466-469,475,553-564`; `ui/src/stores/library.svelte.ts:36,58,75,87,96,105-106,113`; `ui/src/stores/ui.svelte.ts:91`

**What's wrong.** `projectStore` (1,500 lines) owns:
- the document snapshot and the peaks cache;
- transport and 33 ms cursor polling;
- loop and in/out points, render options, selection and clipboard;
- the **library snapshot**, although `libraryStore` exists;
- status text, undo stacks and export flags.

Other stores write its fields directly:
- `setlistStore` writes `undoStack`/`redoStack` (setlist.svelte.ts:99-100), `loopRange`, `inBeat`/`outBeat` (466-469) and `statusMessage`;
- `libraryStore` reads and writes `projectStore.library`;
- `setlist.svelte.ts` installs `projectStore.bounceBlockedReason` as a module side effect (553-564). If that module is not imported, the guard is silently absent.

There are three undo systems: v1 full-text stacks in the UI, the transition-editor stash in `setlistStore.editorHistory`, and the v2 history in Rust (`V2State.session`, v2.rs:89-95). Transition saves, deletes and default changes are in none of them.

**Impact.** No store has a contract. Any refactor of `projectStore` fields breaks other stores silently, as plain property writes. Behaviour depends on module load order. Undo means different things in different views (see also ARCH-1).

**Fix.**
1. Split `projectStore` into:
   - `documentStore` (snapshot, `doc` kind from ARCH-1, edits, undo with `exportHistory()`/`importHistory()`);
   - `transportStore` (play, pause, cursor, loop, in/out);
   - `selectionStore` (selection, clipboard).

   Move `library` into `libraryStore`.
2. Replace direct writes with methods (`transport.setLoop(start, end)`, `document.restoreHistory(h)`).
3. Remove the `bounceBlockedReason` hook in favour of the backend `EditPolicy` (ARCH-3).
4. Decide on one undo owner. The simplest consistent choice is server-side for both v1 and v2: `EngineService` keeps the text history per `DocRef`.

- **Effort**: M (can be done store by store)
- **Confidence**: confirmed

---

## ARCH-11: `TimelineCanvas.svelte` is a monolith that also formats DSL and re-implements tempo evaluation

- **Severity**: medium
- **Location**: `ui/src/components/TimelineCanvas.svelte`. The script runs to line 3221, with 47 functions, 10 `$effect`s and 226 `projectStore.` references. Key regions:
  - `fmtBeats` 282-286
  - `evalMixBpmAtBeat` 366-394
  - `drawLanesCanvas` 672-1250 (~580 lines)
  - `drawOverlayCanvas` 1251-1463
  - `handleLanesPointerDown` 1895-2375 (~480 lines)
  - `handleLanesPointerMove` 2392-2677
  - `handleLanesPointerUp` 2678-2869
  - DSL `replacement` strings 1969, 2821, 2846, and in `ConsoleDock.svelte:407`

**What's wrong.** Rendering, hit-testing, a gesture state machine spread across three ~300–480-line handlers, tutorial hit regions, library drag-and-drop, and two domain concerns all share one file. The two domain concerns are:
- formatting v1 DSL fragments for `AstPatch` (`` `${valStr} at ${fmtBeats(...)}` ``, which duplicates `song_edit::fmt_signed_beats`);
- computing the master tempo curve from automation keyframes, instead of using the compiler's tempo map.

`ConsoleDock` (2,731 lines) and `SetlistView` (2,066) are large mostly from markup and CSS (their scripts are 426 and 411 lines), so they matter less.

**Impact.** Changing one gesture risks the others, and no gesture is unit-testable. Pure helpers in `ui/src/lib` have tests (`ui/tests/lib.test.ts`), but the canvas logic does not. A DSL syntax change can break the UI with no compile error. The drawn tempo line can disagree with what plays if the compiler's AutoCrossfade rules change (compiler.rs:354-380).

**Fix.**
1. Extract `lib/timeline/geometry.ts` (`beatToX`, `placementAt`, `keyframeHitAt`, `distToCurve`). It is pure and testable.
2. Extract `lib/timeline/gestures.ts`: a typed state machine (`Idle | DragClip | Trim | BoxSelect | KeyframeDrag | ClearRange | CycleDrag | PendingEffect`) whose `down`/`move`/`up` functions return intents. The component applies the intents.
3. Move the draw passes into `lib/timeline/draw/{lanes,overlay,header}.ts`, each taking a plain view-model.
4. Remove DSL from the UI. Change `UpdateKeyframe`, `ExtendFromPoint` and `InsertRampPoint` to take `{ value: number, beat: number, unit }` and let Rust format. Evaluate tempo from the `TempoSegment`s exposed in ARCH-7.
5. Later, split `ConsoleDock` by panel (Inspector, Library, Tempo/FX).

- **Effort**: L (incremental, one extraction per PR)
- **Confidence**: confirmed

---

## ARCH-12: User data (library index, folders, crates) lives in the OS cache directory

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:36` (`cache_dir/library/index.json`), `450-452` (`last_project.txt` in cache); `crates/mix-engine/src/library.rs:248-250` (`organization.json` beside the index); `crates/mix-set/src/store.rs:12-24` (data dir); `crates/mix-tauri/src/v2.rs:117-119` (`last_setlist.txt` in data); `crates/mix-engine/src/set_songs.rs:84-96`

**What's wrong.** User-curated state sits under `~/Library/Caches/com.djmixscripter.studio` or `~/.cache/djmixscripter`: the library index, folders and crates. Saved transitions and song grids are in `Application Support` or `~/.local/share`. Setlists resolve songs by fingerprint through that index and the analysis-cache JSONs (set_songs.rs:84-96; v2.rs:274-282).

**Impact.** OS cache cleaners, `rm -rf ~/.cache`, or a backup policy that skips caches will delete the user's folders and crates. Every setlist then shows "not in the library" until the music is re-imported. The two "last opened" files live in different roots.

**Fix.** Use `AppPaths` (ARCH-5). Keep `index.json`, `organization.json` and the last-opened files in `data_dir/library/`. Keep `cache_dir` for regenerable artefacts only: analysis JSON, peaks, stems, art thumbnails. On startup, move the files across if they exist only in the cache. This is a one-time migration in `LibraryWorker::new` (main.rs:33-46).

- **Effort**: S
- **Confidence**: confirmed

---

## ARCH-13: Whether a file is a "rendered clip" is a filename convention shared across crates; fold-renders duplicates the import's save loop

- **Severity**: medium
- **Location**: `crates/mix-set/src/import.rs:97-103`; `crates/mix-tauri/src/main.rs:1609-1630`; `crates/mix-tauri/src/v2.rs:645-719,688-707,972-975`; `crates/mix-engine/src/set_songs.rs:158-188`

**What's wrong.** `mix-set::is_rendered` decides whether a track is a clip or a song of the set from its path:

```rust
p.parent()...== "combined" && file_name.starts_with("combined_")
```

That path is produced by `bounce_placements` in the Tauri binary (`out_dir = script_dir.join("combined")`, `base = format!("combined_{…}")`). Neither side references the other. Separately, `setlist_fold_renders_impl` repeats the "keep_media for clips → find_same or save → set joint" loop that `import_mix_file` already has (v2.rs:688-707 vs set_songs.rs:158-188). It also does so by compiling the setlist to text and importing that text back (ARCH-2).

**Impact.** Renaming the folder or prefix in one place silently turns rendered clips into setlist songs, which splits a transition. A user's own file at `…/combined/combined_x.flac` is misclassified. Fixes to transition saving have to be made in two places.

**Fix.** Record provenance explicitly. Write `rendered = true` (or `source = "bounce"`) into the bounced track's declaration, which `replace_songs_with_track` already writes. Store it in the analysis cache entry or the library entry, and test that flag in `is_rendered`. Keep the path rule only as a fallback for old files. Extract `save_imported_transitions(store, imported, library) -> (saved, reused, notes)` in `mix-set` and call it from both sites.

- **Effort**: S
- **Confidence**: confirmed

---

## ARCH-14: Library and stem worker orchestration lives in the Tauri binary, with ad hoc cache instances

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:23-313` (`LibraryWorker`), `781,834,1642` (`AnalysisCache::new(default_cache_dir())`), `1024,1586` (`StemCache::new(default_cache_dir())`); `crates/mix-tauri/src/v2.rs:465,503`

**What's wrong.** The analysis thread pool, the stem-splitting worker, the progress mapping (`StemSplitProgress` → UI fractions and labels, main.rs:157-196), and the engine stem refresh are all written against `tauri::AppHandle`, inside `main.rs`. Commands also build fresh cache objects on each call, under different labels (`"tmp"`, `"library"`, `"song"`), instead of using the engine's or the worker's.

**Impact.** None of this can be reused by the CLI (there is no `djmix library` command) or tested without Tauri. Cache configuration, such as the directory or a future size limit, has to be changed at every construction site. Lock ordering between `index` and `engine` is decided ad hoc in the binary (concurrency reviewer's lane).

**Fix.** Move `LibraryWorker` to `mix-library` (ARCH-6) as `LibraryService::start(paths, sink: Arc<dyn LibraryEvents>)`, with `trait LibraryEvents { fn library_updated(&self, &LibrarySnapshot); fn stems_ready(&self, path) }`. Tauri implements the trait to emit events and call `engine.refresh_stems()`. Hold one `Arc<AnalysisCache>` and one `StemCache` in an `AppContext` that commands borrow.

- **Effort**: M
- **Confidence**: confirmed

---

## ARCH-15: Dead v1 surface: the GUI is v2-only, but the v1 project lifecycle is still exposed

- **Severity**: low
- **Location**: `crates/mix-tauri/src/main.rs:450-544,2135-2140`; `ui/src/stores/project.svelte.ts:169-203,449-461`; `docs/V2_DESIGN.md:435`

**What's wrong.** No component calls `projectStore.newProject`, `openLastProject` or `setEchoTime`. As a result, `new_project`, `open_last_project`, `set_echo_time` (which duplicates `set_fx_default("echo_time")`) and the `last_project.txt` persistence are unreachable. The v1 "project" now exists only as the engine's scratch document for the transition workspace and the set preview. Yet it still has user-project semantics: save on every edit, "last project", relative-path rewriting. V2_DESIGN.md:435 still says "v1 `.mix` files keep opening in the v1 editor", and the GUI offers no way to do that.

**Impact.** 44 v1 commands must be kept compiling and consistent, and some are unreachable. The docs and the product disagree on whether v1 editing is supported.

**Fix.** Delete the dead commands and store methods. Decide explicitly whether standalone `.mix` editing is a feature. If it is, add a `DocKind::Timeline` entry point (ARCH-1). If not, say so in V2_DESIGN §8.

- **Effort**: S
- **Confidence**: confirmed

---

## ARCH-16: Error types collapse across layers: `DslError` becomes "DSP initialization error", then a `String`

- **Severity**: low
- **Location**: `crates/mix-engine/src/service.rs:113,318,369`; `crates/mix-types/src/error.rs`; `crates/mix-dsl/src/error.rs`; every `#[tauri::command]` (`Result<_, String>`)

**What's wrong.** Script parse and compile errors, which carry byte spans, are wrapped as `MixError::DspInit(e.to_string())`. A typo in a script therefore reaches the user as "DSP initialization error: parse error at bytes 10..20: …". At IPC every error is a `String`. The UI cannot tell a stale document (bounce's "The mix changed while…", main.rs:1684-1688) from a validation error or an I/O failure, and it cannot highlight a span.

**Impact.** The UI cannot do targeted recovery: retry, highlight, or offer to rebuild. The error kind is lost at the engine boundary.

**Fix.** Add `MixError::Script(DslError)` and map it as such in `EngineService`. Add an IPC error enum, `IpcError { kind: Script{span} | Conflict | NotFound | Io | Invalid, message }`, generated to TS with ARCH-7, and return it from commands.

- **Effort**: S
- **Confidence**: confirmed

---

## Strengths to keep

- **The bottom layers are clean.** `mix-types` depends only on `serde`/`thiserror`, and `mix-dsp` → `mix-analysis` → `mix-stems` point strictly downward. Keep that rule when splitting `mix-engine`.
- **v2 has a test seam.** The `AppAccess` trait and the `*_impl(&V2State, &dyn AppAccess)` functions (v2.rs:37-50,476-1159) are tested with a fake library. That is exactly the shape a `mix-app` service needs, so moving it is cheap.
- **`song_edit`'s discipline**: parse once, collect byte edits, apply together, error on overlap (song_edit.rs:9-10,1439-1454). Make it the *only* way text is edited.
- **The live-edit rules are pure and isolated**: `mix_set::check_live_edit` in `live.rs`, plus a documented parity test against v1 rendering (V2_DESIGN.md:518-522).
- **UI components never call `backendIpc` directly.** All IPC goes through stores, and pure logic is pulled into `ui/src/lib` with node tests. That makes the store split in ARCH-10 tractable.

## Suggested target structure

**End state**

```
mix-types     IR, TempoMap, FxParam registry, stable PlacementKey, typed EffectStmt (later)
mix-dsp       DSP nodes                             -> types
mix-analysis  FLAC IO, analysis, caches             -> types, dsp
mix-stems     HTDemucs                              -> types, analysis
mix-dsl       syntax (lexer/parser/ast/compiler/patcher) + edit (song_edit, settings,
              add_song, extract_stems, one apply_edits, one id generator)   -> types
mix-set       v2 domain, pure + its stores; compile_setlist returns CompiledMix + script;
              import incl. save_imported_transitions                         -> types, dsl
mix-engine    renderer, player, prefetch, EngineService (docs with DocRef,
              generation, CAS publish, per-doc history)                      -> types, dsp, analysis, stems, dsl
mix-library   LibraryIndex, org, locator, art, LibraryService(+EventSink)    -> types, analysis, stems
mix-app       AppPaths, AppContext (shared caches), SetlistService, TimelineService
              (batch edits, bounce, EditPolicy), ExportService (one CUE writer), DTOs
                                                                             -> everything above
mix-cli       clap over mix-app
mix-tauri     commands/{setlist,timeline,library,transport,export}.rs: thin adapters;
              specta-generated bindings; Tauri EventSink
ui            ipc/bindings.ts (generated); stores: document, transport, selection,
              library, setlist (explicit methods, no cross-store field writes);
              TimelineCanvas = view over lib/timeline/{geometry,gestures,draw}
```

**Order of steps.** Each step stands alone and ships behind no flag.

1. **Quick wins (S).**
   - Delete the dead v1 commands (ARCH-15).
   - Move the library index into the data dir, with a migration (ARCH-12).
   - Add one `AppPaths` shared by the CLI and the app (ARCH-5, first part).
   - Derive `Deserialize` on `AstPatch` and drop `AstPatchDto`.
   - Add `MixError::Script` (ARCH-16).
2. **Consolidate DSL text surgery into `mix-dsl::edit` (M, ARCH-4).** This lowers the risk of every later step.
3. **Document identity and CAS publish (M, ARCH-1).** Add `DocRef` to `ProjectSnapshot`, make the UI view logic key on `doc.kind`, and fix Set-view undo.
4. **Backend `EditPolicy` and workspace dry-run (M, ARCH-3).** Remove the `bounceBlockedReason` hook.
5. **Backend batch edits and server-side stem isolation and combine (M, ARCH-9).**
6. **Create `mix-app`.** Move the `v2.rs` `_impl` bodies and `LibraryWorker` into it, and point the CLI at it (M, ARCH-5, ARCH-13, ARCH-14). Then split `mix-library` out of `mix-engine` and drop the `mix-set` dependency (M, ARCH-6).
7. **Generated IPC bindings and separate DTOs (M, ARCH-7).** Then the FxParam registry (M, ARCH-8), exported through the same bindings.
8. **Structured `compile_setlist` output and stable placement keys (M→L, ARCH-2).** Typed effects come last.
9. **Ongoing: split the UI stores, then the canvas (ARCH-10, ARCH-11).** Do one extraction per PR, starting with geometry and gestures. Do it after step 7 so the extracted modules use generated types.
