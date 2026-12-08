# Review 08: Maintainability, Build and Cross-Platform

**Verdict.** The code base compiles cleanly. `cargo clippy` reports only style warnings and `svelte-check` reports 0 errors and 0 warnings. The vendored `block` patch is well documented. The weak spots surround the code rather than sit in it. The only CI workflow cannot pass as written. The documented toolchain minimums are wrong. The v1 `.mix` "project" paths are still wired up after the v2 split, and some of them now write files into the hidden app-data folder. Rules such as effect ranges, live-lock margins and deck limits are copied by hand between Rust and TypeScript, and the copies will drift. The most important fixes are to make CI real on both operating systems and to move user-authored library data out of the cache directory.

Commands run:
- `cargo clippy --workspace --all-targets`: 68 warnings, all style lints, with no rustc or dead-code warnings.
- `npx svelte-check`: 128 files, 0 errors, 0 warnings.
- `cargo fmt --all --check`: diffs in 51 of 64 files.
- `cargo metadata`: 781 packages, 68 of them in more than one version.

## Summary

| ID | Severity | Title | Location |
| :--- | :--- | :--- | :--- |
| MAINT-1 | high | The only CI workflow cannot pass, and macOS is never tested | `.github/workflows/release.yml:3-8, 21-31, 52-75` |
| MAINT-2 | medium | Documented Rust and Node minimums are wrong, and nothing pins them | `README.md:16`, `Cargo.toml`, `ui/package.json` |
| MAINT-3 | medium | Dead v1 project code is still registered, and some of it still runs | `crates/mix-tauri/src/main.rs:450-544`, `ui/src/stores/project.svelte.ts:169-203`, … |
| MAINT-4 | medium | Effect-setting ranges are defined in three places | `mix-dsl/src/compiler.rs:101-200`, `mix-tauri/src/main.rs:553-583`, `ui/src/lib/manipSpecs.ts:90-170` |
| MAINT-5 | medium | Rust rules mirrored by hand in TypeScript, and shared magic numbers | `mix-set/src/live.rs:18-27` ↔ `ui/src/lib/setlistMoves.ts:31-38`, … |
| MAINT-6 | medium | Duplicated helpers (cache dir, file-name sanitiser, set-block patch, clock/BPM formatters) | `mix-tauri/src/main.rs:2063` ↔ `mix-cli/src/main.rs:170`, … |
| MAINT-7 | medium | Three export pipelines with diverging CUE and tracklist output | `mix-engine/src/metadata.rs:26-47`, `mix-tauri/src/v2.rs:790-811`, `mix-tauri/src/main.rs:2026-2061` |
| MAINT-8 | medium | User-authored library data lives in the cache dir, and the macOS "legacy" cache switch can hide it | `mix-tauri/src/main.rs:36, 2063-2090`, `mix-stems/src/engine.rs:328-329` |
| MAINT-9 | medium | v1 output paths now land inside the hidden app-data workspace | `mix-tauri/src/main.rs:2005-2011, 1615`, `mix-tauri/src/v2.rs:944-946` |
| MAINT-10 | medium | README, design docs and in-app text describe removed or old behaviour | `README.md`, `docs/*.md`, `ui/src/tutorials/areas/timeline.ts` |
| MAINT-11 | low | macOS-only wording on Linux, Ctrl-only hints on macOS, and a basic "reveal" | `ui/src/components/SetlistView.svelte:542`, `mix-tauri/src/v2.rs:819-832`, … |
| MAINT-12 | low | The Linux file dialog hides `.FLAC` files (case-sensitive filter) | `ui/src/components/ConsoleDock.svelte:89` |
| MAINT-13 | medium | No dev loop (no `devUrl`) and no Cargo profiles | `crates/mix-tauri/tauri.conf.json:6-9`, `Cargo.toml` |
| MAINT-14 | low | Bundle and versioning config: three versions, a partial Linux deps list, wrong artifact globs | `crates/mix-tauri/tauri.conf.json`, `release.yml:87-105` |
| MAINT-15 | low | Error messages lack context and follow no one style | `mix-tauri/src/main.rs`, `mix-tauri/src/v2.rs` (168 bare `e.to_string()`) |
| MAINT-16 | low | Format and lint drift, plus small repo hygiene | workspace-wide; `.gitignore`; `crates/mix-tauri/gen/` |
| MAINT-17 | low | Dependency hygiene | `Cargo.lock`, `crates/mix-dsp/Cargo.toml`, `crates/mix-stems/Cargo.toml` |

---

## MAINT-1: The only CI workflow cannot pass, and macOS is never tested

