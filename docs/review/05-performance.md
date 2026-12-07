# Performance and efficiency review

**Verdict.** At realistic sizes the hot audio loops are not the problem: playback DSP takes about 1% of a core and Rubber Band about 3% per playing deck. Memory and repeated work around edits are the problem. One edit after the first Play can decode and pin gigabytes of stems. The UI's deep `$state` proxies cost about 100 MB of heap for every song's waveform. Every edit re-reads about 3 MB of analysis JSON per song and sends a ~6.5 MB snapshot, most of it a tempo lookup table the UI never reads. Most fixes are small and local: keep cached data in memory, use `$state.raw`, and send only what the UI uses.

Reference sizes in this review come from real data on this machine:
- `TechHouseSpotifyMix (setlist).mix`: 55 tracks, 64 plays, 17 S-curve tempo ramps, 41 KB of script.
- Analysis cache: 168 entries averaging 2.9 MB each (99.99% waveform peaks).
- Library index: 95 KB. Stems are cached for 8 of the set's 55 tracks.

The measurements are release-mode micro-benchmarks run in the scratchpad (nothing was built in the repo's `target/`):
- serde_json parsing of the real cache files.
- claxon decode of a real song and a real stem.
- Vendored Rubber Band R3, compiled standalone with the app's options.
- Faithful copies of the `mix-dsp` loops.
- The app's own Svelte 5.60 runtime under Node.

## Summary

| ID | Severity | Title | Location |
|----|----------|-------|----------|
| PERF-1 | critical | After the first Play, every edit decodes the stems of every placed song and keeps them | `mix-engine/src/service.rs:388-395`, `renderer.rs:591-615` |
| PERF-2 | critical | Waveform peaks in a deep `$state` proxy: ~100 MB heap and ~45-60 ms per song | `ui/src/stores/project.svelte.ts:52,1459`, `TimelineCanvas.svelte:1550-1554`, `lib/glWaveform.ts:249-287` |
| PERF-3 | high | Every compile re-reads and re-parses each song's ~3 MB analysis JSON | `service.rs:331-364`, `mix-analysis/src/cache.rs:43-73` |
| PERF-4 | high | `ProjectSnapshot` carries the tempo LUT: ~6.5 MB per edit for a real set | `mix-types/src/tempo.rs:33-40,108-146`, `service.rs:19-30,411-417` |
| PERF-5 | high | Decoded audio and stems are held as `f64` (~850 MB for a 4-minute song with stems), 8 songs per LRU | `renderer.rs:455-517,640`, `mix-analysis/src/flac_io.rs:148-200` |
| PERF-6 | medium | Play decodes the window's songs and stems synchronously under the engine mutex; engines don't share decodes | `service.rs:201-233`, `mix-tauri/src/main.rs:1891-1921` |
| PERF-7 | medium | Every edit during playback discards the engine's decoded stems, which are then re-decoded on the producer thread | `service.rs:397-400`, `renderer.rs:943-951,793-812` |
| PERF-8 | medium | Rubber Band R3 runs even at ratio 1.0 and pitch 1.0; it dominates export time | `renderer.rs:73-99`, `mix-dsp/src/rubberband.rs:60-79` |
| PERF-9 | medium | Idle insert effects and FX buses run their full per-sample loops | `mix-dsp/src/insert_fx.rs:221-250,375-425,462-488`, `fx.rs:43-75,212-255,336-385`, `graph.rs:479-561` |
| PERF-10 | medium | Timeline redraws and pointer moves rescan automations, the library and placements through proxies | `TimelineCanvas.svelte:599,746,979-984,1075-1076,1228-1249,1571-1604,2535-2580` |
| PERF-11 | medium | Peaks travel as JSON objects (~3.1 MB per song, ~170 MB per project open) but the GPU uses 4 bytes per bucket | `project.svelte.ts:1427-1456`, `service.rs:269-315` |
| PERF-12 | low | Every library change broadcasts the whole library; the UI re-sorts and redraws everything | `mix-tauri/src/main.rs:89-121,195-207`, `library.rs:513-557`, `ConsoleDock.svelte:60-76` |
| PERF-13 | low | Per-block bookkeeping in `next_block` is O(placements + automations) with allocations | `renderer.rs:1013-1050,1306-1456` |
| PERF-14 | low | Each setlist command reloads everything and compiles the setlist 2-4 times | `mix-tauri/src/v2.rs:304-327,613-631`, `set_songs.rs:45-56` |
| PERF-15 | low | FLAC decoding uses claxon's per-sample iterator | `mix-analysis/src/flac_io.rs:148-200` |

---

## PERF-1: After the first Play, every edit decodes the stems of every placed song and keeps them

- **Severity:** critical
- **Location:** `crates/mix-engine/src/service.rs:388-395` (inside `compile_text`) and `crates/mix-engine/src/renderer.rs:591-615` (`ensure_placed_tracks_stems_decoded`)

**What's slow and why.**
- `compile_text` calls `ensure_placed_tracks_stems_decoded(&compiled, ...)` with the *whole* compiled mix whenever `decoded_tracks` is non-empty. `decoded_tracks` stays non-empty from the first Play onward.
- That function queues every placed track missing from `stems_decoded`, then decodes all 4 stem FLACs of every track that has cached stems. It does this even for tracks whose audio was never decoded (`target_len` is `None`).
- `refresh_stems` (`service.rs:237-249`) restricts the work to warm tracks; `compile_text` does not.
- Nothing ever evicts `stems_decoded`, except songs leaving the script or a sample-rate change.
- All of it runs while the `EngineService` mutex is held, so every other engine command waits.

**Cost.** The work scales with the number of placed tracks that have cached stems, and it happens once per session.
- Measured: a 237 s, 24-bit stem decodes in 233 ms. A 4-minute song's stems take ~0.9 s.
- Memory: f64 stereo stems are ~170 MB each, ~680 MB per song.
- The TechHouse set has 8 stemmed tracks. The first edit after pressing Play takes **~7 s**, then pins **~5.4 GB** (estimate from measured decode speed and buffer sizes).
- If a user splits stems for a whole 40-song set, that becomes ~35 s and ~27 GB, which means swapping or an OOM.

**Fix.**
- In `compile_text`, only refresh stems for warm tracks, the same way `refresh_stems` does:
  ```rust
  if !self.decoded_tracks.is_empty() {
      let mut warm = compiled.clone();
      warm.placements.retain(|p| self.decoded_tracks.contains_key(&p.track_id));
      let _ = ensure_placed_tracks_stems_decoded(&warm, &self.stem_cache, &self.decoded_tracks, &mut self.stems_decoded);
  }
  ```
  Better: factor out one `warm_stems()` helper that both callers use.
- Cap `stems_decoded` with the same LRU as `decoded_tracks`.
- Skip the work entirely when no deck in the mix has a `DeckStem` automation.

**How to measure.**
- Open the TechHouse setlist, press Play, stop, then nudge one song.
- Log `Instant::now()` around `compile_text` and watch the process RSS (Activity Monitor or `ps -o rss`).
- Before: about 7 s and +5 GB. After: about 0.2 s and no change in RSS.
- Add a unit test asserting that `stems_decoded.len() <= decoded_tracks.len()` after a compile.

**Effort:** S
**Confidence:** confirmed (code path); the time and memory numbers are estimates built from measured decode speed.

---

## PERF-2: Waveform peaks in a deep `$state` proxy: ~100 MB heap and ~45-60 ms per song

- **Severity:** critical
- **Location:**
  - `ui/src/stores/project.svelte.ts:52` (`peaksByTrack = $state(...)`) and `:1459` (assignment)
  - `ui/src/components/TimelineCanvas.svelte:1550-1554` (effect calling `syncTracks`) and `:1557-1569`
  - `ui/src/lib/glWaveform.ts:249-287` (`encodePeakTexel(buckets[i], ...)` for each bucket)

**What's slow and why.**
- `peaksByTrack` is a deep `$state`. Assigning `nextPeaks` wraps the raw IPC arrays in Svelte proxies.
- The upload effect then reads every field of every bucket inside an effect. For each of the ~32,768 buckets per song, Svelte creates a Proxy, a `sources` Map and one signal per property read, and it records each signal as a dependency of the effect.
- The data is immutable once received. None of this reactivity is needed.

**Cost.** Linear in songs × buckets. These are measured numbers: Node 24 running the app's own Svelte 5.60 runtime (`--conditions=production`), using the same `effect` + `get` pattern, 32,768 buckets per song.

| Songs | First pass | Plain arrays | Extra heap retained |
|------:|-----------:|-------------:|--------------------:|
| 10 | ~0.4-0.9 s | 3-5 ms | **978 MB** |
| 40 | **2.5 s** | 14 ms | **3.9 GB** |

- Later reads through the proxy still cost ~0.37-0.93 s, for the CPU fallback path.
- JavaScriptCore (the macOS webview) will not match V8 byte for byte, but the shape is the same: about 10^6 proxies and about 5×10^6 signals for a 40-song set.

**Fix.**
- Use `peaksByTrack = $state.raw<Record<string, PeakBucket[]>>({})` and always assign a new object, which the code already does.
- Better still, store `Uint8Array` texels (see PERF-11) in a plain `Map` outside reactive state, and keep only a version counter in `$state`.
- Apply the same idea to `snapshot` (`project.svelte.ts:51`) and `library` (`:76`). Both are replaced wholesale on every update and never mutated in place, so `$state.raw` changes nothing semantically and removes proxy overhead from every draw loop (see PERF-10).

**How to measure.**
- Use the Safari Web Inspector's Timelines and Memory tabs on the Tauri webview. Open the TechHouse set, then take a heap snapshot and record the main-thread time of the first `applySnapshot`.
- To reproduce the measurement: wrap `$.proxy(raw)` in a `$.render_effect` that reads every bucket.
- Expected after the fix: heap grows only by the raw arrays (~6 MB per song as JS objects, or ~128 KB as texels), and the first pass takes a few ms per song.

**Effort:** S
**Confidence:** confirmed (measured with the app's runtime in V8; JSC numbers will differ)

---

## PERF-3: Every compile re-reads and re-parses each song's ~3 MB analysis JSON

- **Severity:** high
- **Location:** `crates/mix-engine/src/service.rs:331-364` (`compile_text` → `self.cache.load_or_analyze` for each `track`); `crates/mix-analysis/src/cache.rs:43-73`

**What's slow and why.**
- Every compile does this for each declared track, including every UI edit (`commit_script_text`), undo, `update_script_text` and setlist `publish`:
  - `fingerprint_file` runs twice: once in `load_or_analyze` and once again in `try_load_cached`.
  - The whole `<hash>.json` is read and deserialized.
  - The `WaveformPeaks` are copied into `self.peaks`.
- 99.99% of each file is peaks (a 2.9 MB average: ~33k buckets × 5 floats). The compile needs only the 430-byte `asset`.
- The same full parse also happens in:
  - `prepare_new_song` and `add_song_to_deck` (`main.rs:784,836`)
  - `LibraryIndex::import_into` and `refresh_cache_status` (`library.rs:399,440-466`), while holding the index lock
  - `LibrarySongs::song`'s fallback (`set_songs.rs:85-96`)

**Cost.** O(tracks × 3 MB) per edit.
- Measured: serde_json on the real cache files runs at 686-773 MB/s, 3.7-4.2 ms per file. For the 55-track set that is **205-230 ms of pure parsing per edit** on a fast Mac with a warm page cache.
- A cold cache reads 160 MB from disk first. Expect 1 s or more on a Linux laptop (estimate).
- Re-importing a 300-song library that was already analysed spends ~1.2 s parsing under the library lock (estimate: 300 × 4 ms).

**Fix.**
1. Keep an in-memory `HashMap<fingerprint, Arc<AnalyzedTrack>>` (or just the `TrackAsset`) in `AnalysisCache`. Memoize `fingerprint_file` by `(path, len, mtime)`.
2. Split the cache file in two: `<hash>.json` for the asset and grid only, and `<hash>.peaks` for binary peaks (`[u8;4]` texels or `f32`). Load peaks lazily in `get_waveform_peaks`.
3. Call `fingerprint_file` once and pass the key into `try_load_cached`.

**How to measure.**
- Time `compile_text` with `Instant` while dragging a song in the TechHouse set.
- Before: about 220 ms, almost all of it in `load_or_analyze`. After: under 20 ms; the DSL parse and compile of 41 KB should be only a few ms (estimate).
- The included bench parses the real cache files directly (`perfbench json <files>`).

**Effort:** M
**Confidence:** confirmed (measured)

---

## PERF-4: `ProjectSnapshot` carries the tempo LUT: ~6.5 MB per edit for a real set

- **Severity:** high
- **Location:**
  - `crates/mix-types/src/tempo.rs:33-40`: `TempoMap` derives `Serialize` including `lut`, and `SCURVE_SUBDIVISIONS_PER_BEAT = 64`.
  - `tempo.rs:108-146`: 64 LUT points per beat of every S-curve ramp.
  - `crates/mix-engine/src/service.rs:19-30,411-417`: every command returns a `ProjectSnapshot`.
  - `crates/mix-tauri/src/main.rs:63-68`: `project-updated` sends the same payload.

**What's slow and why.**
- Setlist transitions ramp tempo with `curve s_curve` (`mix-set/src/compile.rs:536-543`). Each ramp adds `ceil(span × 64)` `SamplePoint {beat, time_sec, bpm}` entries.
- The whole LUT is serialized into every snapshot. The UI never reads `tempo_map`: no reference exists in `ui/src`.
- The compiled mix is also cloned three times per compile (`service.rs:403,408`, plus the returned value).
- The producer thread clones it again on every live edit (`renderer.rs:927`; real-time safety there is the audio-engine reviewer's).

**Cost.** Linear in the total beats of S-curve ramps.
- TechHouse set: 17 ramps → **80,413 LUT points ≈ 6.46 MB of JSON**, computed with the same algorithm and shortest-float formatting.
- The rest of the snapshot is ≈ 180 KB (estimate): 41 KB of script, ~400 keyframes, 64 placements, 55 tracks. So ~97% of every edit's payload is unused.
- Per edit (estimate): ~10 ms to serialize, plus IPC, plus JSC `JSON.parse` of 6.5 MB at ~20-40 ms on the UI thread, plus ~2 MB of clones in Rust.
- Flow Bass set: 1.15 MB.

**Fix.**
- Mark `lut` `#[serde(skip)]` and rebuild it in a custom `Deserialize` (or `#[serde(from = "TempoSegments")]`). The segments are the source of truth. Today the LUT also makes `PartialEq` on `TempoMap` heavier.
- Alternatively, send a UI DTO without `tempo_map`.
- Independently, consider 16 subdivisions per beat with the existing linear interpolation. Measure the timing error first.

**How to measure.**
- Log `serde_json::to_vec(&snap).len()` in `commit_script_text`, or read the response size in Web Inspector's Network tab. Before: about 6.5 MB for TechHouse. After: about 0.2 MB.
- Time the `invoke` round trip of a one-beat move.

**Effort:** S
**Confidence:** confirmed (size computed from the real script; transfer time is an estimate)

---

## PERF-5: Decoded audio and stems are held as `f64`, 8 songs per LRU

- **Severity:** high
- **Location:**
  - `crates/mix-analysis/src/flac_io.rs:148-200`: `DecodedFlac { left: Vec<f64>, right: Vec<f64> }`
  - `crates/mix-engine/src/renderer.rs:455-517`: track and stem decode; stems are resized to full length
  - `renderer.rs:640`: `DEFAULT_MAX_CACHED_TRACKS = 8`
  - `service.rs:48-49`: the service keeps a second map that pins the same `Arc`s

**What's slow and why.**
- Every decoded song is kept as two `f64` channels, and so is each of its 4 stems.
- The data is 16- or 24-bit, and Rubber Band converts it to `f32` anyway (`rubberband.rs:109-110`). The `f64` buffers double memory for no audible benefit.
- The engine LRU keeps 8 songs. The prefetcher holds songs up to 90 s ahead. The service's `decoded_tracks` and `stems_decoded` keep their own references, so evicting a song from the engine does not free it.

**Cost.**
- Measured: a 144.5 s song is 102 MB as f64 (51 MB as f32). A 237 s stem is 168 MB.
- A 4-minute song is ~170 MB, or ~850 MB with stems.
- After about 8 songs of continuous playback the engine settles at ~1.4 GB without stems and up to ~6.8 GB with stems (estimate, plus PERF-1 on top). Export with stems has the same profile.

**Fix.**
- Store `Vec<f32>` (or `Box<[f32]>`) in `DecodedFlac` and convert per block in `read_source_*`. This halves memory and improves cache locality.
- For stems, consider not storing the residual inputs at full length when `target_len` padding isn't needed.
- Decode a song's stems only when its deck has a `DeckStem` lane during that song (most songs never mute a stem).
- Size the LRU in bytes, not songs, for example a 1.5 GB budget.

**How to measure.**
- Play a 2-hour set through 10 songs and record RSS every minute.
- Before: steady state around 1.5-7 GB depending on stems. After: about half, and much less with lazy stems.
- `perfbench flac <file>` prints the f64 and f32 sizes.

**Effort:** M
**Confidence:** confirmed (sizes measured; the steady-state total is an estimate)

---

## PERF-6: Play decodes the window's songs and stems synchronously under the engine mutex

- **Severity:** medium
- **Location:** `crates/mix-engine/src/service.rs:201-233` (`create_live_engine` → `ensure_window_tracks_decoded` for `[start-2 s, start+30 s]`); `crates/mix-tauri/src/main.rs:1903-1907`

**What's slow and why.**
- Pressing Play decodes, before the first sample sounds:
  - every song overlapping the next 30 s
  - all 4 stems of each of those songs
- All of this happens while the `EngineService` mutex is held, which blocks every other command (edits, `beat_to_seconds`, peaks).
- Each `play_range` builds a new engine and a new prefetcher. Songs the previous engine decoded or prefetched are dropped. Only the service's window decodes survive, and `ensure_window_tracks_decoded` prunes even those to the window once there are more than 8 (`renderer.rs:563-565`).
- So stop → seek → play elsewhere decodes again.

**Cost.**
- Measured decode speed: 1,150-1,500× realtime for 16-bit song audio, 1,000-1,300× for 24-bit stems.
- A 4-minute song plus its stems is ≈ 1.1 s (main audio 0.2 s, stems 0.9 s).
- A window containing a transition is ≈ 2.2 s to first sound with stems and ≈ 0.4 s without. It repeats at every new play position.

**Fix.**
- Give the engines and the service one shared decoded-track cache (`Arc<Mutex<LruCache<TrackId, Arc<..>>>>`) that the prefetcher also fills. Each `play_range` then reuses earlier decodes.
- Decode outside the engine lock: clone the `CompiledMix` (or an `Arc` of it), release the lock, then decode.
- Start the transport immediately with the song under the playhead and let the prefetcher bring in the rest.
- Decode stems lazily, as in PERF-5.

**How to measure.**
- Log the time from the `play_range` call to the first non-zero sample pushed to the ring.
- Before: about 2 s cold, again after every seek. After: about 0.2 s cold and about 0 warm.

**Effort:** M
**Confidence:** confirmed (decode speed measured; the window size comes from code)

---

## PERF-7: Every edit during playback discards the engine's decoded stems

- **Severity:** medium
- **Location:**
  - `crates/mix-engine/src/service.rs:397-400`: every compile bumps `live_stems` with the *service's* map.
  - `crates/mix-engine/src/renderer.rs:943-951`: the engine replaces its own `stems_cache` and resets `ap.stems` for playing placements.
  - `renderer.rs:793-812`: the next activation re-decodes them synchronously.

**What's slow and why.**
- Stems the engine decoded itself, by prefetch or on demand, live only in the engine's `stems_cache`.
- Every edit sends a new `stems_rev`, and the engine overwrites its map with the service's map, which lacks those songs.
- The next placement of such a song to start (a split part, a loop wrap, a re-seek, or a placement renumbered by the edit) calls `decode_track_stems` on the producer thread.

**Cost.**
- ~0.9 s per song (4 stems, measured speed). The ring holds 370 ms (`player.rs:97`), so each re-decode drops out audibly.
- The playing song also loses stem isolation until it restarts. That correctness side is for the audio-engine reviewer.

**Fix.**
- Merge, don't replace: `for (id, s) in &guard.1 { self.stems_cache.entry(id.clone()).or_insert_with(|| s.clone()); }`.
- Only bump `live_stems` when the service map actually changed.
- With the shared cache from PERF-6, this channel goes away entirely.

**How to measure.**
- While a stemmed song plays, nudge another song, then loop or seek into the stemmed song.
- Log each `decode_track_stems` call with its duration; there should be none after the fix. Count ring underruns.

**Effort:** S
**Confidence:** confirmed (code path); the dropout follows from the measured decode time

---

## PERF-8: Rubber Band R3 runs even at ratio 1.0 and pitch 1.0

- **Severity:** medium
- **Location:** `crates/mix-engine/src/renderer.rs:73-99` (`ActivePlacement::new` always builds a stretcher for `KeyLock`); `crates/mix-dsp/src/rubberband.rs:60-79` (R3 "finer", formant preserved)

**What's slow and why.**
- Setlists default every song body to its own BPM (`mix-set/src/compile.rs:340`), so `ratio = bpm / inst_bpm` is exactly 1.0 for most of a set. Only the songs on either side of a tempo ramp differ.
- Every key-lock placement still goes through R3, the most expensive Rubber Band engine.
- Export renders on one thread, and FLAC encoding runs on that same thread (`renderer.rs:1230-1259`).

**Cost.** Measured with the vendored library and the app's options, fed in 512-sample chunks:

| Engine and ratio | Speed |
|------------------|------:|
| R3, ratio 1.000 | 30× realtime per stereo stream |
| R3, ratio 0.969 | 26× realtime |
| R2 "faster" | 215× realtime |

- A 2-hour export averages ~1.25 streams. That is **≈ 300 s of R3 work**, most of an estimated 6-7-minute export.
- For live playback this is only ~3-4% of a core per deck.

**Fix.**
1. When a placement's whole span plays at the song's native BPM, use a `DeckStretcher::Passthrough` that copies source samples. The test: `tempo_map.bpm_at_beat` equals `beatgrid.bpm` across `[start, end]`, and the deck has no `pitch` lane in that range. The check runs once at activation. In the TechHouse set, roughly the half of placements not touched by one of the 17 ramps qualify (estimate).
2. Offer R2 for preview and keep R3 for export.
3. Move FLAC encoding to its own thread with a bounded channel. Optionally render the two decks of a transition in parallel.

**How to measure.**
- Use `render_mix_to_flac` on the TechHouse set (CLI `render`) and record wall time.
- Expect about −40% from (1) alone (estimate), and an encoder thread that is no longer on the critical path.
- The included `rbbench` reproduces the speed figures.

**Effort:** M
**Confidence:** confirmed (R3 speed measured; the export share is an estimate)

---

## PERF-9: Idle insert effects and FX buses run their full per-sample loops

- **Severity:** medium
- **Location:**
  - `crates/mix-dsp/src/insert_fx.rs:221-250` (flanger), `:375-425` (phaser), `:462-488` (chorus)
  - `crates/mix-dsp/src/fx.rs:43-75` (echo), `:212-255` (reverb), `:336-385` (shimmer)
  - `crates/mix-dsp/src/graph.rs:479-561` (each deck's echo and shimmer, and the 3 global buses, every block)

**What's slow and why.**
- At `mix = 0` the phaser still computes 2 `sin`, 2 `powf`, 2 `tan` and 12 all-pass stages per sample. The flanger and chorus still run 2 `sin` and 2 fractional reads; their `if m > 1e-5` guard only skips the final blend.
- Every bus processes silence when nothing is sent to it. The shimmer bus does 2 `cos` and 6 interpolated reads with integer `%`.

**Cost.** Measured with faithful copies, 512-frame blocks at 44.1 kHz:

| Component (idle) | µs per block |
|------------------|-------------:|
| Phaser | 13.4 |
| Shimmer bus | 5.3 |
| Reverb bus | 6.3 |
| Flanger | 3.7 |
| Chorus | 3.0 |
| Echo bus | 1.7 |
| LR4 EQ (needed work, for comparison) | 5.6 |

- With 3 decks: **94 µs per block of pure idle work**, 0.8% of the real-time budget. That's cheap live, but **≈ 58 s of a 2-hour export**, 5.6× the time spent in the EQ.
- It scales with deck count, and setlists use up to 4 decks.

**Fix.**
- In each insert effect: `if self.mix.current() < 1e-6 && self.mix.target < 1e-6 { self.mix.snap(0.0); return; }`. Clear the delay lines and phases on the transition to idle so the effect restarts cleanly.
- For buses, track the energy of the input send and a tail countdown of delay length plus RT60, and skip `process_wet` once both are zero.
- Only run the per-deck echo and shimmer buses when that deck's send exceeds 0.

**How to measure.**
- Run the included `dspbench` before and after, and time a CLI export of the TechHouse set.
- Expect the idle block cost to fall from ~94 µs to under 5 µs, and export time to drop by about 1 minute.
- Check with a null test against the current output that nothing audible changes.

**Effort:** S
**Confidence:** confirmed (measured)

---

## PERF-10: Timeline redraws and pointer moves rescan automations, the library and placements

- **Severity:** medium
- **Location:** `ui/src/components/TimelineCanvas.svelte`
  - `:1571-1604`: the lanes and header effect, which also tracks everything `drawLanesCanvas` reads, including `projectStore.library`
  - `:1075-1076`: `automations.find` for each deck × spec
  - `:979-984`: `formatDeckClipLabel` → `lib/trackLabel.ts:82-97`, a linear search through the library for each visible clip
  - `:599,746`: `buildSongColorMap` sorts every placement on each draw
  - `:1228-1249`: drag ghosts loop over moves × specs × all automations × all keyframes
  - `:2535-2580`: hover hit tests scan decks × specs × automations, with up to 256-step curve distances

**What's slow and why.**
- In "all" mode `specs` holds 32 entries. Each lanes redraw does about decks × 32 × A `spec.matches` calls, then maps every keyframe of each matched lane over the whole 2-hour set, with no culling before the `map`.
- Every read goes through the deep `$state` proxy on `snapshot` (see PERF-2).
- Each visible clip's label walks the whole library and runs `replaceAll` on every path and every stem path.
- The lanes effect depends on `projectStore.library`. Every `library-updated` event, which arrives 5×/s during a stem split (PERF-12), redraws the lanes and header.
- During a placement drag, each pointer move redraws the GL and lanes layers and rebuilds the drag ghosts.

**Cost.** Estimates, not measured in the webview: about 3 decks × 32 × 60 lanes ≈ 6k matches plus several thousand proxied keyframe reads per redraw, plus about 8 clips × 300 library entries × 5 `replaceAll` for labels. That is on the order of 2-8 ms per redraw. Drags fire it at pointer rate, so frames drop on slower Linux machines. It scales linearly with automations and library size.

**Fix.**
- `$state.raw` for `snapshot` and `library`.
- One `$derived` index per snapshot, `Map<deckId, Map<specKind, AutomationTrack>>`, plus placements grouped by deck and a song-colour map.
- A `$derived` `Map<normPath, LibraryEntry>` for labels, covering stem paths too.
- Cull keyframes by visible beat range with a binary search before mapping.
- Read the library under `untrack` inside the draw path so library progress events don't redraw the timeline.
- Coalesce redraws with `requestAnimationFrame`.

**How to measure.**
- Record a 5 s placement drag in the Safari Timeline with the TechHouse set loaded and a library of 300 songs. Compare scripting time per frame and dropped frames.
- Also count redraws during a stem split, for example with a counter in `drawLanesCanvas`. It should drop from ~5/s to 0 when idle.

**Effort:** M
**Confidence:** likely (code paths confirmed; per-frame cost estimated)

---

## PERF-11: Peaks travel as JSON objects but the GPU uses 4 bytes per bucket

- **Severity:** medium
- **Location:** `ui/src/stores/project.svelte.ts:1427-1456` (requests `min(32768, duration/256)` buckets per song); `crates/mix-engine/src/service.rs:269-315`; `ui/src/lib/glWaveform.ts:33-40` (packs into RGBA8)

**What's slow and why.**
- Opening a project fetches every song's peaks as `Vec<PeakBucket>` JSON: `{min, max, rms, low, mid_high}` with full f32 digits, about 95 bytes per bucket.
- The renderer keeps 3 bytes per bucket (low, mid_high, envelope) and drops `rms`.
- The 55 requests run in parallel, but each one takes the engine mutex.

**Cost.** About 3.1 MB per song, so **≈ 170 MB of JSON** to serialize, transfer and `JSON.parse` when opening the 55-track set. That's an estimate from the bucket count and a measured sample bucket. Then PERF-2 adds its cost on top.

**Fix.**
- Return the RGBA texels as raw bytes (`tauri::ipc::Response::new(Vec<u8>)`, which arrives as an `ArrayBuffer`): 128 KB per song, about 24× smaller, with no parse.
- Cache the texels on the Rust side, keyed by fingerprint.
- Optionally request around 8k buckets, plus a higher-resolution level only for zoomed-in views.

**How to measure.**
- Web Inspector Network tab: total bytes of `get_waveform_peaks` on project open, and time from `openProject` to first waveform paint.
- Before: about 170 MB and several seconds. After: about 7 MB and under 0.5 s (estimate).

**Effort:** M
**Confidence:** confirmed (payload shape); likely (timings)

---

## PERF-12: Every library change broadcasts the whole library

- **Severity:** low
- **Location:**
  - `crates/mix-tauri/src/main.rs:89-121`: two full snapshots per analysed song
  - `main.rs:195-207`: a full snapshot every 200 ms during a stem split
  - `crates/mix-engine/src/library.rs:504-557`: `snapshot()` clones and sorts every entry, allocating `to_ascii_lowercase` per comparison, and clones folders and crates
  - `library.rs:307-315`: `persist` rewrites the whole `index.json` with `sync_all` (F_FULLFSYNC on macOS) after every song
  - `ui/src/components/ConsoleDock.svelte:60-76`: the UI re-filters and re-sorts with `localeCompare`

**Cost.**
- The index is 95 KB for 168 songs, so a snapshot is roughly 100-200 KB (estimate). It scales with library size.
- A stem split, which takes minutes per song, sends ~1 MB/s of IPC. Each event triggers a full sort and filter on the UI side, re-renders every keyed row (each entry object is new), and redraws the timeline (PERF-10).
- Importing 300 new songs means 600 broadcasts and 300 index rewrites with full fsyncs.

**Fix.**
- Emit a small `library-progress {path, status, progress, stage}` event and patch one entry in place in the UI.
- Send full snapshots only on structural changes.
- Cache sort keys (`Intl.Collator().compare`, or precomputed lowercase titles).
- Debounce `persist` to about once a second, and skip `sync_all` for progress-only changes.

**How to measure.**
- Count `library-updated` events and bytes during one stem split. Record UI scripting time per event in the Safari Timeline.

**Effort:** M
**Confidence:** confirmed (frequency and shape); likely (UI cost)

---

## PERF-13: Per-block bookkeeping in `next_block` is O(placements + automations)

- **Severity:** low
- **Location:** `crates/mix-engine/src/renderer.rs:1013-1050` and `:1306-1456`

**What's slow and why.**
- Every 512-frame block, for *every* placement in the set, `next_block`:
  - clones `deck` and `track_id` (2 heap allocations)
  - computes `beat_to_sample` twice (each with a `ln`)
- For each active placement it also clones the whole `TrackAsset`, including `custom_beats_sec`, which can hold hundreds of `f64` for songs whose grid falls back to the tracker.
- `apply_automations` evaluates every lane and looks up a `HashMap<String, ..>` for each one.
- The filter-bypass check scans every automation for each deck that has a filter.
- `bpm_at_beat` is a linear scan over segments.

**Cost.** For 64 placements and about 60 lanes, roughly 10-20 µs per block (estimate). That's ≈ 0.1% of real time, but ≈ 6-12 s over a 2-hour export and 620k blocks. It grows linearly with set length.

**Fix.**
- Precompute each placement's `[start_sample, end_sample)`, deck index and `Arc<TrackAsset>` once per mix revision, sorted by start.
- Walk a cursor over that list so each block only touches the active and near placements.
- Resolve automation targets to deck indices at mix load.
- Precompute "filter cutoff lane spans" per deck.

**How to measure.** A Criterion bench of `next_block` on a compiled TechHouse mix with silent sources: µs per block before and after.

**Effort:** M
**Confidence:** likely

---

## PERF-14: Each setlist command reloads everything and compiles the setlist 2-4 times

- **Severity:** low
- **Location:** `crates/mix-tauri/src/v2.rs:304-327` (`Loaded::open`, `build_view`), `:613-631` (`setlist_edit_impl`), `:423-434` (`live_before`/`live_check`); `crates/mix-engine/src/set_songs.rs:45-56`

**What's slow and why.**
- Every setlist command does all of the following:
  - clones and sorts the whole library snapshot (`AppAccess::entries`)
  - calls `stat` once per library entry (`path.exists()` in `from_entries`)
  - re-reads and parses every `.trans` file
  - compiles the setlist (`build_view`) and then re-parses and re-compiles the *generated script* just to get its tempo map, which rebuilds the 80k-point LUT
- While playing it compiles twice more (`live_before` and `live_check`), then `publish` runs a full `compile_text` (PERF-3) and emits the 6.5 MB snapshot (PERF-4).

**Cost.**
- With today's data (77 transitions of ~700 B each, 168 library songs, 64 songs in the set), each command takes tens of ms (estimate).
- It grows linearly with library size and saved transitions, and the playing-edit path inherits PERF-3 and PERF-4.

**Fix.**
- Keep `TransitionStore`, `GridOverrides` and `LibrarySongs` in `V2State`. Invalidate them on write or when the library changes, using a generation counter.
- Return the tempo map, or segment start times, from `compile_setlist` instead of re-parsing.
- Reuse the `live_before` compile result.

**How to measure.** Time `setlist_edit_impl` for a reorder, with a 300-song library and 500 saved transitions in a test fixture.

**Effort:** M
**Confidence:** likely

---

## PERF-15: FLAC decoding uses claxon's per-sample iterator

- **Severity:** low
- **Location:** `crates/mix-analysis/src/flac_io.rs:165-194`

**What's slow and why.** `reader.samples()` yields one `Result` per sample and pushes them one at a time. claxon's `blocks()` API decodes a whole block into a reusable buffer.

**Cost.** Measured:

| File | `samples()` | `blocks()` |
|------|------------:|-----------:|
| 144.5 s, 16-bit song | 125 ms | 96 ms (−23%) |
| 237 s, 24-bit stem | 233 ms | 184 ms (−21%) |

It applies to every decode: analysis, playback, prefetch, stems and export.

**Fix.**
```rust
let mut blocks = reader.blocks(); let mut buf = Vec::new();
while let Some(b) = blocks.read_next_or_eof(buf)? {
    left.extend(b.channel(0).iter().map(|&s| s as f64 * scale));
    right.extend(b.channel(1).iter().map(|&s| s as f64 * scale));
    buf = b.into_buffer();
}
```
Handle mono the same way.

**How to measure.** Run `perfbench flac <file>`. The existing FLAC round-trip tests guard correctness.

**Effort:** S
**Confidence:** confirmed (measured)

---

## Strengths to keep

- **Producer/ring/callback split.** `next_block` runs on a producer thread with a 370 ms SPSC ring, so per-block costs never touch the device callback.
- **Prefetching.** The background prefetcher (90 s lookahead, nearest first) keeps song starts from decoding inline during continuous playback.
- **Streaming export.** `render_mix_to_flac` streams blocks straight into libFLAC, so a 2-hour export holds one block in memory, not a 2.5 GB render.
- **Cheap lookups.** Automation and tempo evaluation use binary search (`partition_point`), and `fingerprint_file` hashes only 128 KB per file, not the whole file.
- **WebGL waveforms with per-track texture caching** (`glWaveform.ts`). Once PERF-2 and PERF-11 are fixed, waveform drawing costs almost nothing per frame.
