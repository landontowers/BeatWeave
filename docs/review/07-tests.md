# Review 07: Tests: what they catch, what they miss, and what to add

**Verdict.** The Rust domain crates have a real test suite: 164 tests, most with specific assertions on behaviour (editor round trips, live-edit rules, beat alignment within a millisecond). The gaps are at the edges. No test checks the IPC contract. The UI stores and components have no tests and no runner that could test them. Nothing runs the suite on a push. The few oracles that exist are self-referential, so bugs the other reviewers found (overlapping tempo ramps, stem lanes and tempo cuts lost in the editor round trip) pass every test. The 300 s `mix-tauri` run is one test that analyses and renders about five minutes of audio in an unoptimised build. A profile change, measured here, takes the whole workspace from 328 s to 48 s.

How this was measured: Apple Silicon Mac, 10 cores, cargo 1.100.1, Node 24.15. `cargo test --workspace` ran once as it stands (5:28 wall). The export test was then re-run with the DSP crates optimised, and the workspace once more with the profile in TEST-1. After every run I compared modification times under `~/Library/Application Support/DjMixScripter`, `~/.cache/djmixscripter` and `~/Library/Caches/com.djmixscripter.studio`. No test wrote there. Three files changed at 14:21. They came from a release build of the app that someone launched at that minute (PID 25147, `target/release/mix-tauri`). They name `examples/Flow Bass.set`, not a test fixture. Scratch probes live in the scratchpad (`tests-review-probe`). The repository was not modified, apart from this file.

## Inventory

Runtimes are per test binary as `cargo test` reports them. Times after "→" are with the DSP profile from TEST-1.

| Crate / area | Tests | Runtime | What's covered | Big gaps |
| :-- | --: | :-- | :-- | :-- |
| `mix-types` | 11 | 0.00 s | Tempo map round trips (constant, linear, S-curve) and basic segment validation; automation curves, gaps and containment; IR effect scoping | Tempo maths has no independent oracle. Weighted S-curve tempo segments are not tested. Overlapping or gapped segments are accepted untested (TEST-3) |
| `mix-dsl` | 37 | 0.00 s | Lexer (4), parser (3), compiler (9: templates, presets, tempo ramps, 4 decks, effect params, invalid scripts), patcher (7), song edits (14: move, trim, split, insert, replace, copy, paste, bounce) | Error positions; recursion and nesting depth (CORE-1, SEC-2); units (CORE-8); no fuzzing (TEST-14) |
| `mix-dsp` | 27 | 0.71 s → 0.07 s | EQ isolator, SVF and DJ filter, true-peak limiter, resamplers, Rubber Band stretch and start delay, risers, delay/reverb tails, graph summing, insert FX | Gate, saturator, flanger and roll are smoke-only. No reset, block-size or NaN properties (TEST-13) |
| `mix-analysis` | 17 + 2 integration | 0.63 s + 10.94 s → 0.66 s + 0.60 s | FLAC encode/decode/stream/cover art, peaks and bands, atomic cache writes and versioning, beat-grid refinement (7), analyser on two synthetic tracks | No real-music corpus; octave errors untested (TEST-16) |
| `mix-engine` | 27 + 2 integration | 8.37 s + 13.05 s → 1.93 s + 1.01 s | Renderer beat alignment, tempo ramps, mute/solo/click, live hot-reload, LRU, prefetch, loops, live setlist edits; library import and folders; locating moved files; CUE formatting; one end-to-end render | End-to-end assertions are weak (TEST-8). No golden audio (TEST-9). The player is tested only through its ring buffer |
| `mix-set` | 27 | 0.01 s | `.set` and `.trans` formats, store variants and defaults, grid overrides, live-edit lock rules, compile (6), import (2), editor workspace round trip (3) | Every fixture is 120 BPM. All three round-trip tests clear stem lanes. No import→compile check (TEST-6, TEST-7) |
| `mix-stems` | 1 (+1 ignored) | 0.00 s | Stem cache rejects mismatched entries | The ignored benchmark downloads 84 MB, needs a GPU and writes to `~/.cache` (TEST-11). Model download and verify are untested |
| `mix-cli` | 1 | 0.00 s | clap parsing; export path resolution | No command is ever executed |
| `mix-tauri` | 11 | **293.23 s** → 24.42 s | 3 `main.rs` helpers; 8 v2 flows through `FakeLibrary`: open, edit, save as variant, undo, resize, clips, fold renders, export, import, live edits | One test takes about 290 s (TEST-1). About 45 v1 commands are untested and untestable as written (TEST-10). No IPC (de)serialisation tests (TEST-4) |
| UI (`ui/tests`, `node --test`) | 31 | 0.11 s | All 15 `src/lib` modules (curves, effect ranges and placement, selection, deck layout, colours, waveform packing, labels, manipulator specs, setlist moves, stem isolation, library folders and columns) and the tutorials | 4 stores (2,424 lines, ~85 IPC calls), `ipc/client.ts` and 13 Svelte files (12,502 lines) have no tests (TEST-5). Tests are not type-checked (TEST-15) |
| **Total** | **164 Rust + 31 UI** | **328 s wall** → 48 s (including a 17 s incremental rebuild) | | |

## Summary of findings

| ID | Severity | Title | Location |
| :-- | :-- | :-- | :-- |
| TEST-1 | high | `mix-tauri`'s 293 s is one test that analyses and renders ~5 minutes of audio in a debug build | `crates/mix-tauri/src/v2.rs:1424-1447`, `:758-787`; `crates/mix-engine/src/service.rs:360`; `Cargo.toml` (no `[profile]`) |
| TEST-2 | high | Nothing runs the tests on a push; macOS never runs the Rust tests; the test job is not sandboxed | `.github/workflows/release.yml:3-8, 54, 66-74` |
| TEST-3 | high | Tempo maths is tested only for self-consistency; the overlapping-ramp bug (CORE-3) passes everything | `crates/mix-types/src/tempo.rs:61-88, 284-456` |
| TEST-4 | high | No IPC contract tests: 64 commands, 3 events and every DTO are mirrored by hand | `ui/src/ipc/client.ts`, `ui/src/ipc/types.ts:196-224, 371-394`; `crates/mix-tauri/src/main.rs:322-430, 2114-2179`; `v2.rs:543-555` |
| TEST-5 | high | UI stores and components: no tests and no runner that can run them | `ui/package.json:10`; `ui/src/stores/*.svelte.ts`; `ui/src/components/*.svelte` |
| TEST-6 | medium | Editor round-trip tests sidestep stem lanes, tempo cuts and differing tempos | `crates/mix-set/src/workspace.rs:593, 663, 735`; `transition.rs:474-494`; `compile.rs:596-608` |
| TEST-7 | medium | Import is not checked against what it imports (no import→compile equivalence) | `crates/mix-set/src/import.rs:445-561`; `crates/mix-tauri/src/v2.rs:1449-1468` |
| TEST-8 | medium | End-to-end render tests assert "not silent" and "file exists" | `crates/mix-engine/tests/end_to_end_mix.rs:132-156, 195`; `crates/mix-tauri/src/v2.rs:1441-1445` |
| TEST-9 | medium | No golden audio, and the renderer's oracle is the tempo map under test | `crates/mix-engine/src/renderer.rs:1795-1828, 1969-1983` |
| TEST-10 | medium | `main.rs` commands can't be tested without Tauri state and the real cache dir; their script edits are untested | `crates/mix-tauri/src/main.rs:450-460, 510-670, 781, 834, 1024, 1196, 1586-1642, 1696` |
| TEST-11 | medium | User-dir safety rests on convention; the ignored stems benchmark writes `~/.cache/djmixscripter` | `crates/mix-stems/src/engine.rs:320-358`; `crates/mix-tauri/src/main.rs:2063-2075`; `crates/mix-cli/src/main.rs:170-180` |
| TEST-12 | low | Temp dirs named by PID and removed only on success: leaked dirs on this machine | `crates/mix-tauri/src/v2.rs:1199-1200`; 20 tests using the same pattern; `v2.rs:1342` |
| TEST-13 | low | DSP effects: smoke tests with no assertions, and no reset or block-size properties | `crates/mix-dsp/src/insert_fx.rs:664-699, 771-780`; `crates/mix-engine/src/renderer.rs` tests |
| TEST-14 | medium | No fuzzing or generators for the three text formats; mutation alone does not find the known crashes | `crates/mix-dsl/src/parser.rs`, `compiler.rs`; `crates/mix-set/src/setlist.rs:77-146`, `transition.rs` |
| TEST-15 | low | UI tests are not type-checked, and need Node ≥ 22.6 without saying so | `ui/tsconfig.json:13`; `ui/package.json:10` |
| TEST-16 | low | The analyser is tested on two synthetic signals; octave errors are known but not pinned | `crates/mix-analysis/tests/flac_and_analysis.rs:40-190`; `crates/mix-analysis/src/beatgrid.rs` tests |