- **Severity**: high
- **Location**: `.github/workflows/release.yml:3-8` (triggers), `:54` (Node 20), `:66-74` (UI tests, then `cargo test`), `:21-31` (matrix)
- **What's wrong**:
  1. The Linux job runs `cargo test --workspace` (`:72-74`) before anything builds `ui/dist`. `ui/dist` is git-ignored (`.gitignore:5`), and `tauri.conf.json` has no `devUrl`. So `tauri::generate_context!` in `mix-tauri` panics with "The `frontendDist` configuration is set to … but this path doesn't exist" (`tauri-codegen-2.8.0/src/context.rs:185-190`), and the job fails at that step.
  2. CI pins `node-version: 20` (`:54`), but `npm test` is `node --test tests/*.test.ts` (`ui/package.json:10`), which imports `.ts` sources (`ui/tests/lib.test.ts:12`). Node 20 cannot load `.ts` files: type stripping arrived in 22.6 behind a flag and became the default in 22.18 / 23.6. This step fails on both operating systems. It works locally only because the machine runs Node v24.
  3. The workflow runs only on `v*` tags and manual dispatch. No tag exists yet, so it has likely never run. There is no push or PR CI at all.
  4. Rust tests run only on Linux (`if: matrix.os_name == 'linux'`). macOS-only code (`#[cfg(target_os = "macos")]` cache paths, `open -R`, the Accelerate link in `mix-dsp/build.rs:23-25`, the Metal and `block` patch path) is never tested. Neither are `clippy` or `fmt`.
  5. CMake is required (`README.md:20`) but never installed. The job relies on the runner image happening to include it.
- **Impact**: The first tagged release will fail. Nothing catches a "works on my Mac, broken on Linux" regression, which is the risk the README warns about (`README.md:8`).
- **Fix**:
  1. Add `.github/workflows/ci.yml` on `push` and `pull_request`, with a matrix of `ubuntu-22.04` and `macos-latest`. Steps: `npm --prefix ui ci`, `npm --prefix ui run check`, `npm --prefix ui test`, `npm --prefix ui run build`, then `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` (after MAINT-16), and `cargo test --workspace`.
  2. In `release.yml`, set `node-version: 22` (or read `.nvmrc`), add `npm --prefix ui run build` before `cargo test`, run the Rust tests on macOS as well, and add `cmake` to the apt list.
  3. Run the workflow once with `workflow_dispatch` before the first tag.
- **Effort**: S
- **Confidence**: confirmed (step order, Node version, triggers, codegen panic path read in source). Whether the run has ever happened could not be checked; there are no tags.

## MAINT-2: Documented Rust and Node minimums are wrong, and nothing pins them

- **Severity**: medium
- **Location**: `README.md:16`, root `Cargo.toml:14-18` (no `rust-version`), no `rust-toolchain.toml`, `ui/package.json` (no `engines`), no `.nvmrc`
- **What's wrong**:
  - The README says "Rust 1.85+" and "Node.js 20+". The locked dependency graph needs **rustc 1.94**: `tauri-plugin-dialog 2.9.0` and `tauri-plugin-fs 2.8.0` declare `rust-version = 1.94` (from `cargo metadata`), and the gtk-rs 0.22 crates need 1.92.
  - The UI tests need Node ≥ 22.18 (MAINT-1 item 2).
  - The machine in use runs rustc 1.100.1 and Node 24, so neither problem shows up there.
- **Impact**: On a clean checkout with a distro rustc or an older rustup toolchain, the build fails with a dependency MSRV error after a long build. With the Node version the README names, the UI tests fail. Both machines can drift apart silently.
- **Fix**:
  1. Add `rust-version = "1.94"` to `[workspace.package]` and inherit it in each crate.
  2. Add `rust-toolchain.toml` with `channel = "stable"` (or a pinned version) so both machines and CI agree.
  3. Add `"engines": { "node": ">=22.18" }` and an `.nvmrc` with `22`.
  4. Update `README.md:16`.
- **Effort**: S
- **Confidence**: confirmed

## MAINT-3: Dead v1 project code is still registered, and some of it still runs

- **Severity**: medium
- **Location**:
  - Rust commands `new_project`, `open_last_project`, `set_echo_time`, `last_project_file`/`save_last_project`: `crates/mix-tauri/src/main.rs:450-544`, registered at `:2136-2139`.
  - Store methods `newProject`, `openLastProject`, `setEchoTime`: `ui/src/stores/project.svelte.ts:169-203, 449-460`.
  - IPC wrappers: `ui/src/ipc/client.ts:125-139`.
- **What's wrong**: Since the timeline lost New and Open, nothing in the UI calls `newProject`, `openLastProject` or `setEchoTime` (checked with grep across `ui/src`). Their three Tauri commands are reachable only through those dead wrappers. `set_echo_time` is also a strict subset of `set_fx_default("echo_time", …)` (`main.rs:554`).

  One dead path still has a side effect. `open_project` writes `last_project.txt` into the cache on every call (`main.rs:466`). The setlist store calls `openProject` every time a transition is edited or the Set view opens (`ui/src/stores/setlist.svelte.ts:95, 311, 385`). So the app keeps recording a workspace path that nothing reads.

  Smaller dead items:
  - `let snap = eng.compiled()…; let _ = snap;` in `render_bundle` (`main.rs:2050-2051`) computes a value and throws it away.
  - The doc comment orphaned at `ui/src/ipc/client.ts:56` belongs to `setlistPreview`, not `songArt`.
  - The initial status text "Create or open a .mix file to begin" (`project.svelte.ts:54`) describes the removed flow.
  - `mix-cli` declares `mix-types` but never uses it (`crates/mix-cli/Cargo.toml:12`).
  - Public Rust functions with no caller outside tests:
    - `EngineService::render_slice_audio` (`mix-engine/src/service.rs:257`)
    - `Player::set_loop` (`mix-engine/src/player.rs:221`)
    - `LibraryIndex::refresh_stem_cache` (`mix-engine/src/library.rs:554`)
    - `StemEngine::active_provider` (`mix-stems/src/engine.rs:90`)
    - `Limiter::set_ceiling_db` (`mix-dsp/src/limiter.rs:35`)
    - `Setlist::move_transition` and `Setlist::run_around` (`mix-set/src/setlist.rs:281, 294`). The UI reimplements the latter (see MAINT-5).
- **Impact**: Dead IPC surface has to be kept compiling and kept in the docs (GUI_DESIGN lists these commands as "implemented"). It also misleads anyone tracing how a transition opens: it looks as if "last project" restore still matters.
- **Fix**:
  1. Delete `new_project`, `open_last_project` and `set_echo_time` with their registrations, wrappers and store methods. Delete `last_project_file`/`save_last_project` and the call at `main.rs:466`.
  2. Delete `main.rs:2050-2051`, fix the comment at `client.ts:56` and the initial `statusMessage`.
  3. Drop `mix-types` from `mix-cli`.
  4. Delete the unused `pub fn`s, or keep `Setlist::run_around` and use it from the backend (MAINT-5).
- **Effort**: S
- **Confidence**: confirmed

## MAINT-4: Effect-setting ranges are defined in three places

- **Severity**: medium
- **Location**:
  - `crates/mix-dsl/src/compiler.rs:101-200`: clamps per `set` key.
  - `crates/mix-tauri/src/main.rs:553-583`: `KEYS` table, the same 29 ranges again.
  - `ui/src/lib/manipSpecs.ts:90-170`: `EFFECT_CONTROLS` with `min`/`max`.
  - The key-to-field mapping again in `crates/mix-set/src/compile.rs:171-181`.
  - `set_echo_time` repeats the echo clamp a fourth time (`main.rs:512`).
  - The DSP nodes clamp a fifth time, for example `mix-dsp/src/insert_fx.rs:57, 282`.
- **What's wrong**: Each effect setting (for example `crush_bits` 2–24 or `duck_release` 0.15–0.95) is hand-copied into the compiler, the Tauri command and the UI slider spec. The copies match today. Nothing ties them together.
- **Impact**: Adding a new effect setting takes four or five edits in three languages and layers. If one copy drifts, a slider can offer values the backend silently clamps, or the backend can reject a key the UI sends ("unknown effect setting").
- **Fix**:
  1. Make one table in `mix-types`, for example `pub const FX_SETTINGS: &[FxSetting { key, field, min, max, suffix }]`.
  2. Use it from `compiler.rs` (a loop instead of 29 match arms), `set_fx_default` and `mix-set/compile.rs`.
  3. Send it to the UI once through a `fx_settings` command, or a `build.rs` that writes `ui/src/ipc/fxSettings.gen.json`. Have `manipSpecs.ts` take `min`/`max` from it, keeping only labels, steps and formatters in TypeScript.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-5: Rust rules mirrored by hand in TypeScript, and shared magic numbers

- **Severity**: medium
- **Location**:
  - Live lock margins: `crates/mix-set/src/live.rs:18-27` (`LOCK_MIN_BEATS = 16`, `LOCK_MIN_SEC = 8`, `STARTED_GUARD_BEATS = 2`) against `ui/src/lib/setlistMoves.ts:31-38` (`Math.max(16, 8 * bpm / 60)`, `STARTED_GUARD_BEATS = 2`, with the comment "mirrors mix_set::live").
  - Run of saved transitions: `mix-set/src/setlist.rs:294` (`run_around`, test-only) against `ui/src/lib/setlistMoves.ts:9-16` (`runAround`, the copy that actually runs).
  - Deck limit and names:
    - Rust: `mix-dsl/src/compiler.rs:97-98`; `mix-tauri/src/main.rs:624, 632, 1043`.
    - TypeScript: `ui/src/components/MinimapNavBar.svelte:112-115` (`>= 4`, `Math.min(4, …)`).
  - `block_size: 512`: `mix-engine/src/renderer.rs:30`, `mix-cli/src/main.rs:234, 273`, `ui/src/stores/project.svelte.ts:138`.
  - Four beats to the bar: hard-coded in about 12 UI expressions (for example `SetlistView.svelte:84`, `setlist.svelte.ts:547`, `manipSpecs.ts:859-860`), while Rust has `BEATS_PER_BAR` (`mix-analysis/src/beatgrid.rs:16`).
- **What's wrong**: The backend enforces these rules (for example `check_live_edit` refuses edits inside the lock), and the UI predicts the same rules to grey things out. The two sides share no source.
- **Impact**: If either side's numbers change, the UI offers edits the backend refuses, or locks songs the backend would allow. These mismatches are hard to see in testing.
- **Fix**:
  1. Put the live rule constants (`lock_beats`, `STARTED_GUARD_BEATS`) and `max_decks` into `SetlistView`/`ProjectSnapshot`, or into one `constants` command fetched at start-up, and read them in TypeScript.
  2. Better still, have `build_view` compute each song's and joint's `LiveZone` and its run (`run_around`) so the UI does not recompute them. Delete the TypeScript copies.
  3. Make `RenderOptionsDto.block_size` `#[serde(default)]` and stop sending it from the UI. Use `RenderOptions::default()` in the CLI.
  4. Add a `BEATS_PER_BAR` export in `ui/src/lib/` and use it.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-6: Duplicated helpers