Counts: 5 high, 7 medium, 4 low.

---

## TEST-1: `mix-tauri`'s 293 s is one test that analyses and renders ~5 minutes of audio in a debug build

- **Severity**: high
- **Location**: `crates/mix-tauri/src/v2.rs:1424-1447` (the test), `:1428-1431` (fixtures), `:758-787` (`setlist_export_impl`); `crates/mix-engine/src/service.rs:360` (`load_or_analyze`); root `Cargo.toml` (no `[profile.*]`; see also MAINT-13)
- **What's wrong**: Ten of the eleven `mix-tauri` tests finish within about a second. `a_setlist_exports_to_flac_with_a_cue_sheet_and_tracklist` takes the remaining ~290 s, on a single core. Three causes stack up:
  1. **Real analysis.** The fixture writes three 128 s, 44.1 kHz tones (`v2.rs:1428-1431`). The test's analysis cache (`dir/cache`) is empty. `EngineService::load_script` calls `load_or_analyze` for each track (`service.rs:360`), so stratum-dsp runs its full beat and key analysis on 384 s of audio. In the first ~110 s, `sample` showed the time in stratum-dsp (STFTs, HPCP chroma, rustfft), claxon decoding and ebur128.
  2. **A 5-minute render with resampling.** Three 256-beat songs with 64-beat auto transitions make a 640-beat (320 s) set. The compiled set has no `sample_rate`, so it renders at the default 48 kHz (`mix-types/src/ir.rs:342`). Every 44.1 kHz source therefore goes through rubato's sinc resampler. During the render, `sample` showed rubato's sinc interpolation, with `core::slice::get_unchecked` UB-check frames on top: debug code.
  3. **Opt-level 0 everywhere.** There is no profile override, so rubato, rustfft, stratum-dsp, claxon, ebur128, libFLAC and the vendored Rubber Band C++ (compiled by `cc` at the package's `OPT_LEVEL`) all build unoptimised.

  Measured with `--config profile.dev.package.<crate>.opt-level=3`:

  | Configuration | Export test | Whole workspace |
  | :-- | --: | --: |
  | As is | ~290 s | 328 s wall |
  | 14 DSP dependency crates at opt-level 3 | 73.8 s | — |
  | The same, plus `mix-dsp`, `mix-analysis`, `mix-engine` at opt-level 3 | **23.9 s** | **47.6 s** wall (17 s of it rebuild); `flac_and_analysis` 10.9 → 0.6 s, `end_to_end_mix` 13.1 → 1.0 s, `mix-engine` unit 8.4 → 1.9 s |

  The test needs none of this length. It asserts the rendered duration within ±1 s of the view's total, three file names, two CUE strings and two tracklist lines (`v2.rs:1435-1445`).
- **Risk**: A 5–10 minute suite (CI runners are slower than this Mac) gets skipped locally and pushed without a run. Slow tests also hide flakiness and discourage adding more end-to-end tests, which this repo most needs.
- **Fix**:
  1. Profile (measured above). In the root `Cargo.toml`:
     ```toml
     # Test and dev builds: optimise the audio maths. Our other crates stay debuggable.
     [profile.dev.package]
     rubato = { opt-level = 3 }
     realfft = { opt-level = 3 }
     rustfft = { opt-level = 3 }
     stratum-dsp = { opt-level = 3 }
     claxon = { opt-level = 3 }
     ebur128 = { opt-level = 3 }
     libflac-sys = { opt-level = 3 }
     blake3 = { opt-level = 3 }
     num-complex = { opt-level = 3 }
     transpose = { opt-level = 3 }
     strength_reduce = { opt-level = 3 }
     primal-check = { opt-level = 3 }
     dasp_sample = { opt-level = 3 }
     dasp_frame = { opt-level = 3 }
     mix-dsp = { opt-level = 3 }       # also builds Rubber Band's C++ at -O3
     mix-analysis = { opt-level = 3 }
     mix-engine = { opt-level = 3 }
     ```
     MAINT-13's `[profile.dev.package."*"] opt-level = 3` is simpler, but it also optimises tauri, wgpu and burn, which makes cold builds much slower. I did not measure that variant.
  2. Fixture. Make the export test cheap even without the profile: 48 kHz sources (no resampling), songs of about 64 beats, and a pre-seeded analysis cache. A shared helper replaces the hand-written JSON at `v2.rs:1341-1350`:
     ```rust
     /// Writes the analysis the cache would hold for `flac`, so tests skip the analyser.
     fn seed_analysis(cache: &Path, flac: &Path, bpm: f64, frames: u64, sr: u32) {
         let hash = mix_analysis::fingerprint_file(flac).unwrap();
         let json = serde_json::json!({
             "analysis_version": mix_analysis::ANALYSIS_VERSION,
             "asset": { "id": "t", "path": flac, "title": null, "artist": null,
                        "duration_samples": frames, "sample_rate": sr, "integrated_lufs": -14.0,
                        "beatgrid": { "bpm": bpm, "first_downbeat_sec": 0.0, "time_signature": [4, 4],
                                      "key": null, "custom_beats_sec": null } },
             "peaks": { "samples_per_bucket": 512, "has_bands": false, "buckets": [] }
         });
         std::fs::create_dir_all(cache).unwrap();
         std::fs::write(cache.join(format!("{hash}.json")), json.to_string()).unwrap();
     }
     ```
     Let `setup()` take a song length. Derive the expected timestamps from `view.songs[i].start_sec` rather than the literal `00:01:36`.
  3. Keep one long, realistic export as `#[ignore = "slow: full-length export"]` and run it in a nightly job with `--include-ignored` (after TEST-11's fix, so ignored tests are safe to run).
  4. Optional: `cargo nextest` gives per-test timings and a `slow-timeout`, so the next slow test is noticed when it is added.
- **Effort**: S
- **Confidence**: confirmed (timings measured; phases seen with `sample` at about 110 s and 130 s into the run)

## TEST-2: Nothing runs the tests on a push; macOS never runs the Rust tests; the test job is not sandboxed

- **Severity**: high
- **Location**: `.github/workflows/release.yml:3-8` (triggers), `:54` (Node 20), `:66-70` (UI checks), `:72-74` (`cargo test`, Linux only)
- **What's wrong**: MAINT-1 covers why the release workflow cannot pass: it needs `ui/dist`, Node 20 cannot load `.ts` tests, and it runs only on tags. This finding is about what a test job should do. Today:
  - No workflow runs on `push` or `pull_request`. The 195 tests run only when someone runs them by hand.
  - `cargo test` runs on Linux only. macOS-specific code is never tested: the `cfg(target_os = "macos")` cache path and legacy switch (`main.rs:2063-2075`), the data dir (`mix-set/src/store.rs:17-18`), the Accelerate link (`mix-dsp/build.rs:23-25`), `open -R` (`v2.rs:825`), and the patched `block` crate. macOS is the primary platform here.
  - No step checks that tests stay out of the user's directories (TEST-11). No `cargo fmt --check` or `clippy`. No `--locked`.
  - On the release job, the UI steps run first (`:66-70`), so their failure means the Rust tests never run.
- **Risk**: Regressions land unseen, and platform-only breakage on either OS is found by users. A test that starts writing into the real data dir would go unnoticed.
- **Fix**: Add a `ci.yml` (MAINT-1 sketches the build steps). The test-specific parts:
  ```yaml
  on: [push, pull_request]
  jobs:
    test:
      strategy: { fail-fast: false, matrix: { os: [ubuntu-22.04, macos-14] } }
      runs-on: ${{ matrix.os }}
      steps:
        - uses: actions/checkout@v4
        - if: runner.os == 'Linux'
          run: sudo apt-get update && sudo apt-get install -y cmake libasound2-dev libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev libxdo-dev
        - uses: actions/setup-node@v4
          with: { node-version: 22, cache: npm, cache-dependency-path: ui/package-lock.json }
        - uses: dtolnay/rust-toolchain@stable
          with: { components: "clippy, rustfmt" }
        - uses: swatinem/rust-cache@v2
        - run: npm --prefix ui ci && npm --prefix ui run check && npm --prefix ui test && npm --prefix ui run build  # mix-tauri's tests need ui/dist
        - run: cargo fmt --all --check && cargo clippy --workspace --all-targets --locked
        - name: Rust tests with a throwaway HOME
          run: |
            SANDBOX="$RUNNER_TEMP/home"; mkdir -p "$SANDBOX"
            CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup" HOME="$SANDBOX" \
              XDG_CACHE_HOME= XDG_DATA_HOME= DJMIX_DATA_DIR= \
              cargo test --workspace --locked
            # Tests must not touch the user's folders: the sandbox HOME must still be empty.
            if [ -n "$(find "$SANDBOX" -mindepth 1 | head -1)" ]; then find "$SANDBOX"; exit 1; fi
  ```
  With TEST-1's profile, both legs should finish their tests in about a minute after the build. Add a nightly job that runs `--include-ignored` once TEST-11 has moved the stems benchmark behind an explicit opt-in.
- **Effort**: S
- **Confidence**: confirmed (workflow read; the Node 20 failure was not run here. It follows from Node's type-stripping history, as MAINT-1 explains)

## TEST-3: Tempo maths is tested only for self-consistency; the overlapping-ramp bug (CORE-3) passes everything

- **Severity**: high
- **Location**: `crates/mix-types/src/tempo.rs:61-88` (validation), `:284-456` (tests); `crates/mix-dsl/src/compiler.rs` tests
- **What's wrong**: The five tempo tests check that `seconds_to_beat(beat_to_seconds(b)) ≈ b`, that time is monotonic on one hand-built chain, and a few `bpm_at_beat` values. Only constant tempo is checked against an absolute answer (`:290-292`). Nothing compares the time the map gives to the integral of `60 / bpm` over the beats, the definition of the map. The `SCurveWeighted` tempo segment (`:126-146, 179-182`) appears in no tempo test. No test builds overlapping or gapped segments, and `from_segments` accepts both. Probes (scratchpad `tests-review-probe`, release build):
  - 1,200 random contiguous chains of 1–4 segments at 60–180 BPM, mixing linear, S-curve and weighted S-curve (tension 1–4). Compared with Simpson integration of `60 / bpm_at_beat`, the worst error was 4.4 µs (0.2 samples at 48 kHz), with no non-monotonic steps. Valid maps are accurate, so a property test can use a tight tolerance.
  - Overlap, through the DSL: `ramp tempo from 120 at 0b to 130 at 16b` plus `ramp tempo from 125 at 8b to 135 at 24b` compiles. Beat 4 lands at 1.98 s and beat 8 at 7.68 s: four beats at about 125 BPM take 5.7 s. Adding `set tempo = 140 at 8b` inside a ramp does the same.
  - Gap, through `from_segments`: segments 0–8 and 16–∞. Beat 12 maps to 5.96 s and beat 16 back to 4.00 s: time runs backwards.

  This is CORE-3. Every existing test passes with it.
- **Risk**: A tempo-map error shifts every later beat. Audio drifts off the grid, CUE times are wrong, and the live-edit lock checks use wrong seconds. Hand-checked examples cannot cover the space; the bug sat in a well-tested module.
- **Fix**: Add `proptest` as the workspace's first dev-dependency, and in `tempo.rs`:
  ```rust
  proptest! {
      #[test]
      fn time_is_the_integral_of_sixty_over_bpm(segs in contiguous_chain(1..5, 40.0..200.0)) {
          let tm = TempoMap::from_segments(segs.clone()).unwrap();
          let end = segs.last().unwrap().start_beat + 8.0;
          let (mut t, h) = (0.0, 1.0 / 256.0);
          let f = |b: f64| 60.0 / tm.bpm_at_beat(b);
          let mut b = 0.0;
          while b < end {
              t += h / 6.0 * (f(b) + 4.0 * f(b + h / 2.0) + f(b + h));
              b += h;
              prop_assert!((tm.beat_to_seconds(b) - t).abs() < 1e-5);             // < 0.5 sample
              prop_assert!((tm.seconds_to_beat(tm.beat_to_seconds(b)) - b).abs() < 1e-6);
          }
      }
      #[test]
      fn overlapping_or_gapped_segments_are_rejected(segs in broken_chain()) {
          prop_assert!(TempoMap::from_segments(segs).is_err());   // or normalised: pick one and pin it
      }
  }
  ```
  Then, one level up in `mix-dsl`: for any script that combines `ramp tempo` and `set tempo` statements (generated), `compile_script` either errors or yields a map whose `beat_to_seconds` is strictly increasing. That test would have caught the GUI's "add tempo point" path in CORE-3.
- **Effort**: S
- **Confidence**: confirmed (probes run; numbers above)

## TEST-4: No IPC contract tests: 64 commands, 3 events and every DTO are mirrored by hand

- **Severity**: high
- **Location**: `ui/src/ipc/client.ts` (64 `invoke` names); `crates/mix-tauri/src/main.rs:2114-2179` (`generate_handler!`); `ui/src/ipc/types.ts:196-224` (`AstPatchPayload`), `:371-394` (`SetlistView`, `SetlistEdit`); `crates/mix-tauri/src/main.rs:322-430` (`RenderOptionsDto`, `AstPatchDto`); `crates/mix-tauri/src/v2.rs:138-232, 543-555` (views, `SetlistEdit`)
- **What's wrong**: The UI and the backend agree on four things that no test checks:
  1. Command names.
  2. Argument names: Tauri maps camelCase to snake_case, so `placementIds` must match `placement_ids`.
  3. The JSON shape of every payload. `#[serde(tag = "kind", rename_all = "snake_case")]` on `SetlistEdit`; `#[serde(tag = "kind")]` with PascalCase variants on `AstPatchDto`.
  4. Event names (`library-updated`, `project-updated`, `setlist-export-progress`).

  Today all four agree. I diffed them: 64 names on each side, 3 events on each side. But the v2 tests build `SetlistEdit` values in Rust (`v2.rs:1227, 1287, 1481`) and never deserialise what the UI sends. Nothing serialises `SetlistView` and compares it with `types.ts`. `AstPatchPayload` makes every field optional, so `svelte-check` cannot catch a missing `anchor` or a misspelled `beat_is_after`. Renaming one Rust parameter compiles on both sides and fails only at run time, as a rejected `invoke`.
- **Risk**: A rename or a serde attribute change breaks one button in production, with no compile error and no failing test. This app has 64 such seams, and both other reviews describe the contract as hand-mirrored (ARCH-7, MAINT-5).
- **Fix**, cheapest first:
  1. A Node test that reads the Rust sources. About 40 lines, no new dependencies:
     ```ts
     // ui/tests/ipcContract.test.ts
     const rust = ['main.rs', 'v2.rs'].map((f) => readFileSync(`../crates/mix-tauri/src/${f}`, 'utf8')).join('\n');
     const client = readFileSync('src/ipc/client.ts', 'utf8');
     const registered = rust.match(/generate_handler!\[([\s\S]*?)\]/)![1]
       .split(',').map((s) => s.trim().replace(/^v2::/, '')).filter(Boolean);
     const snake = (s: string) => s.replace(/[A-Z]/g, (c) => '_' + c.toLowerCase());
     test('every invoke names a registered command with its parameters', () => {
       for (const [, name, args = ''] of client.matchAll(/invoke\('(\w+)'(?:,\s*\{([^}]*)\})?/g)) {
         assert.ok(registered.includes(name), `${name} is not registered`);
         const sig = rust.match(new RegExp(`fn ${name}\\s*\\(([\\s\\S]*?)\\)\\s*->`))![1];
         const params = [...sig.matchAll(/(\w+):\s*([^,]+)/g)]
           .filter(([, , ty]) => !/State<|AppHandle|Window/.test(ty)).map(([, p]) => p);
         const keys = args.split(',').map((k) => k.split(':')[0].trim()).filter(Boolean).map(snake);
         assert.deepEqual(keys.sort(), params.sort(), name);
       }
     });
     test('every listened event is emitted', () => { /* same idea: emit("…") vs listen('…') */ });
     ```
  2. JSON fixtures shared by both sides, in `ui/tests/fixtures/ipc/`: one file per `SetlistEdit` kind, per `AstPatchPayload` kind, per `OrganizeAction`, and a `RenderOptions`. A Rust test deserialises each one into its DTO. A TS test types each one with `satisfies SetlistEdit` (needs TEST-15). A third test serialises a real `SetlistView` (from the v2 `setup()`) and compares its key paths with `setlist_view.keys.json`, which the TS side also checks against its interface.
  3. Longer term, generate `types.ts` from the Rust types (`tauri-specta` or `ts-rs`). That removes the drift instead of detecting it.
- **Effort**: S for (1); M for (2); M–L for (3)
- **Confidence**: confirmed (names and events diffed; no test deserialises a DTO)

## TEST-5: UI stores and components: no tests and no runner that can run them

- **Severity**: high
- **Location**: `ui/package.json:10` (`node --test tests/*.test.ts`); `ui/src/stores/setlist.svelte.ts` (564 lines, 20 IPC calls; view switching `:58-141`, `show` `:84-122`, `load` `:308`, `stopTransition` `:480`); `ui/src/stores/project.svelte.ts` (1,500 lines, 64 IPC calls, cursor timer `:1472`); `library.svelte.ts`, `ui.svelte.ts`; 13 `.svelte` files totalling 12,502 lines
- **What's wrong**: All 31 UI tests import plain `.ts` modules from `src/lib` and `src/tutorials`. The stores use Svelte 5 runes (`$state`) in `.svelte.ts` files. Plain Node cannot run those without the Svelte compiler, so `node --test` cannot import a store, let alone a component. The riskiest UI logic is therefore untested: the three-view state machine (`setView`/`show`, keeping and restoring the editor's undo history, stopping playback when leaving the editor), every async flow (busy and error states, out-of-order responses), and the components. The UI reviewer's high findings are all in this untested code: UI-2 (the edited transition follows you to another setlist), UI-3 (overlapping edits; stale responses win), UI-4 (stale ids) and UI-5 (opening another transition drops edits). `@tauri-apps/api/mocks` (`mockIPC`) is already installed and unused.
- **Risk**: Regressions in navigation, undo and async ordering. These are the bugs users meet first, and they are invisible to the Rust suite.
- **Fix**: Add Vitest beside `node --test` (or move the existing tests over; `node:assert` works under Vitest):
  ```ts
  // ui/vitest.config.ts
  import { svelte } from '@sveltejs/vite-plugin-svelte';
  export default { plugins: [svelte()], test: { environment: 'happy-dom', include: ['tests/**/*.spec.ts'] } };

  // ui/tests/setlistStore.spec.ts
  import { mockIPC, clearMocks } from '@tauri-apps/api/mocks';
  beforeEach(() => { calls = []; mockIPC((cmd, args) => { calls.push(cmd); return backend[cmd]?.(args); }); });
  afterEach(clearMocks);

  test('opening the Transition view stops the set, loads the workspace and restores its undo history', async () => {
    await setlistStore.open('/t.set');                       // backend.setlist_open → fixture view with editing
    projectStore.undoStack = ['a']; setlistStore.show('set'); await tick();
    await setlistStore.show('transition');
    expect(calls).toContain('stop_playback');
    expect(calls).toContain('open_project');
    expect(projectStore.undoStack).toEqual(['a']);
  });

  test('a slow response for an older edit does not overwrite a newer one', async () => { /* UI-3 */ });
  ```
  Then component tests with `@testing-library/svelte` for `SetlistView` (joint kinds and choices, disabled states, rename and delete aimed at the right transition, UI-12) and `SetlistBar` (cleared number fields, UI-7). `TimelineCanvas` is better served by moving its pure logic into `src/lib` and testing that (ARCH-11).
- **Effort**: M (runner and first store tests); L (components)
- **Confidence**: confirmed

## TEST-6: Editor round-trip tests sidestep stem lanes, tempo cuts and differing tempos

- **Severity**: medium
- **Location**: `crates/mix-set/src/workspace.rs:593, 663, 735` (`saved.stems.clear()` in all three round-trip tests); `crates/mix-set/src/transition.rs:474-494` (`sample()`: 120 BPM, one S-curve tempo change over 0–16); `crates/mix-set/src/compile.rs:596-608` (every library song 120 BPM, downbeat 0)
- **What's wrong**: The round-trip tests are good in kind: `transition_workspace` → `read_workspace` → `same_as(&saved)`. But every one deletes the stem lanes first. All of them use 120 BPM on both sides, the same S-curve tempo change, and no comments in effects. Rerunning the round-trip test with the variations (probe `ws`):

  | Variation | `same_as` |
  | :-- | :-- |
  | As in the unit test | true |
  | Stem lane kept (`stem to vocals { set fader = 0% at 0b }`) | **false**: it comes back as `set stem.vocals = 0% at 0b` in the `to` block (CORE-14) |
  | A 120 BPM, B 128 BPM | true |
  | Downbeats 0.337 s | true |
  | `master_bpm = 124` | true |

  Variations that the core reviewer reproduced, and that no test covers: a tempo cut or a same-tempo pair comes back as a full-length S-curve (CORE-2); a transition `fx` equal to the setlist's is dropped (CORE-12); a comment inside a multi-line effect corrupts the `.trans` (CORE-5).
- **Risk**: Each save from the editor silently rewrites the user's transition. These are the bugs a round-trip test exists to catch, and the fixtures were picked so that it can't.
- **Fix**: Turn the round trip into a table-driven test over a matrix, and keep stems in `sample()`:
  ```rust
  #[test]
  fn every_kind_of_transition_survives_the_editor() {
      for case in [
          Case::default(),
          Case { stems: true, ..Default::default() },
          Case { bpm: (120.0, 128.0), ..Default::default() },
          Case { tempo: TempoChange { start: 8.0, end: 8.0, curve: TempoCurve::Linear }, ..Default::default() }, // cut
          Case { bpm: (124.0, 124.0), tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::Linear }, ..Default::default() },
          Case { fx_equal_to_setlist: true, ..Default::default() },
          Case { effect_with_comment: true, ..Default::default() },
          Case { entry: -6.0, downbeat: 0.337, master_bpm: Some(126.0), ..Default::default() },
      ] {
          let (saved, set, songs) = case.build();
          let src = transition_workspace(&set, &compile_setlist(&set, &store_with(&saved), &songs).unwrap(), 0, &songs, &no_media).unwrap();
          let back = read_workspace(&src, &saved, &set.fx, &songs, &files()).unwrap();
          assert!(back.transition.same_as(&saved), "{case:?}\n{}\n---\n{}", saved.to_text(), back.transition.to_text());
          assert!(Transition::parse(&back.transition.to_text()).is_ok());
      }
  }
  ```
  Once this exists, convert it to a `proptest` generator over the same fields. If a normalisation (lane → `stem.*`) is intended, compare by compiled automation instead of text, and pin that with its own test.
- **Effort**: M
- **Confidence**: confirmed (probe run for the stems and tempo rows; the CORE items are cited from review 02)

## TEST-7: Import is not checked against what it imports (no import→compile equivalence)

- **Severity**: medium
- **Location**: `crates/mix-set/src/import.rs:445-561` (2 tests); `crates/mix-tauri/src/v2.rs:1449-1468`
- **What's wrong**: The import tests assert the fields of the transitions they produce (`exit`, `entry`, `length`, effect strings). They never check the one property that matters to the user: the imported setlist plays like the v1 mix it came from. There is a natural oracle that no test uses. Compile the imported setlist with `compile_setlist`, compile the original with `compile_script`, and compare each song's placement and the tempo at each song's body. `renderer.rs:1157-1180` already has `plays_the_same` and `tempo_continues`, built for the live-edit test.
- **Risk**: Users import their existing v1 mixes once, and rarely check them beat by beat. A drift of a few beats in where B enters, or a lost tempo ramp, slips through tests that only check intermediate values.
- **Fix**:
  ```rust
  #[test]
  fn an_imported_mix_places_its_songs_where_the_mix_did() {
      for src in [MIX, COMBINED, fixture("examples/TechHouseSpotifyMix.mix")] {
          let v1 = compile_script(&parse_script(src).unwrap(), &assets()).unwrap();
          let imported = import_mix(src, "t", &mut find).unwrap();
          let store = TransitionStore::in_memory(imported.transitions.clone());
          let v2 = compiles_in_v1(&compile_setlist(&imported.setlist, &store, &with_grids(&imported.grids)).unwrap().script);
          for p in v1.placements.iter().filter(|p| !is_rendered(&p.track_id)) {
              let q = v2.placements.iter().find(|q| q.track_id == p.track_id && overlaps(p, q)).expect("song kept");
              assert!((v1.tempo_map.beat_to_seconds(p.set_start_beat) - v2.tempo_map.beat_to_seconds(q.set_start_beat)).abs() < 0.005);
          }
      }
  }
  ```
  Expect differences where import deliberately drops things (the notes). Assert those are reported in `imported.notes`.
- **Effort**: M
- **Confidence**: likely (the gap is confirmed; whether such a test fails today was not run)

## TEST-8: End-to-end render tests assert "not silent" and "file exists"

- **Severity**: medium
- **Location**: `crates/mix-engine/tests/end_to_end_mix.rs:132-136` (peak > 0.01 and ≤ −1 dBTP), `:141` (`slice_flac.exists()`), `:155-156` (CUE contains `TRACK 01/02`), `:195` (mixed sample rates: `peak > 0.01` only); `crates/mix-tauri/src/v2.rs:1441` (duration ±1 s)
- **What's wrong**: The two whole-pipeline tests (script → engine → FLAC) check almost nothing about the audio:
  - The full render sets `target_lufs = -14.0` (`:49`), and loudness is never measured.
  - The rendered length is not checked. The 3–8 s slice is checked only for existence.
  - The CUE test checks two track headers, not their `INDEX` times.
  - `mixes_mismatched_sample_rates_44100_and_48000_into_48000` would pass if the 44.1 kHz track played 9 % fast or slow, or not at all (the 48 kHz track alone gives the peak).

  The renderer's unit tests do check alignment carefully (`renderer.rs:1795-1828`). But the paths only the end-to-end test exercises (`EngineService`, FLAC I/O, the loudness stage, metadata export) are effectively unchecked.
- **Risk**: A wrong resampling ratio, a broken loudness normaliser, an off-by-a-block slice or wrong CUE times all pass.
- **Fix**: In the same tests:
  ```rust
  assert_eq!(rendered.left.len(), expected_frames(&snap, 48_000));
  let lufs = mix_dsp::measure_integrated_lufs(48_000, &rendered.left, &rendered.right).unwrap();
  assert!((lufs - (-14.0)).abs() < 0.5, "{lufs} LUFS");
  // Mixed rates: each track's 110 / 220 Hz pulse stays at its pitch, and its beats stay on the grid.
  assert!((dominant_hz(&rendered.left[deck_a_only]) - 110.0).abs() < 2.0);
  for beat in [0.0, 4.0, 8.0] { assert_onset_near(&rendered.left, tm.beat_to_sample(beat, 48_000), 48); }
  // CUE: INDEX 01 for track 2 equals the placement's start, in CD frames.
  assert!(cue_text.contains(&format!("INDEX 01 {}", format_cue_timestamp(tm.beat_to_seconds(p2.set_start_beat)))));
  let slice = read_flac_info(&slice_flac).unwrap();
  assert_eq!(slice.total_samples, Some(((8.0 - 3.0) * 48_000.0) as u64));
  ```
  Lift `find_onset_near` out of the renderer tests (`renderer.rs:1787-1793, 1961-1967`) into a small `test_support` module shared by both crates.
- **Effort**: S
- **Confidence**: confirmed

## TEST-9: No golden audio, and the renderer's oracle is the tempo map under test

- **Severity**: medium
- **Location**: `crates/mix-engine/src/renderer.rs:1795-1828, 1969-1983` (expected onsets from `mix.tempo_map.beat_to_sample`); no golden files anywhere in the repo
- **What's wrong**: The alignment tests compute where a beat should land with the same `TempoMap` the renderer uses. That catches renderer bugs relative to the map, not map bugs (TEST-3). No test pins the output of a known mix: its loudness envelope, onsets, spectrum balance or length. An unintended audible change therefore passes, as long as the beats still line up and the output is not silent. Examples: a filter curve, crossfade law, limiter release, riser level, a Rubber Band setting, or PERF-8's ratio-1.0 bypass done wrong.
- **Risk**: Sound changes ship unnoticed. For a DJ tool, "it sounds different" is a regression.
- **Fix**: A small golden-fingerprint harness, not bit-exact WAVs. Float results differ between ARM (fused multiply-add) and x86, so bit-exact goldens fail across the CI matrix:
  ```rust
  #[derive(Serialize, Deserialize)]
  struct Fingerprint { frames: usize, rms_db_50ms: Vec<f32>, onsets: Vec<usize>, lufs: f64, band_db: [f32; 3] }
  fn check_golden(name: &str, audio: &RenderedAudio) {
      let got = Fingerprint::of(audio);
      let path = format!("tests/golden/{name}.json");
      if std::env::var_os("UPDATE_GOLDEN").is_some() { return write_json(&path, &got); }
      let want: Fingerprint = read_json(&path);
      assert_eq!(got.frames, want.frames);
      assert!(zip(&got.onsets, &want.onsets).all(|(a, b)| a.abs_diff(*b) <= 2));
      assert!(zip(&got.rms_db_50ms, &want.rms_db_50ms).all(|(a, b)| (a - b).abs() < 0.2));
      assert!((got.lufs - want.lufs).abs() < 0.1);
  }
  ```
  Start with three short synthetic mixes (48 kHz, 8–16 bars): a beatmatched EQ swap with a tempo ramp; a filter, echo and riser transition; and stems with key-lock at ratio ≠ 1. With TEST-1's profile each renders in well under a second. Review changes to the golden files like code.
- **Effort**: M
- **Confidence**: confirmed

## TEST-10: `main.rs` commands can't be tested without Tauri state and the real cache dir; their script edits are untested

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:510-544` (`set_echo_time`), `:547-620` (`set_fx_default`), `:623-662` (`patch_deck_count_in_text`), `:1196-1268` (`update_set_tempo`), `:1696` (`loop_song_region`), `:1488` (`combine_split_placements`), `:1989` (`sanitize_export_name`); `default_cache_dir()` called directly at `:451, 781, 834, 1024, 1586, 1614, 1642`
- **What's wrong**: `v2.rs` was made testable through `AppAccess` and `V2State::with_dir`, and its 8 tests show that works. `main.rs` was not. Its ~45 commands take `State<'_, AppState>` and reach `default_cache_dir()` directly, and most hold their script surgery inline. So `set_echo_time` and `set_fx_default` (two copies of the same "patch a key in the `set` block" logic) and `update_set_tempo` cannot be called from a test. `patch_deck_count_in_text` is a pure function and is untested anyway. Only three helpers have tests (`main.rs:2189-2351`). The command bodies also write to the real cache (`save_last_project`, `:454-460`). Any test written against them today would touch the user's folders (TEST-11).
- **Risk**: The edits behind the console's effect settings, deck count, tempo mode and master BPM can break the script (an unparseable `set` block, a duplicated key) with no failing test. ARCH-4 and MAINT-4 note that these paths diverge from the DSL's own rules.
- **Fix**:
  1. Extract each edit as `fn(text: &str, …) -> Result<String, String>` (as `build_add_song_script` already is) and test each one: the key present, absent, and no `set` block; the result reparses; and compiling it yields the value.
  2. Add one table test that every key in `set_fx_default`'s list is accepted by the DSL at both ends of its range. A scratch probe confirms all 29 keys compile today, so this test is green from day one and catches drift (MAINT-4).
  3. Put the v1 commands behind the same `AppAccess`-style trait with an injected cache dir. Then add a `FakeEngine` test for one command per family: move, trim, split and combine, bounce, loop.
- **Effort**: M
- **Confidence**: confirmed

## TEST-11: User-dir safety rests on convention; the ignored stems benchmark writes `~/.cache/djmixscripter`

- **Severity**: medium
- **Location**: `crates/mix-stems/src/engine.rs:320-358`; `crates/mix-stems/src/model.rs:16-36`; `crates/mix-tauri/src/main.rs:2063-2075`; `crates/mix-cli/src/main.rs:170-180`; `crates/mix-set/src/store.rs:12-24`; `crates/mix-tauri/src/v2.rs:109-111`
- **What's wrong**: Today no test writes to the user's folders. I read every test and checked modification times after each run (see the verdict). The tests stay out of the user's folders by convention, not by any guard:
  - `benchmark_htdemucs_wgpu_separation` (`#[ignore]`) hard-codes `$HOME/.cache/djmixscripter` as its cache root (`engine.rs:328-329`). It downloads 84 MB of weights into `models/` there (`model.rs:20-36`) and runs on the GPU. `cargo test -- --include-ignored`, a common way to run "all the tests", does all three. On macOS, merely creating that folder switches the app and the CLI to the "legacy" cache (`main.rs:2066-2069`, `mix-cli/src/main.rs:173-176`). The app then stops seeing its library index in `~/Library/Caches/com.djmixscripter.studio`. That is MAINT-8's hazard, triggered by a test.
  - `V2State::new()` and `mix_set::default_data_dir()` resolve the real data dir, and every `main.rs` command calls `default_cache_dir()`. A future test that uses either writes there, and nothing fails.
- **Risk**: One `--include-ignored` run, or one new test, mutates a developer's real library, and on macOS can hide it.
- **Fix**:
  - In the benchmark, use a temp cache root, or `DJMIX_STEMS_TEST_CACHE` if the point is to reuse downloaded weights. Gate it on an explicit `DJMIX_GPU_TESTS=1` as well as `#[ignore]`, so a nightly `--include-ignored` job stays offline.
  - Add a `DJMIX_CACHE_DIR` override to both copies of `default_cache_dir`, mirroring `DJMIX_DATA_DIR`.
  - Guard in the binary crate: `#[cfg(test)] fn default_cache_dir() -> PathBuf { panic!("tests must pass a cache dir") }`. Within the library crates, keep `default_data_dir` out of every test path; TEST-2's sandboxed HOME catches what slips through.
- **Effort**: S
- **Confidence**: confirmed (code read; the ignored test was deliberately not run)

## TEST-12: Temp dirs named by PID and removed only on success: leaked dirs on this machine

- **Severity**: low
- **Location**: `crates/mix-tauri/src/v2.rs:1199-1200, 1244, …`; the same `temp_dir().join(format!("…_{}", process::id()))` + trailing `remove_dir_all` pattern in 17 other places (`mix-set/src/store.rs:254`, `grids.rs:143`, `mix-analysis/src/cache.rs:121, 157, 176`, `flac_io.rs:498, 539, 592`, `mix-engine/src/renderer.rs:2267, 2344`, `library.rs:692, 756`, `locate.rs:143`, `metadata.rs:133`, `service.rs:506`, `art.rs:115`, `mix-stems/src/cache.rs:156`); hard-coded `"analysis_version": 2` at `v2.rs:1342`
- **What's wrong**: Cleanup runs only if the test reaches its last line, so a failed or killed test leaves its folder. `$TMPDIR` on this machine holds `djmix-v2-live-47720`, `djmix-v2-resize-82462`, `djmix-v2-tempo-50958` and `djms_loop_start_76253` from earlier failed runs, plus a 23 MB `djmix-v2-export-25174` from a run I stopped. Each test's name is unique within its binary, so there are no collisions today. But two runs of the same binary in one PID namespace, such as containers where the test binary is often PID 1, share paths. The workspace has no dev-dependencies at all. The hand-written analysis JSON pins `analysis_version` to 2: after a version bump, the entry is silently ignored and the test starts running the analyser (TEST-1's cost) instead of failing.
- **Risk**: Disk litter, rare cross-run interference, and a test that gets silently slower after an analyser change.
- **Fix**: `tempfile = "3"` as a dev-dependency. `let dir = tempfile::Builder::new().prefix("djmix-v2-").tempdir()?;` is unique and removed on drop, even on panic. Use `mix_analysis::ANALYSIS_VERSION` in fixtures (the `seed_analysis` helper in TEST-1).
- **Effort**: S
- **Confidence**: confirmed

## TEST-13: DSP effects: smoke tests with no assertions, and no reset or block-size properties

- **Severity**: low
- **Location**: `crates/mix-dsp/src/insert_fx.rs:664-699` (gate, saturator, flanger and roll processed, nothing asserted; only the bitcrusher is checked), `:771-772` (phaser: output is finite), `:779` (chorus: some sample > 0.01); renderer tests (no `block_size` variation)
- **What's wrong**: Several effects are "tested" only in that `process` doesn't panic. No test checks properties that hold for every effect and catch most real DSP bugs:
  - after `reset()`, the output equals a fresh instance's;
  - at mix 0, the output is the dry input, bit-exact;
  - extreme parameters give finite output (AUD-17: no NaN or denormal hygiene);
  - the output is the same whether a buffer is processed as one block of 1,024 or as blocks of 512 + 512, or 1,000 + 24.

  The renderer has the same gap: no test renders a mix at two `block_size`s and compares.
- **Risk**: State leaks after `reset` (a tail bleeding into the next song), block-boundary clicks, and NaN poisoning a feedback path all pass.
- **Fix**: One generic table test over every insert effect and bus:
  ```rust
  fn effects() -> Vec<(&'static str, Box<dyn FnMut() -> Box<dyn TestFx>>)> { /* gate, crush, sat, flanger, roll, phaser, chorus, duck, autopan, tremolo, delay, reverb */ }
  #[test]
  fn every_effect_is_block_size_invariant_resettable_and_finite() {
      for (name, mut make) in effects() {
          let input = noise_and_sine(4_096);
          let whole = run(make(), &input, &[4_096]);
          assert_close(&whole, &run(make(), &input, &[1_000, 24, 512, 2_560]), 1e-9, name);
          let mut fx = make(); run_into(&mut fx, &input); fx.reset();
          assert_close(&whole, &run_boxed(fx, &input), 0.0, name);
          assert!(run(make_extreme(name), &input, &[4_096]).iter().all(|v| v.is_finite()), "{name}");
      }
  }
  ```
  Add a renderer test: the same short mix at `block_size` 512 and 333 gives the same samples (apart from the documented limiter look-ahead).
- **Effort**: S–M
- **Confidence**: confirmed

## TEST-14: No fuzzing or generators for the three text formats; mutation alone does not find the known crashes

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/parser.rs`, `compiler.rs` (`.mix`); `crates/mix-set/src/setlist.rs:77-146` (`.set`); `crates/mix-set/src/transition.rs` (`.trans`)
- **What's wrong**: The app reads three user-editable text formats. Their tests are hand-written examples (the parser has 3). A scratch probe ran 20,000 random character mutations of a valid `.mix` (parse + compile) and 20,000 of a valid `.set`. It found **no panics**. `.set` round trips held for awkward names (quotes, backslashes, newlines, `}`, `#`, CJK). That is good news about robustness to typos. But the crashes the other reviewers found are structural: recursive templates overflow the stack (CORE-1), deep nesting does too (SEC-2), and template expansion is exponential (SEC-4). A character mutator does not reach them. A grammar-aware generator would, within seconds.
- **Risk**: A shared or imported file crashes or hangs the app, and on macOS the app reopens the last setlist on launch (SEC-3).
- **Fix**:
  - `proptest` generators that build scripts from the grammar (templates calling templates, nested expressions, `at` blocks inside song blocks), with properties: "`parse` then `compile` returns `Ok` or `Err` within N ms and never panics", and "`Setlist::parse(set.to_text()) == set`" for generated setlists (the same for `Transition`).
  - A `cargo fuzz` target per format, seeded with `examples/*.mix` and `*.set` and a token dictionary, run nightly.
  - Regression tests that pin CORE-1, SEC-2 and SEC-4 once they are fixed, with a timeout around compile.
- **Effort**: M
- **Confidence**: confirmed (probe run: 0 panics in 40,000 mutated inputs; the structural crashes are cited from reviews 02 and 06)

## TEST-15: UI tests are not type-checked, and need Node ≥ 22.6 without saying so

- **Severity**: low
- **Location**: `ui/tsconfig.json:13` (`"include": ["src/**/*.ts", "src/**/*.svelte"]`); `ui/package.json:10`
- **What's wrong**: `npm run check` (`svelte-check`) covers only `src/`. Node's type stripping removes types without checking them. So a test fixture that no longer matches `LibraryEntry` or `SetlistView` (`ui/tests/libraryColumns.test.ts:4`) still runs. The TS side of a contract test (TEST-4) would then check nothing. The runner also needs Node ≥ 22.6 (≥ 22.18 or 23.6 without a flag). `package.json` declares no `engines`, and CI pins 20 (MAINT-1, MAINT-2).
- **Risk**: Fixtures drift from the types they claim to mirror; a contributor on Node 20 gets a confusing failure.
- **Fix**: Add `"tests/**/*.ts"` to `include` (or add a `tsconfig.test.json` that `check` also runs), add `"engines": { "node": ">=22.18" }` and an `.nvmrc`.
- **Effort**: S
- **Confidence**: confirmed

## TEST-16: The analyser is tested on two synthetic signals; octave errors are known but not pinned

- **Severity**: low
- **Location**: `crates/mix-analysis/tests/flac_and_analysis.rs:40-190`; `crates/mix-analysis/src/beatgrid.rs` (7 tests on generated onset lists)
- **What's wrong**: BPM and downbeat detection drive every placement, yet they are tested only on a 128 BPM click track and one generated 140 BPM "dance" track. Half- and double-time material, 85 vs 170 BPM drum and bass, swing, live-drummer drift and a quiet intro longer than 8 bars are untested. The project's own notes record octave errors as unhandled. No `#[ignore]` test documents the case, so a fix can't be verified and a regression in the cases that work can't be seen.
- **Risk**: Analyser changes trade one genre's accuracy for another's, unnoticed.
- **Fix**: Add generated fixtures for half- and double-time patterns (kick on 1 and 3 with hats at double rate), a 174 BPM break, and a 6 % tempo drift. Mark the known failures `#[ignore = "known: octave error"]`. Keep a small, licence-clean corpus of 10–20 s clips with hand-annotated BPM and first downbeat, and an accuracy threshold test (for example, ≥ 90 % within ±0.5 BPM and ±10 ms). Run it nightly if it is slow.
- **Effort**: M
- **Confidence**: confirmed (gap); likely (that real material fails, per the project notes)

---

## Prioritized test plan

Ordered by value per effort. Effort assumes TEST-1's profile is in place, so new audio tests cost seconds.

| # | Change | Effort | What it would catch |
| --: | :-- | :-- | :-- |
| 1 | **DSP profile** in `Cargo.toml` (TEST-1). Measured: export test 290 → 24 s, workspace 328 → 48 s wall | S | Nothing by itself; it makes everything below cheap enough to run on every push |
| 2 | **Slim the export test**: 48 kHz, ~64-beat songs, `seed_analysis` helper using `ANALYSIS_VERSION`; keep a long export as `#[ignore]` (TEST-1, TEST-12) | S | The same as today, in ~1 s; a stale fixture after an analyser bump fails instead of silently slowing down |
| 3 | **CI test job** on push and PR, macOS + Linux, Node 22, `ui/dist` built first, `fmt` + `clippy` + `cargo test --locked` with a sandboxed `HOME` and an "empty sandbox" check (TEST-2) | S | Platform-only breakage (cache paths, Accelerate, `open -R`); any test that writes to the user's folders; unformatted or warning-laden code |
| 4 | **Tempo-map property tests**: integral oracle, round trip, monotonicity, rejecting overlaps and gaps; a DSL-level "tempo statements give a monotonic map" property (TEST-3) | S | CORE-3 (overlapping ramps, including the GUI's "add tempo point"); any integration or LUT error > 0.5 sample |
| 5 | **IPC name and argument contract test** in Node, reading `generate_handler!`, the command signatures and `emit`/`listen` (TEST-4.1) | S | A renamed command, argument or event: today a run-time-only failure |
| 6 | **Test isolation**: `tempfile`; `DJMIX_CACHE_DIR`; a `#[cfg(test)]` panic in `default_cache_dir`; the stems benchmark on a temp root behind `DJMIX_GPU_TESTS` (TEST-11, TEST-12) | S | Tests mutating the real library; the macOS legacy-cache switch; leaked temp dirs |
| 7 | **Stronger end-to-end assertions**: exact length, LUFS ±0.5, onset alignment, pitch of each source at mixed rates, CUE `INDEX` values, slice length (TEST-8) | S | Wrong resampling ratio, a broken loudness stage, slice off-by-block, wrong CUE times |
| 8 | **Editor round-trip matrix**: stems, tempo cut, Linear curve, BPM pairs, `fx` equal to the setlist's, comments, master BPM (TEST-6) | M | CORE-2, CORE-5, CORE-12, CORE-14, and the next lossy-save bug |
| 9 | **IPC JSON fixtures shared by Rust and TS**: every `SetlistEdit` / `AstPatchPayload` / `OrganizeAction` kind deserialised in Rust; `SetlistView` key paths compared both ways; tests type-checked (TEST-4.2, TEST-15) | M | serde tag or rename drift; TS interfaces that no longer match the payload |
| 10 | **Vitest + `mockIPC` store tests** for `setlistStore`: view switching, undo-history restore, stop-on-leave, out-of-order responses, error and busy states (TEST-5) | M | UI-2, UI-3, UI-5, UI-14, UI-15 and regressions in the three-view state machine |
| 11 | **Import → compile equivalence** over the unit fixtures and `examples/*.mix` (TEST-7) | M | Imported setlists that place or time songs differently from the v1 mix |
| 12 | **Extract and test `main.rs` script edits**; "every effect key compiles at both ends of its range" (TEST-10) | M | Broken `set` blocks from the console, deck-count and tempo-mode edits; drift between the three range tables (MAINT-4) |
| 13 | **DSP effect property suite** and renderer block-size invariance (TEST-13) | S–M | State leaking after `reset`, block-boundary errors, NaN or Inf in feedback paths (AUD-17) |
| 14 | **Golden audio fingerprints** for three short mixes, with `UPDATE_GOLDEN=1` (TEST-9) | M | Any unintended audible change in filters, crossfades, limiter, risers, stems or key-lock |
| 15 | **Grammar-aware generators and `cargo fuzz`** for `.mix`, `.set`, `.trans`, with compile timeouts (TEST-14) | M | CORE-1, SEC-2, SEC-4 and the next crash or hang from a shared file |

Later, as effort allows: component tests for `SetlistView` and `SetlistBar` (UI-7, UI-12), generated TS types (`tauri-specta`), an analyser accuracy corpus (TEST-16), and executing `djmix` subcommands in a test with a temp `HOME` (the CLI's commands are never run today).