- **Severity**: medium
- **Location / What's wrong**:
  - **Cache directory**: `default_cache_dir()` is copied verbatim into `crates/mix-tauri/src/main.rs:2063-2090` and `crates/mix-cli/src/main.rs:170-196`. A third, different version is `mix-stems/src/engine.rs:328-329` (always `~/.cache/djmixscripter`, see MAINT-8). The data dir lives in a fourth place, `mix-set/src/store.rs:12-24`.
  - **File-name sanitiser**: `sanitize_export_name` (`main.rs:1989-2003`) replaces `/ \ \0` and falls back to `mix_export`. `safe_file_name` (`v2.rs:730-733`) also replaces `:` and takes a fallback. There is a third name cleaner in `mix-engine/src/library_org.rs:68`. The same export name gives different file names in the timeline export and the setlist export.
  - **"Set a key in the `set { }` block"**: written out five times in `main.rs`, at `:520` (`set_echo_time`), `:598` (`set_fx_default`), `:629` (`patch_deck_count_in_text`), `:743` (`build_add_song_script`) and `:1210` (`update_set_tempo`). Each repeats "replace the value span, else insert before `}`, else prepend a new block".
  - **UI formatters**:
    - `clock()` and `bpm()` are byte-identical in `ui/src/components/SetlistView.svelte:70-81` and `NowPlaying.svelte:47-58`.
    - Bar and length formatting exists three ways: `SetlistView.svelte:83` (`bars`), `stores/setlist.svelte.ts:546` (`fmtBars`) and `ConsoleDock.svelte:78` (`formatDuration`, a different m:ss).
    - Further time formatters: `manipSpecs.ts:848` (`formatTimecode`) and `TimelineCanvas.svelte:282` (`fmtBeats`).
- **Impact**: Fixes land in one copy only. For example, the `:` handling was added to the v2 sanitiser but not the v1 one, and a cache-path fix would have to be made twice.
- **Fix**:
  1. Create a `paths` module (in `mix-engine`, or a tiny `mix-paths` crate) with `cache_dir()` and `data_dir()`, used by the app, the CLI and tests.
  2. Write one `safe_file_name(raw, fallback)` in `mix-engine` and use it for every export and bounce.
  3. Add `mix_dsl::set_block::upsert(text, key, value) -> AstPatch` and call it from the five sites.
  4. Create `ui/src/lib/format.ts` (`clock`, `bpmLabel`, `barsLabel`, `timecode`, `beatsDsl`) with unit tests, and delete the in-component copies.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-7: Three export pipelines with diverging CUE and tracklist output

- **Severity**: medium
- **Location**:
  - `crates/mix-engine/src/metadata.rs:26-62`: CLI `render --cue` and the timeline Export.
  - `crates/mix-tauri/src/v2.rs:790-811`: setlist Export, a hand-written second CUE writer.
  - `crates/mix-tauri/src/main.rs:2026-2061`: `render_bundle`.
  - `crates/mix-cli/src/main.rs:463-494`: `djmix set render`.
- **What's wrong**:
  - The two CUE writers disagree:
    - `metadata.rs` writes `FILE "…" FLAC`, a fixed `TITLE "DjMixScripter Set"`, and does not escape quotes in titles.
    - `v2.rs` writes `FILE "…" WAVE`, the setlist name, and replaces `"` with `'`.
  - The tracklists differ too: `HH:MM:SS.mmm - artist - title` against `HH:MM:SS  artist - title`, and `tracklist.txt` against `<name> tracklist.txt`.
  - The timeline Export's checkbox says "Include .cue sheet + Tracklist (.json / .txt)" (`ui/src/components/TopTransportBar.svelte:561`), but `render_bundle` passes `None, None` for JSON and TXT (`main.rs:2056`). Only the CUE file is written.
  - `djmix set render` writes the FLAC, the generated `.mix` and a `.set` copy, but no CUE. The app's setlist Export writes FLAC, CUE and tracklist, but no `.set` or `.mix`. Both features are called "export the set".
- **Impact**: The same set exported two ways gives different files. The GUI promises files it never writes. Each format fix has to be made in two places.
- **Fix**:
  1. Make `mix_engine::metadata` the only writer. Add a `CueTrack { title, performer, start_sec }` input so v2 can pass its song list. Escape quotes and choose one `FILE` type (`WAVE` is the one most players accept).
  2. Add `export_bundle(dir, name, BundleOptions { cue, txt, json, script_copy })` in `mix-engine`, used by `render_bundle`, `setlist_export` and both CLI renders.
  3. Make the checkbox say what it does, or pass the TXT and JSON paths.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-8: User-authored library data lives in the cache dir, and the macOS "legacy" cache switch can hide it

- **Severity**: medium
- **Location**:
  - `crates/mix-tauri/src/main.rs:36`: the index lives at `cache_dir/library/index.json`. `organization.json` (folders and crates) sits beside it, per `mix-engine/src/library.rs:249`.
  - `main.rs:2064-2075` and `mix-cli/src/main.rs:171-182`: the macOS legacy switch.
  - `mix-stems/src/engine.rs:328-329`: the stems benchmark.
  - `mix-set/src/store.rs:16`: the data-dir fallback.
- **What's wrong**:
  - On macOS, `default_cache_dir()` returns `~/.cache/djmixscripter` whenever that folder exists, and otherwise `~/Library/Caches/com.djmixscripter.studio`. The library index, and with it the user's folders and crates, lives in whichever one is chosen.
  - The `#[ignore]` stems benchmark hard-codes `$HOME/.cache/djmixscripter` on every OS and downloads the model there (`engine.rs:328-330`). Running it once on a Mac creates that folder. From then on the app and CLI silently switch to the near-empty directory: the library index, the organization data and the analysis cache seem to vanish until the folder is deleted. Any tool that creates `~/.cache/djmixscripter` (dotfile sync from the Linux machine, say) has the same effect.
  - `docs/V2_DESIGN.md:396-406` says v2 moves the library index to the data dir because "a cache can be cleared … transitions are authored work". The code has not done that, and `README.md:198-200` documents the cache location.
  - macOS uses two naming schemes: `Application Support/DjMixScripter` against `Caches/com.djmixscripter.studio`.
  - `default_data_dir()` falls back to `"."` when `HOME` is unset (`store.rs:16`), which writes data into the current working directory.
- **Impact**: User work (folders, crates, library membership) can disappear on macOS. Library membership is what v2 setlists use to resolve songs by fingerprint. The data also sits where macOS storage management and cleaner apps feel free to delete it.
- **Fix**:
  1. Move `library/index.json` and `organization.json` to `default_data_dir()/library/`, with a one-time copy from the old cache location.
  2. Change the macOS legacy rule from "prefer `~/.cache` forever" to "if the new dir is empty and the legacy one exists, migrate once".
  3. Have the stems benchmark (and any test) take its dir from the shared `cache_dir()` (MAINT-6) or a temp dir.
  4. Use one naming scheme on macOS: both `com.djmixscripter.studio`, or both `DjMixScripter`.
  5. Return an error rather than `"."` when no home directory is found.
  6. Update README and V2_DESIGN §6.3.
- **Effort**: M
- **Confidence**: confirmed (code paths read; the switch-over itself was not triggered, per the rules of this review)

## MAINT-9: v1 output paths now land inside the hidden app-data workspace

- **Severity**: medium
- **Location**:
  - `crates/mix-tauri/src/main.rs:2005-2011` (`resolve_export_dir`) and `:1615` (bounce output `script_dir.join("combined")`).
  - `crates/mix-tauri/src/v2.rs:944-946` and `:410-412`: the workspace scripts.
  - Text that says otherwise: `ui/src/tutorials/areas/timeline.ts:127`, `README.md:235, 304`.
- **What's wrong**: Since the split, the timeline only ever loads `<data dir>/workspace/transition.mix` or `<data dir>/workspace/<name> (setlist).mix`. The v1 rule "write next to the script" therefore sends files to hidden places:
  - The timeline **Export…** (still in the Transition and Set views) writes to `~/Library/Application Support/DjMixScripter/workspace/exports/<name>/`, or `~/.local/share/djmixscripter/workspace/exports/` on Linux.
  - **Combine into file** writes to `workspace/combined/`.

  The tutorial still says "The folder goes in exports, beside your .mix file", and the README says `<script_folder>/exports/`. (Overlaps the UI-correctness lane: that is the user-visible effect.)
- **Impact**: Exports end up in a folder users cannot easily find, and there is no "Show in folder" for them. Bounced files pile up in app data with no clean-up.
- **Fix**:
  1. Give `render_bundle` the setlist's folder from `V2State` when a setlist is open, using the same `<setlist folder>/exports/<name>` rule as `setlist_export`. Otherwise use `audio_dir()/DjMixScripter/exports`.
  2. Show the result with the same reveal button the setlist uses.
  3. Decide whether bounces belong in `transitions/media` (already the store's media folder, `README.md:148-149`) and write them there directly.
  4. Fix the tutorial and README text.
- **Effort**: S
- **Confidence**: confirmed

## MAINT-10: README, design docs and in-app text describe removed or old behaviour

- **Severity**: medium
- **Location / What's wrong**:
  - **README.md**
    - §1 is headed "Projects & Track Library", and §§2–8 describe the v1 single-timeline app ("Mixes start with 2 decks… `+ Deck`": the control is labelled "+ Add Deck" in `MinimapNavBar.svelte:117`).
    - Export claims `.json`/`.txt` tracklists (`:303`, see MAINT-7) and an export path beside the script (`:304`, see MAINT-9).
    - "Every GUI action edits the underlying `.mix` text script" (`:308`) is now true only of a throwaway workspace file.
    - The build section runs `examples/my_set.mix` (`:70-71`), but `examples/` is git-ignored, so a clean checkout has no such file.
    - "Rust 1.85+" (`:16`, see MAINT-2).
  - **docs/V2_DESIGN.md**
    - §6.3 (`:396-406`) says the library index moves to the data dir. It has not (MAINT-8).
    - §8 (`:435`) says "v1 `.mix` files keep opening in the v1 editor". They no longer do (`README.md:187-189`).
    - §12 (`:513`) says "**Timeline** opens the generated mix". It is now the Set view.
  - **docs/GUI_DESIGN.md**
    - Nothing about v2: no `v2.rs`, no setlist store, no `SetlistView`.
    - `:82` lists `new_project` and `open_last_project` as "implemented" (now dead, MAINT-3).
    - The `render_bundle` row (`:79`) gives parameters (`export_json`, `export_txt`) and a return type (`{ job_id, export_dir }`) that do not exist. The command returns a `String`.
    - `:56` says `open_project` "starts file watcher". No watcher exists.
  - **docs/BACKEND_DESIGN.md**
    - §2 (`:21-37`) omits `mix-set` and `mix-stems`.
    - §7.2 and §9 (`:434, 467`) name `symphonia` and `flacenc`. Neither is a dependency: decoding uses `claxon` and encoding uses libFLAC.
    - §1 (`:15`) calls `EngineService` "an async trait + event stream". It is a plain struct (`mix-engine/src/service.rs:44`).
  - **docs/DESIGN_LANGUAGE.md §3.4**: describes a "17-Parameter" registry. `ManipulationKind` has 31 kinds (`project.svelte.ts:16-48`).
  - **In-app text**
    - `tutorials/areas/timeline.ts:101` says output settings "are set in the .mix file: change them there in a text editor". In v2 they live in the setlist header (`V2_DESIGN.md:546`), and the workspace `.mix` is regenerated.
    - `timeline.ts:127`: see MAINT-9.
- **Impact**: The README is the user guide. Readers following it, and future maintainers following the design docs, will look for features, files and dependencies that are gone.
- **Fix**:
  1. Restructure the README guide around the three views. Fold the v1 timeline sections into "Editing in the Transition view". Drop or rewrite the project, export-path and JSON-tracklist claims. Ship one tiny example `.set`/`.mix` that synthesises nothing (or point the build steps at `djmix set new`).
  2. Add a "Status: v1 design, superseded in parts by V2_DESIGN" banner to GUI_DESIGN and BACKEND_DESIGN. Fix the factual errors above (crate list, codec crates, command table).
  3. Fix V2_DESIGN §6.3, §8 and §12, and the two tutorial strings.
  4. Add "docs touched?" to the PR checklist.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-11: macOS-only wording on Linux, Ctrl-only hints on macOS, and a basic "reveal"

- **Severity**: low
- **Location**:
  - "Finder" wording: `ui/src/components/SetlistView.svelte:542` ("Show in Finder"), `ui/src/tutorials/areas/setlist.ts:49`, `ui/src/stores/setlist.svelte.ts:240`, `README.md:179`.
  - Ctrl-only hints: `TopTransportBar.svelte:117, 127, 138, 151, 167, 435`, `SetlistView.svelte:471, 478, 490`, `ConsoleDock.svelte:889, 935, 1382`.
  - The only platform check: `TimelineCanvas.svelte:3091`.
  - Reveal: `crates/mix-tauri/src/v2.rs:819-832`.
- **What's wrong**:
  - Linux users see "Show in Finder".
  - macOS users see "Ctrl+Z", "Ctrl+1" and "Ctrl+E" hints although the shortcut is ⌘. Only one component detects the platform, and it uses the deprecated `navigator.platform`.
  - On Linux, `reveal_path` opens the parent folder with `xdg-open` but does not select the file. In both branches the spawned child is never `wait`ed, so a zombie process stays until the app exits.
- **Impact**: The app looks unfinished on whichever OS it was not written on.
- **Fix**:
  1. Add `ui/src/lib/platform.ts` exporting `isMac`, `modKey` (`⌘` / `Ctrl+`) and `fileManagerName` (`Finder` / `file manager`), set once from `@tauri-apps/plugin-os` (or `navigator.userAgentData`). Use it in every tooltip and the button label ("Show in Finder" or "Show in folder").
  2. Replace `reveal_path` with `tauri-plugin-opener`'s `revealItemInDir`. It selects the file on Linux through the FileManager1 D-Bus interface and reaps its process.
- **Effort**: S
- **Confidence**: confirmed

## MAINT-12: The Linux file dialog hides `.FLAC` files (case-sensitive filter)

- **Severity**: low
- **Location**: `ui/src/components/ConsoleDock.svelte:87-90`. Backend for comparison: `crates/mix-engine/src/library.rs:103-108`.
- **What's wrong**: `open({ filters: [{ extensions: ['flac'] }] })` becomes the GTK pattern `*.flac` (rfd's GTK3 backend, which `tauri-plugin-dialog` uses by default: `rfd-0.18.0/src/backend/gtk3/file_dialog/dialog_ffi.rs:56-64`). GTK pattern matching is case-sensitive on Linux, while macOS's panel is not. The backend accepts any case (`eq_ignore_ascii_case("flac")`), so **+ Folder** imports `TRACK.FLAC` but **+ Files** never shows it, on Linux only. `.set` and `.mix` filters in `SetlistView.svelte:162-175` behave the same way.
- **Impact**: Files from some rippers and Windows tools cannot be picked on Linux.
- **Fix**: Pass `extensions: ['flac', 'FLAC']` (and the same for `set`/`mix`) through one `dialogFilters` helper in `ui/src/lib/`.
- **Effort**: S
- **Confidence**: likely (code path confirmed; the GTK behaviour comes from GTK's documentation and was not run on Linux here)

## MAINT-13: No dev loop (no `devUrl`) and no Cargo profiles

- **Severity**: medium
- **Location**: `crates/mix-tauri/tauri.conf.json:6-9`, `ui/vite.config.ts:7-11`, root `Cargo.toml` (no `[profile.*]`), `README.md:62-77`
- **What's wrong**:
  - `tauri.conf.json` has no `devUrl` or `beforeDevCommand`. So the UI is always embedded at compile time, and every UI change means `npm run build` plus a Rust rebuild (as `README.md:77` says). Meanwhile `vite.config.ts` sets up the standard Tauri dev server on port 1420 (`strictPort`), which nothing uses.
  - There are no Cargo profiles. Debug builds compile the DSP, Rubber Band (through `cc`, at opt-level 0) and burn/wgpu unoptimised, which is too slow for audio. Hence the README's `cargo run --release`.
  - Release builds use no LTO or `strip`. `target/release/mix-tauri` is 56 MB.
- **Impact**: The edit-and-run cycle on the UI takes minutes rather than a hot reload, and debugging the backend has to happen in release builds.
- **Fix**:
  1. Add `"devUrl": "http://localhost:1420"` and `"beforeDevCommand": "npm --prefix ../ui run dev"`, and document `(cd crates/mix-tauri && ../../ui/node_modules/.bin/tauri dev)`.
  2. In the root `Cargo.toml`:
     ```toml
     [profile.dev.package."*"]
     opt-level = 3            # deps (rubato, rubberband, burn) fast even in dev
     [profile.dev]
     opt-level = 1
     [profile.release]
     lto = "thin"
     codegen-units = 1
     strip = "debuginfo"
     ```
  3. Measure render speed and binary size before and after.
- **Effort**: S
- **Confidence**: confirmed

## MAINT-14: Bundle and versioning config: three versions, a partial Linux deps list, wrong artifact globs

- **Severity**: low
- **Location**: `crates/mix-tauri/tauri.conf.json:4, 22, 38-45`, `Cargo.toml:16`, `ui/package.json:4`, `.github/workflows/release.yml:12, 87-105`
- **What's wrong**:
  - **Versions**: `0.1.0-alpha.1` (tauri.conf), `0.1.0` (workspace, so `djmix --version`), `0.1.0` (ui) and `0.1.0-alpha.1` (the workflow default) are all edited by hand.
  - **Linux packages**: `targets: "all"` also builds an `.rpm` on Linux, but only `deb.depends` is set. There is no rpm `depends` (`alsa-lib`). `xdg-utils` (needed by `reveal_path`) is not declared, and the optional Vulkan loader is not listed as a recommendation.
  - **Artifacts**: the workflow uploads `bundle/macos/*.app.tar.gz`, which exists only when updater artifacts are enabled. So the `.app` is never uploaded, and the release publishes only the `.dmg`.
  - **npm script**: `ui/package.json:11` defines a `"tauri"` script, but run from `ui/` the Tauri CLI cannot find `crates/mix-tauri/tauri.conf.json` (likely). The README rightly uses the `cd crates/mix-tauri` form.
- **Impact**: Version labels drift between the CLI, the app and installers. Linux installs can lack runtime packages. Release assets are incomplete.
- **Fix**:
  1. Delete `version` from `tauri.conf.json`, so Tauri uses the crate version, and set the workspace version to `0.1.0-alpha.1`.
  2. Add `bundle.linux.rpm.depends`, add `xdg-utils` to the deb list, and either restrict `targets` to `["deb","appimage","rpm","dmg","app"]` explicitly or drop rpm.
  3. Upload `bundle/macos/*.app` (zipped) or drop it.
  4. Remove the `tauri` npm script, or make it `cd ../crates/mix-tauri && tauri`.
- **Effort**: S
- **Confidence**: confirmed (the `.app.tar.gz` and npm-script points are likely)

## MAINT-15: Error messages lack context and follow no one style

- **Severity**: low
- **Location**: 107 bare `map_err(|e| e.to_string())` in `crates/mix-tauri/src/main.rs` and 61 in `crates/mix-tauri/src/v2.rs`. Examples: `v2.rs:775-777`, `main.rs:991-995`, `mix-engine/src/library.rs:573-578`, `v2.rs:48, 584`, `main.rs:116, 1616`.
- **What's wrong**:
  - I/O failures reach the UI as "No such file or directory (os error 2)" with no path or action. For example, writing the export script at `v2.rs:777` drops the path. The UI shows the string as-is (`this.error = String(e)` throughout the stores).
  - The style varies: "Track not found: {}" (capitalised, colon), "track '{}' not found", "placement {id} not found", "no such song", "cannot create {}" against "can't …", and "Track analysis panicked".
- **Impact**: Support on two operating systems is hard when an error does not say which file or step failed. The messages also read unevenly.
- **Fix**:
  1. Add a small `trait Ctx { fn ctx(self, what: impl Display) -> Result<T, String> }` giving "`<what>`: `<error>`" (for example "writing /…/transition.mix: permission denied"), and replace the bare `to_string()` calls.
  2. Adopt the v2 style everywhere (lower-case sentence, plain words, the path in the message) and note it in the contributing notes.
- **Effort**: M
- **Confidence**: confirmed

## MAINT-16: Format and lint drift, plus small repo hygiene

- **Severity**: low
- **Location**: workspace-wide; `.gitignore`; `crates/mix-tauri/gen/schemas/*`; `ui/tsconfig.json:13`
- **What's wrong**:
  - **rustfmt**: `cargo fmt --check` finds 779 hunks in 51 of 64 files (top: `v2.rs` 101, `song_edit.rs` 84, `renderer.rs` 53). There is no `rustfmt.toml`. The v2 code is written at about 120 columns, which default rustfmt reflows.
  - **clippy**: 68 warnings and no correctness lints:
    - 33 `collapsible_if` (renderer 10, main.rs 8, …);
    - 9 `field_reassign_with_default` (`renderer.rs:1552…2350`, `metadata.rs:103`);
    - 3 `redundant_closure` (`mix-stems`);
    - `too_many_arguments` on `build_add_song_script` (`main.rs:671`, 11 args);
    - 2 `type_complexity` (`renderer.rs:635, 898`);
    - `items_after_test_module` (`player.rs:310`);
    - `let_unit_value` (`mix-stems/src/engine.rs:152`).
  - **svelte-check** is clean, but `ui/tests/*.ts` sit outside `tsconfig` `include` and are never type-checked (Node only strips types).
  - **.gitignore**: `.DS_Store` is not listed (`git status` shows it untracked at the root).
  - **Generated schemas**: `crates/mix-tauri/gen/schemas/{linux,macOS}-schema.json` are tracked. Tauri regenerates them per platform, and its project template ignores `/gen/schemas`.
- **Impact**: Running `cargo fmt` once would create a huge diff that collides with in-flight work, so nobody runs it, and the drift grows. Lint noise hides the warnings that matter.
- **Fix**:
  1. Add `rustfmt.toml` with `max_width = 120` and `use_small_heuristics = "Max"` (which matches the current v2 style and shrinks the diff), run `cargo fmt` once in a dedicated commit, and enforce it in CI (MAINT-1).
  2. Run `cargo clippy --fix`, add the remaining `#[allow]`s with reasons, then make CI use `-D warnings`.
  3. Add `"tests/**/*.ts"` to `tsconfig` `include`, `.DS_Store` to `.gitignore`, and `crates/mix-tauri/gen/schemas` to `.gitignore` (then `git rm --cached` it).
- **Effort**: S
- **Confidence**: confirmed

## MAINT-17: Dependency hygiene

- **Severity**: low
- **Location**: `Cargo.lock`, `crates/mix-dsp/Cargo.toml:13`, `crates/mix-stems/Cargo.toml:13-19`, `crates/mix-engine/Cargo.toml:17-18`, root `Cargo.toml:35-38`
- **What's wrong**:
  - 781 locked packages, 68 of them in more than one version. Almost all come transitively from burn, cubecl, wgpu and Tauri: `windows-sys` ×4, `hashbrown` ×5, `dirs` ×3, `syn` 2/3, `thiserror` 1/2, `toml` 0.9/1.2. The ones this workspace controls are `base64 0.22` (direct, while 0.21 and 0.23 also come in) and `sha2 0.10` (direct, while 0.11 also comes in).
  - `cc = "1"` in `mix-dsp` and `image` and `base64` in `mix-engine` bypass `[workspace.dependencies]`.
  - `demucs-core` is a git dependency pinned to `rev = "9f156d0"`. That is reproducible, but `cargo update` never surfaces fixes, and an offline or first build needs GitHub.
  - The `block` patch is well documented (`vendor/block/PATCHED.md`), but nothing tells you when it can go. Cargo only prints "patch `block` was not used" once wgpu stops pulling in `metal`.
- **Impact**: Long clean builds (burn/wgpu dominate) and a supply chain that is hard to audit. Not urgent.
- **Fix**:
  1. Move `cc`, `image` and `base64` into `[workspace.dependencies]`.
  2. Add `cargo deny check bans licenses sources` to CI with a duplicates allow-list. This also records the GPL-compatibility of the vendored Rubber Band and libFLAC.
  3. Add a CI step that fails on "patch … was not used", so the vendored `block` gets removed when its time comes.
  4. Track `demucs-core` upstream and switch to a crates.io release when one exists.
- **Effort**: S
- **Confidence**: confirmed

---

## Strengths to keep

- The vendored `block` patch is minimal, wired through `[patch.crates-io]` with `exclude`, and explains why it exists and when to remove it (`vendor/block/PATCHED.md`).
- The cross-platform basics are handled deliberately. There are XDG-aware cache and data dirs with a `DJMIX_DATA_DIR` override. Rubber Band builds static by default, with a `pkg-config` opt-out (`mix-dsp/build.rs`). Track paths are written script-relative and fall back to fingerprint lookup. Path splitting in the UI handles both separators.
- The Tauri JS and Rust packages are version-aligned (api/cli 2.13.0 with tauri 2.13.0; plugin-dialog 2.9.0 on both sides), and both lockfiles are committed.
- The IPC layer is narrow and typed. Every registered command has exactly one wrapper in `ui/src/ipc/client.ts` and no wrapper calls an unregistered command, so dead commands are easy to find, as MAINT-3 did.
- The code is otherwise clean: `svelte-check` gives 0/0, there are no rustc warnings or dead-code allows, and the pure UI helpers in `ui/src/lib/` are unit-tested.
