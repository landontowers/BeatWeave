# Review 04: Audio engine, concurrency and error handling

**Verdict.** The cpal callback itself is clean: it takes no locks, does no allocation, logging or I/O, and it reads from a wait-free SPSC ring. The trouble is in the layers around it. The producer thread can block on whole-file decodes. Stems are lost when a live edit is published. Several user-visible failures (a producer error, a lost device, a missing file) are only `eprintln!`ed, and the UI keeps showing "playing". On the app side, some sync Tauri commands run on the main thread and hold (or wait on) the engine and library mutexes during multi-second work (full renders, track analysis, decodes), so the window freezes. None of these is a crash-on-launch, but several are audible or freeze the app in normal use.

## Summary

| ID | Severity | Title | Location |
|---|---|---|---|
| AUD-1 | high | Every live edit or finished stem split wipes the playing engine's stems | `mix-engine/src/service.rs:397-400, 250-253`; `renderer.rs:941-950, 799-812` |
| AUD-2 | high | Export (`render_bundle`) renders the whole mix on the main thread, under the engine lock | `mix-tauri/src/main.rs:2025-2061` |
| AUD-3 | high | A producer error ends playback silently, the UI stays "playing", and a missing song stops the set | `mix-engine/src/player.rs:146-150, 238-246`; `renderer.rs:822-834` |
| AUD-4 | high | The ring silently drops resampled frames when one block exceeds 1024 device frames | `mix-engine/src/player.rs:39-52, 97, 126, 294-306` |
| AUD-5 | high | Script compile analyses uncached tracks on the main thread, under the engine lock | `mix-engine/src/service.rs:360`; `mix-tauri/src/main.rs:463-468, 491-508, 1853-1866, 1002-1093` |
| AUD-6 | high | Decoded audio is kept as f64, and the decoded-stems map is never evicted | `mix-engine/src/service.rs:48-49, 210-221, 237-255`; `renderer.rs:544-589`; `mix-analysis/src/flac_io.rs:18-22` |
| AUD-7 | medium | The transport mutex is held across a producer join, device open and pre-fill, blocking the main-thread cursor poll | `mix-tauri/src/main.rs:1903-1941, 1955-1957`; `player.rs:253-259`; `prefetch.rs:76-86` |
| AUD-8 | medium | The producer thread blocks on file I/O and whole-file decodes, so audio drops out | `mix-engine/src/renderer.rs:793-848`; `prefetch.rs:76-86` |
| AUD-9 | medium | Output stream errors are only logged; a sample-rate change or lost device kills playback silently | `mix-engine/src/player.rs:195, 268-277` |
| AUD-10 | medium | A GPU panic kills the stem-splitter thread, and the queue stalls for good | `mix-tauri/src/main.rs:126-231`; `mix-stems/src/engine.rs:228-233`; `mix-engine/src/library.rs:597-610` |
| AUD-11 | medium | Live setlist edit: the playhead is checked before a slow analysis, and edits aren't serialised | `mix-tauri/src/v2.rs:613-626, 593-606` |
| AUD-12 | medium | Async v2 commands do minutes of blocking work on Tokio worker threads | `mix-tauri/src/v2.rs:497-499, 609-611, 641-643, 740-756, 923-925, 956-958` |
| AUD-13 | medium | Library import holds the index mutex for the whole folder walk | `mix-tauri/src/main.rs:241-251`; `mix-engine/src/library.rs:330-438` |
| AUD-14 | medium | Pause, stop and underruns cut straight to zero (clicks) | `mix-engine/src/player.rs:168-179` |
| AUD-15 | medium | Loop wrap: a hard cut, plus up to 511 zero samples per pass when resampling | `mix-engine/src/renderer.rs:888-896, 1144`; `mix-dsp/src/resampler.rs:127-138`; `player.rs:187-189` |
| AUD-16 | medium | A poisoned mutex is never recovered: one panic disables the app until restart | `mix-tauri/src/main.rs` (all `lock().map_err`), `:89-92, 109-112, 2094-2097`; `prefetch.rs:55` |
| AUD-17 | low | No denormal or NaN hygiene in IIR and feedback paths | `mix-dsp/src/eq.rs:72-77`, `fx.rs:43-103`, `filter.rs:14-33`; `player.rs:45-46` |
| AUD-18 | low | Unsmoothed jumps: placement restarts on edit, filter-bypass switch, roll toggle, send levels | `renderer.rs:904-925, 1157-1165`; `filter.rs:78-81`; `insert_fx.rs:281-315`; `graph.rs:519-536` |
| AUD-19 | low | Old prefetch threads keep decoding after every seek | `mix-engine/src/prefetch.rs:89-96, 98-144`; `service.rs:228` |
| AUD-20 | low | Swallowed errors change what the user hears or leave them uninformed | `renderer.rs:478-491`; `prefetch.rs:126`; `service.rs:390`; `main.rs:82, 126, 504-507`; `library.rs:286-314` |

---

## AUD-1: Every live edit or finished stem split wipes the playing engine's stems

- **Severity**: high
- **Location**: `crates/mix-engine/src/service.rs:397-400` (`compile_text` bumps `live_stems` on every compile), `service.rs:250-253` (`refresh_stems` does the same); `crates/mix-engine/src/renderer.rs:941-950` (the engine replaces its map), `renderer.rs:799-812` (synchronous re-decode), `renderer.rs:379-383` (no stems means the full mix).
- **What's wrong**: The playing `MixPlaybackEngine` gets stems from two places: the service's `stems_decoded`, which only covers the tracks in the 30 s window decoded at play start (`create_live_engine`), and its own prefetcher (`ensure_track_sources`, `renderer.rs:816-822`), which covers every song after that. `compile_text` bumps the `live_stems` revision on every compile, and `refresh_stems` bumps it after every finished split. When the engine sees a new revision it does `self.stems_cache = guard.1.clone()` and then `ap.stems = self.stems_cache.get(..).cloned()` for every active placement. Stems obtained through the prefetcher are not in the service map, so they are dropped. `read_source_with_stems_signed` then takes the `stems == None` path, which resets `stem_cur` to 1.0 and plays the full mix while ignoring the deck's stem gains. The next time that track is activated (after a tempo edit at the playhead clears `active`, a loop wrap, or a placement re-created by an edit), the track is still in `decoded_cache` but has no stems. `ensure_track_sources` then decodes and resamples four stem FLACs synchronously on the producer thread.
- **Scenario**: Song 3 of a setlist is mid-transition with a bass swap (the deck's bass stem automated to 0). The user changes a transition later in the set, or a background stem split finishes. On the next block the muted bass comes back in at full level, with no smoothing. If the edit also changed the tempo at the playhead, every playing deck re-activates, and the producer spends several seconds decoding stems while the 370 ms ring runs dry. The user hears seconds of silence.
- **Fix**: Merge into the engine's map instead of replacing it, and never clear stems already in use:
  ```rust
  if guard.0 != self.stems_rev {
      self.stems_rev = guard.0;
      for (id, s) in &guard.1 { self.stems_cache.insert(id.clone(), s.clone()); }
      for ap in self.active.values_mut() {
          if let Some(s) = self.stems_cache.get(&ap.track_id) { ap.stems = Some(s.clone()); }
      }
  }
  ```
  In `compile_text`, bump `live_stems` only when `stems_decoded` actually changed. Handle explicit removal (a deleted stem cache) as its own message, not as a full-map replacement. Together with AUD-8, route the "decoded but no stems" case through the prefetcher instead of `decode_track_stems` on the producer.
- **Effort**: S
- **Confidence**: confirmed (code path); the audible result requires a stem automation active on that deck.

## AUD-2: Export (`render_bundle`) renders the whole mix on the main thread, under the engine lock

- **Severity**: high
- **Location**: `crates/mix-tauri/src/main.rs:2025-2061` (`fn render_bundle`, a sync `#[tauri::command]`), called from `ui/src/stores/project.svelte.ts:1326` (Export in `TopTransportBar.svelte:86`).
- **What's wrong**: In Tauri 2, a command without `async` runs on the main thread (`tauri-macros-2.8.0/src/lib.rs:48-58`: "Runs the command on the async runtime instead of blocking the main thread"). `render_bundle` takes `state.engine.lock()` and then calls `render_full` (the whole mix, block by block, through RubberBand and all effects) or `render_range`. The range path also builds the full range in RAM as f64 before encoding. Both run on the main thread, with the engine lock held for the whole duration. There is no progress reporting and no way to cancel.
- **Scenario**: The user clicks Export on a 60-minute v1 project. The window stops repainting and macOS shows the beachball for the length of the render (minutes). The 33 ms `get_cursor` poll queues behind it, so the playhead freezes even though audio keeps playing. Every other engine command waits on the lock afterwards. If the user force-quits, they lose the export.
- **Fix**: Do what `setlist_export` and `bounce_placements` already do: make it `async`, take a `snapshot()` under the lock, drop the lock, and render inside `tauri::async_runtime::spawn_blocking` with a progress event and a cancel flag (`Arc<AtomicBool>` checked in the `encode_flac_24bit_streaming` closure). Use `render_mix_to_flac` for ranges too, so the range is never held whole in memory.
- **Effort**: S
- **Confidence**: confirmed

## AUD-3: A producer error ends playback silently, the UI stays "playing", and a missing song stops the set

- **Severity**: high
- **Location**: `crates/mix-engine/src/player.rs:131-151` (producer loop), `:146-150` (`eprintln!` and break), `:238-246` (`is_playing`); `crates/mix-engine/src/renderer.rs:822-834` (`ensure_track_sources` returns the decode error); `service.rs:24` ("they play silent"); `mix-dsl/src/compiler.rs:245-259` (a placeholder asset with the script's path).
- **What's wrong**: Any `Err` from `next_block` (a file that can't be opened, a decode error, or a rubato error) is printed to stderr, and the producer sets `finished` and exits. The UI is never told. Worse, `is_playing()` returns `!finished || cursor < total_frames`. After an early stop the ring drains, the cursor stops advancing (it only moves on popped frames) and stays below `total_frames`, so `is_playing` returns `true` forever. Separately, a missing track compiles to a placeholder `TrackAsset` whose path doesn't exist. The snapshot says it "plays silent", but when its placement starts, `decode_and_resample_track` fails and halts the whole playback.
- **Scenario**: The user opens a project with one song on an unplugged USB drive. The banner says that song will be silent. Playback runs until that song's start, then the audio stops dead. The play button still shows "playing", the playhead freezes, and nothing explains why. A corrupt FLAC behaves the same way.
- **Fix**:
  1. Add `error: Arc<Mutex<Option<String>>>` (or an `ArcSwapOption`) to `PreviewTransport`. The producer stores the message before breaking, and `get_cursor` returns it in `PlaybackCursorDto { error }` so the UI can show it.
  2. Make `is_playing` return `false` once `finished` is set and the ring is empty: `!(finished && ring.len() == 0)`.
  3. When a placement's source fails to decode, play it as silence: insert an empty `DecodedFlac` and record the failure in a `warnings` list instead of returning `Err` from `next_block`. That matches what `ProjectSnapshot::missing_tracks` promises.
- **Effort**: M
- **Confidence**: confirmed

## AUD-4: The ring silently drops resampled frames when one block exceeds 1024 device frames

- **Severity**: high
- **Location**: `crates/mix-engine/src/player.rs:97` (`RING_CAP = 16_384`), `:126` (push only below `RING_CAP - 1024`), `:39-52` (`push_slice` truncates to `free`), `:294-306` (`RingFeeder::push` ignores the returned count); `crates/mix-tauri/src/main.rs:473` (new projects are `sample_rate = 44100`).
- **What's wrong**: The producer only checks that at least 1024 frames are free (`free = mask - len ≥ 16383 - 15359 = 1024`). It then pushes one engine block of 512 mix frames after resampling to the device rate. When the device rate is more than twice the mix rate, a block is larger than 1024 frames: 44.1 kHz to 96 kHz gives about 1115 frames, and 48 kHz to 192 kHz gives 2048. `push_slice` writes only `free` frames, and the rest of the block is discarded without notice. In steady state the producer refills from just below the threshold, so this happens on a large share of blocks.
- **Scenario**: A v1 project (the starter script is 44.1 kHz) is played on an audio interface running at 96 kHz, a common producer setup. The output crackles constantly (up to about 90 frames lost per block, many times a second), the music runs slightly fast, and the playhead drifts ahead of the audio. A 48 kHz setlist on a 176.4 or 192 kHz interface does the same.
- **Fix**: Size the check by the real output size: `let need = feeder.max_output_frames(); if RING_CAP - 1 - ring.len() < need { sleep; continue; }`, where `max_output_frames` is `inner.output_frames_max()` from rubato (or `block_size` when not resampling). Also make `RingFeeder::push` loop or keep the remainder, and `debug_assert_eq!(written, left.len())`. Scale `RING_CAP` with the device rate (for example `next_power_of_two(device_rate * 0.4)`) so the buffer is about 370 ms at any rate, not just at 44.1 kHz.
- **Effort**: S
- **Confidence**: confirmed (arithmetic from the code; the trigger is a device rate above twice the mix rate).

## AUD-5: Script compile analyses uncached tracks on the main thread, under the engine lock

- **Severity**: high
- **Location**: `crates/mix-engine/src/service.rs:332-366` (`compile_text` calls `self.cache.load_or_analyze(...)` for every track), `mix-analysis/src/cache.rs:62-74` (a cache miss runs a full `analyze_flac_track`). Main-thread callers (sync commands): `open_project` `main.rs:463-468`, `open_last_project` `:491-508` (at startup), `update_script_text` `:1853-1866`, `apply_ast_patch`, and every `edit_script` user. Engine-lock holders off the main thread that main-thread commands then wait on: `extract_stems_to_decks` `:1002-1093` (compiles four new, never-analysed stem files inside the lock), the stem worker's `refresh_stems` `:221-227` (decodes four stems per warm track inside the lock), and `play_range` → `create_live_engine` `service.rs:210-217` (decodes a 30 s window of tracks plus stems inside the lock).
- **What's wrong**: Compiling is supposed to be cheap, but a cache miss turns it into a full analysis. Each analysis takes seconds and, by the comment at `main.rs:75-76`, peaks near 2 GB. Misses are normal after "Clear analysis cache", for a track path typed into the script editor, for stem files, and on a second machine whose cache is empty. This all happens on the main thread, or while holding the lock that main-thread commands such as `beat_to_seconds` and `get_waveform_peaks` need.
- **Scenario**: The user opens on Linux a project last edited on the Mac (they alternate machines). Its 25 tracks are not in this machine's analysis cache, so `open_project` analyses all 25 one after another on the main thread, and the window is frozen for several minutes. Or: the user clicks "Extract stems to decks", then clicks the timeline. The window hangs until all four stems are analysed.
- **Fix**: Split the compile into a prepare step and a commit step. The prepare step runs without the lock (in `spawn_blocking`): for every track not in the analysis cache, `load_or_analyze` it, and cache the result in memory, keyed by fingerprint, so later compiles don't re-read JSON. The commit step (under the lock) only reads cached assets; for a miss it returns a "still analysing" placeholder instead of analysing. Make `open_project`, `open_last_project`, `update_script_text` and `apply_ast_patch` async with `spawn_blocking`. In `create_live_engine` and `refresh_stems`, decode outside the lock and take the lock only to swap the maps in.
- **Effort**: M
- **Confidence**: confirmed

## AUD-6: Decoded audio is kept as f64, and the decoded-stems map is never evicted

- **Severity**: high
- **Location**: `crates/mix-analysis/src/flac_io.rs:18-22` (`left`/`right: Vec<f64>`); `crates/mix-engine/src/service.rs:48-49` (`decoded_tracks`, `stems_decoded`), `:210-221` (each `play_range` adds to both); `crates/mix-engine/src/renderer.rs:562-564` (`ensure_window_tracks_decoded` prunes `cache` but never `stems_map`); `service.rs:383-386` (pruned only to "tracks in the script").
- **What's wrong**: A 5-minute 44.1 kHz track is 13.2 M frames × 2 channels × 8 bytes, about 212 MB as f64. With stems it is five times that, about 1 GB. `EngineService.decoded_tracks` keeps up to `max(8, window)` tracks between playbacks (about 1.7 GB even when idle), and the playing engine has its own LRU of 8 plus the prefetch-ready set. `stems_decoded` grows with every `play_range` window and every `refresh_stems`, and it is only trimmed to "every track in the script". Because the engine copies the service's stems map (AUD-1), its own LRU can't free those stems either.
- **Scenario**: The user has split stems for a 30-song set and previews it by clicking around the timeline. Each click adds about 1 GB per new song with stems. After a dozen songs a 16 GB machine is swapping, the producer thread stalls on page faults, and playback drops out. A later stem split (2 GB) or analysis can get the app OOM-killed on Linux.
- **Fix**: (1) Store decoded sources as `Vec<f32>` (or interleaved `Box<[f32]>`) and convert to f64 per block in `read_source_slice_signed`. That halves every cache, and f32 is lossless for 24-bit sources. (2) Put the decoded audio in a single LRU with a byte budget (for example 1.5 GB) that holds sources and stems together, shared by the service and the engine, and evict stems with their track. (3) Free `decoded_tracks` and `stems_decoded` when playback stops. Overlap: Performance covers decode speed, this finding is only about residency.
- **Effort**: M
- **Confidence**: confirmed (growth path); the GB figures are computed from the code, not measured.

## AUD-7: The transport mutex is held across a producer join, device open and pre-fill, blocking the main-thread cursor poll

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:1910-1918` (`play_range` holds `tp_guard` while the previous transport is dropped, then through `start_live`), `:1936-1941` (`stop_playback` drops `tp` while `tp_guard` is held), `:1955-1957` (`get_cursor`, sync, so on the main thread, polled every 33 ms by `project.svelte.ts:1472-1489`), `:1926-1932` (`pause_playback`, also sync); `crates/mix-engine/src/player.rs:253-259` (`Drop` joins the producer); `crates/mix-engine/src/prefetch.rs:76-86` (`take` waits on a condvar, with no stop check).
- **What's wrong**: Dropping a `PreviewTransport` joins the producer thread. That thread may be inside `next_block`, either waiting in `Prefetcher::take` for a decode to finish or decoding a file itself (AUD-8), and `stop()` can't interrupt either. `start_live` then opens the device (on CoreAudio this can take hundreds of ms, more with Bluetooth), builds the stream and renders two blocks. All of this happens with the transport mutex held, and the main thread's `get_cursor` and `pause_playback` block on that same mutex.
- **Scenario**: The user presses Stop or clicks a new spot on the timeline just as the next song is due. The producer is waiting on a 2–3 s decode, so the join waits too. For those seconds the window can't repaint or take input, because the 33 ms cursor poll is stuck on the lock on the main thread.
- **Fix**: Never drop or build a transport under the lock: `let old = tp_guard.take(); drop(tp_guard); drop(old);` (or move `old` to a background thread), and build the new transport before locking just to swap it in. Make `get_cursor` and `pause_playback` lock-free: keep an `ArcSwapOption<TransportHandle>` that holds only the atomics (`cursor`, `paused`, `finished`, `sample_rate`). Give `Prefetcher::take` a stop or timeout check (`wait_timeout` plus `state.stop`).
- **Effort**: S
- **Confidence**: confirmed

## AUD-8: The producer thread blocks on file I/O and whole-file decodes, so audio drops out

- **Severity**: medium
- **Location**: `crates/mix-engine/src/renderer.rs:793-848` (`ensure_track_sources`, called from `next_block` at `:1065`), `:816` (`prefetch.take` may wait), `:822-844` (synchronous `decode_and_resample_track` plus `decode_track_stems` on a prefetch miss), `:799-812` (stems decoded synchronously for a resident track), `:478` (`fingerprint_file` opens, reads and seeks the file on every activation of a track with no stems); `prefetch.rs:76-86`.
- **What's wrong**: The cpal callback is real-time safe, but the producer feeding it has only a 370 ms buffer, and on a prefetch miss it decodes and resamples whole files: about 1 s per track, several seconds with four stems. `take()` also blocks on the condvar while the worker is still decoding that very track. The prefetcher handles the planned timeline, but v1 timeline edits have no lock window: `edit_script` publishes straight to the engine, so a song dropped to start one second from the playhead is always a miss. The worker also can't preempt the decode it is on, so a newly wanted, nearer song waits behind a farther one.
- **Scenario**: While the mix plays, the user drags a 44.1 kHz song with stems into the v1 timeline two bars ahead of the playhead. When it starts, the producer spends 3–5 s decoding and resampling five files. The ring underruns, and the user hears seconds of silence, then playback resumes with the playhead jumping.
- **Fix**: The producer should never decode. On a miss, `ensure_track_sources` should ask the prefetcher at top priority (`want_now(id)`) and play silence for that placement until the audio is ready, then join at the right source position, which `seek_to_source_beat` already supports. Replace the blocking `take` with `try_take`. Cache "no stems for this hash" in `ActivePlacement` creation so a stem-less track doesn't call `fingerprint_file` on every activation. For v1, publish edits that start within about 8 s of the playhead only once the prefetcher reports the track ready, or reject them the way `mix_set::check_live_edit` does.
- **Effort**: M
- **Confidence**: confirmed for the code path; the length of the dropout depends on the machine.

## AUD-9: Output stream errors are only logged; a sample-rate change or lost device kills playback silently

- **Severity**: medium
- **Location**: `crates/mix-engine/src/player.rs:195` (`|err| eprintln!("cpal stream error: {err}")`), `:268-277` (`open_default_output` keeps the device's `StreamConfig` but drops its `SampleFormat`); cpal 0.18.2 `src/host/coreaudio/macos/mod.rs:175-181, 218-226` (on a nominal-rate change cpal pauses the stream and reports `StreamInvalidated`).
- **What's wrong**: cpal reports device loss, sample-rate changes and invalidated streams only through the error callback, and the app just prints them. When cpal pauses the stream, nothing is popped, so the cursor stops and `is_playing` stays `true` (AUD-3). Nothing re-opens the device. Separately, `build_output_stream` is always called with `f32` samples while the device's native format is ignored. On an ALSA `hw:` default device that only accepts S16/S32, opening the stream fails outright.
- **Scenario**: During playback the user opens Ableton or Audio MIDI Setup and the interface switches from 48 to 44.1 kHz. cpal pauses the stream; the app goes silent with a frozen playhead and a play button that still shows "playing". Unplugging a USB DAC on Linux does the same.
- **Fix**: Have the error callback store the error kind in an `AtomicU8` on the transport. Have `get_cursor` report it. On `StreamInvalidated` or `DeviceNotAvailable`, rebuild the stream from a supervisor (the UI poll or a small watcher thread): re-query `default_output_config`, rebuild the `RingFeeder` at the new rate, and keep the same engine and ring. Pick the sample format from `supported_output_configs()` (prefer F32, else I16 with conversion).
- **Effort**: M
- **Confidence**: confirmed for the swallowing; the macOS behaviour is from cpal's source, not tested.

## AUD-10: A GPU panic kills the stem-splitter thread, and the queue stalls for good

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:126-231` (the stem worker loop; `split_and_cache` at `:152` is not in `catch_unwind`, unlike the analysers at `:100-102`); `crates/mix-stems/src/engine.rs:228-233` (GPU `separate_with_listener` runs with the `loaded` mutex held and is not wrapped, while GPU *init* is, at `:151`); `cubecl-wgpu-0.9.0/src/compute/*` (37 `panic!`/`expect`/`unwrap` sites); `crates/mix-engine/src/library.rs:597-610` (`next_stem_pending`).
- **What's wrong**: (1) A panic anywhere in GPU separation (a lost device, an out-of-memory error, a cubecl `expect`) unwinds through `separate_stereo`, poisoning `StemEngine::loaded`, and out of the only stem worker thread. The entry stays `Splitting`, nothing calls `mark_stem_failed`, and every later request waits on a condvar no thread is listening to. After a restart the entry is re-queued (`library.rs:223-226`) and panics again. (2) `next_stem_pending` always picks the oldest `Queued` entry. If its `content_hash` is `None` and fingerprinting fails, it returns `None` without changing that entry's status, so every entry behind it waits forever.
- **Scenario**: A large song exhausts GPU memory on an 8 GB MacBook. The progress bar freezes at "Separating 12/40 (Metal)" and no other song is ever split this session. The next launch splits the same song first and fails the same way.
- **Fix**: Wrap the whole job in the worker, `let result = catch_unwind(AssertUnwindSafe(|| stem_cache.split_and_cache(..))).unwrap_or_else(|_| Err(StemsError::Runtime("stem split panicked".into())));`, and in `StemEngine` treat a poisoned `loaded` as "reinitialise" (`lock().unwrap_or_else(PoisonError::into_inner)` and reset to `None`). Also wrap the GPU `separate_with_listener` itself in `catch_unwind`, so the existing CPU fallback runs on a panic too. In `next_stem_pending`, mark an entry `Failed("file can't be read")` when it can't be fingerprinted, instead of returning `None`.
- **Effort**: S
- **Confidence**: confirmed for the missing panic handling; whether the GPU stack actually panics is likely.

## AUD-11: Live setlist edit: the playhead is checked before a slow analysis, and edits aren't serialised

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/v2.rs:613-626` (`live_before` reads the playhead, `apply_edit` may then analyse new songs via `identify`, and `live_check` and `publish` use the stale playhead); `crates/mix-set/src/live.rs:23` (`STARTED_GUARD_BEATS = 2.0`); `v2.rs:593-606` (`commit`: read, modify and write the setlist file with no lock held across it).
- **What's wrong**: The live-edit guard assumes the edit reaches the engine within about 2 beats of the playhead snapshot. `Insert` and `Replace` analyse unanalysed files between the snapshot and the publish, which takes many seconds. A song that was "future" at the snapshot may have started by the time the new mix is published. Separately, `setlist_edit` is `async`, nothing holds a lock from `Loaded::open` to `commit`, and the UI's `run()` doesn't block a second edit. Two quick edits therefore both read the same file, and the later write wins.
- **Scenario**: The next song starts 20 beats ahead (outside the 16.5-beat lock). The user replaces it with an unanalysed file, and analysis takes 15 s (about 31 beats at 124 BPM). The publish passes the check against the old playhead, but the old song has already started. The engine's `plays_the_same` fails and it cuts mid-transition to the replacement song, seeked 11 beats in. With two fast edits, the setlist file ends up with one of them while the engine plays the other.
- **Fix**: Analyse first (`identify` for every path), then take a per-setlist `Mutex<()>` held from `Loaded::open` through `commit`, and only then read the playhead and run `live_check` and `publish`. In other words, move `live_before` after `apply_edit` and keep only the cheap compile inside the critical section.
- **Effort**: S
- **Confidence**: confirmed (ordering); the cut itself follows from `renderer.rs:909-924`.

## AUD-12: Async v2 commands do minutes of blocking work on Tokio worker threads

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/v2.rs:740-756` (`setlist_export` renders the whole set inside the `async fn`), `:609-611` (`setlist_edit`, which can run analysis), `:497-499` (`setlist_import`), `:641-643`, `:923-925`, `:956-958`, `:1047-1055` (the transition commands, all with file I/O and compiles). Compare `main.rs` (`play_range`, `bounce_placements`), which correctly use `spawn_blocking`.
- **What's wrong**: An `async fn` command whose body is fully synchronous ties up a Tokio worker for its whole duration. `setlist_export` holds one for the length of a full render (minutes). Tauri's runtime has as many workers as there are cores, and every async command, including `play_range`, `stop_playback`, `song_art` and `song_cover`, needs a free worker to be polled.
- **Scenario**: On a 4-core Linux laptop, an export is running and the user adds three unanalysed songs to the setlist. With all four workers blocked, Stop (an async command) doesn't respond until one finishes, and album art stops loading.
- **Fix**: Wrap each body in `tauri::async_runtime::spawn_blocking(move || ..).await`. The impls take `&V2State`, so either clone the state into `Arc`s (store `V2State` as `Arc<V2State>` in `manage`) or use `#[tauri::command(async)]` on a sync fn, which Tauri runs on the blocking pool. For export, also add a cancel flag.
- **Effort**: S
- **Confidence**: confirmed

## AUD-13: Library import holds the index mutex for the whole folder walk

- **Severity**: medium
- **Location**: `crates/mix-tauri/src/main.rs:241-251` (`import_paths` holds `self.index.lock()` around `import_into`); `crates/mix-engine/src/library.rs:330-438` (a recursive walk, then `fingerprint_file`, `read_display_metadata` and `try_load_cached` for every file); `main.rs:1808-1810` (`get_library`, sync, on the main thread); `v2.rs:53-55` (every v2 command reads the library through the same lock).
- **What's wrong**: Importing a large folder does per-file I/O for thousands of files while holding the index mutex. Meanwhile the analysers, the stem worker's progress callback (`main.rs:197-205`), `get_library` on the main thread and every v2 command block on that mutex.
- **Scenario**: The user imports a 5,000-track music folder from a NAS. For a minute or more the window freezes whenever the library panel refreshes, and setlist edits hang.
- **Fix**: Scan without the lock: collect paths and compute `(hash, metadata, cached analysis)` per file in the `spawn_blocking` task, then take the lock once to merge the results. `persist()` should serialise under the lock but write the file after releasing it, which also helps `mark_ready`.
- **Effort**: M
- **Confidence**: confirmed

## AUD-14: Pause, stop and underruns cut straight to zero (clicks)

- **Severity**: medium
- **Location**: `crates/mix-engine/src/player.rs:168-171` (pause or stop does `data.fill(0.0)`), `:177-179` (an underrun writes zeros mid-buffer); resume starts at full level.
- **What's wrong**: The callback goes from signal to silence in one sample on pause or stop, and back on resume. An underrun inserts a hole the same way. Any mid-waveform step produces an audible click.
- **Scenario**: Pausing in the middle of a bass-heavy section gives a sharp pop. Resuming gives another.
- **Fix**: Keep a gain ramp in the callback (no allocation needed): `target = if paused {0.0} else {1.0}` and step `gain` by `1/(0.005*rate)` per frame. Only stop popping from the ring once `gain` reaches 0, so resume continues from the exact sample. Have `stop()` request the ramp and set `stopped` once it reaches 0. For underruns, fade out the last ~64 frames and fade back in.
- **Effort**: S
- **Confidence**: confirmed

## AUD-15: Loop wrap: a hard cut, plus up to 511 zero samples per pass when resampling

- **Severity**: medium
- **Location**: `crates/mix-engine/src/renderer.rs:1144` (the final block before the loop end is short), `:888-896` (`reset_to_start` clears all placements and resets deck DSP state); `crates/mix-dsp/src/resampler.rs:127-138` (`StreamResampler::process` zero-pads the input to `chunk_size`); `crates/mix-engine/src/player.rs:187-189` (the cursor wraps at exactly `total_frames`).
- **What's wrong**: (1) The loop jumps from the end of the range back to the start with no crossfade, and `deck.reset()` zeroes the filter, EQ and effect state at the same instant, so each pass clicks. (2) When the device rate differs from the mix rate (44.1 kHz projects on most Macs, which run at 48 kHz), the short last block is padded with zeros up to 512 frames before resampling. Every pass therefore inserts up to about 11 ms of silence, and since the cursor wraps at the unpadded length, the displayed playhead drifts further from the audio on each pass.
- **Scenario**: Looping an 8-bar phrase to audition a transition gives a tick and a short gap at each repeat. After 20 passes the playhead is visibly ahead of the audio.
- **Fix**: Have `StreamResampler::process` take a variable-length input (`SincFixedIn::process_partial_into_buffer` for the final chunk) or keep leftover input between calls, and never pad mid-stream. For the loop, render about 5 ms past the loop end and crossfade it into the first block after the wrap. Don't `reset()` the deck DSP at the wrap; let the crossfade cover the transient.
- **Effort**: M
- **Confidence**: confirmed

## AUD-16: A poisoned mutex is never recovered: one panic disables the app until restart

- **Severity**: medium
- **Location**: every `state.engine.lock().map_err(|e| e.to_string())?` in `crates/mix-tauri/src/main.rs` and `v2.rs` (for example `main.rs:464, 1101, 1905`); the analyser and stem threads exit on poison (`main.rs:89-92, 109-112, 134-137, 210-213`); startup `expect`s at `main.rs:2094-2097`; `crates/mix-engine/src/prefetch.rs:55` (`.expect("spawn prefetch thread")`, reached under the engine lock from `create_live_engine`).
- **What's wrong**: Any panic while one of these locks is held (an out-of-range index in a script edit, the prefetch spawn `expect`) poisons it. From then on every command returns "poisoned lock: another task failed inside", and the background analysers quietly exit. A panic inside a sync command also unwinds on the main thread, which on macOS will likely abort the app. A cache directory that can't be created makes the startup `expect` crash the app with no dialog.
- **Scenario**: One edit hits an indexing bug in the DSL layer. The error toast appears, and after that every action, including Play and Save, fails with the same poison message until the user restarts. Library analysis also stops for the rest of the session.
- **Fix**: Use `parking_lot::Mutex` (no poisoning), or a helper `fn lock<T>(m: &Mutex<T>) -> MutexGuard<T> { m.lock().unwrap_or_else(PoisonError::into_inner) }` and keep the state consistent by only assigning the new compiled state after success, which `compile_text` already mostly does. Run edits under `catch_unwind` at the command boundary. Replace the startup `expect`s with a dialog and a fallback to `std::env::temp_dir()`. Return an `Err` from `Prefetcher::start` instead of panicking. (Overlap with Rust core: the panics themselves are theirs, recovery is mine.)
- **Effort**: S
- **Confidence**: confirmed (behaviour of std `Mutex`); the abort on panic in a main-thread command is likely.

## AUD-17: No denormal or NaN hygiene in IIR and feedback paths

- **Severity**: low
- **Location**: `crates/mix-dsp/src/eq.rs:72-77` (DF2T biquads, run every block for every deck, idle or not, via `graph.rs:493-499`), `fx.rs:43-103` (ping-pong delay, comb and allpass feedback), `filter.rs:14-33` (SVF state), `limiter.rs:43-74`; no `is_finite` check before the cast at `player.rs:45-46`.
- **What's wrong**: The code never flushes subnormals: no FTZ/DAZ, no DC offset, no `if x.abs() < 1e-20 { 0.0 }`. Once a deck goes idle or a send stops, filter and feedback states decay geometrically. With feedback above 0.5, round-to-nearest keeps them stuck at the smallest subnormal instead of reaching zero, so the buses keep processing subnormals for the rest of the session. On x86-64 (the Linux machine) each such operation costs about 100 cycles. Apple Silicon is largely unaffected. Similarly, a NaN that enters any IIR state stays there until `reset()` and goes straight to the device.
- **Scenario**: On the Linux box, after a reverb throw early in a 2-hour set, CPU use of the producer thread rises several minutes later and stays high. On a slower machine that eats the margin AUD-8 relies on.
- **Fix**: Add `#[inline] fn flush(x: f64) -> f64 { if x.abs() < 1e-30 { 0.0 } else { x } }` to the stored state in `Biquad::process`, `CombFilter`, `AllpassFilter`, the delay feedback and the SVF. Alternatively set FTZ/DAZ on the producer thread at start (`_mm_setcsr` on x86-64; FZ in FPCR on aarch64). In `push_slice`, replace non-finite values with 0 and raise a counter so the UI can report "DSP produced NaN".
- **Effort**: S
- **Confidence**: likely (no profiling done)

## AUD-18: Unsmoothed jumps: placement restarts on edit, filter-bypass switch, roll toggle, send levels

- **Severity**: low
- **Location**: `crates/mix-engine/src/renderer.rs:904-925` (a live edit drops and re-creates playing placements when `tempo_continues` or `plays_the_same` fails, for example a gain-trim change at `:1161`); `crates/mix-dsp/src/filter.rs:78-81` (`DjFilter::process` returns at `Bypass` with no wet ramp, and `apply_automations` forces `Bypass` when a sweep ends, `renderer.rs:1440-1452`); `insert_fx.rs:281-315` (beat roll switches instantly, with hard loop boundaries); `graph.rs:519-536` (send level applied per block, unsmoothed).
- **What's wrong**: Gain and fader are smoothed (`graph.rs:299-312`), but several other transitions are steps. When a placement is re-created it restarts the RubberBand stretcher from a fresh seek with no crossfade from the old instance. A filter whose cutoff curve ends anywhere but fully open snaps straight to dry. The roll toggles on a block boundary. Send levels jump every block (11.6 ms at 44.1 kHz).
- **Scenario**: In the v1 timeline the user nudges the gain trim of the playing song: a click and a brief phasey smear. A low-pass sweep that ends at 400 Hz jumps to full brightness in one sample.
- **Fix**: When a placement is replaced, keep the old `ActivePlacement` for one block and equal-power crossfade into the new one (and smooth `lufs_gain`). Give `DjFilter` a wet smoother and treat `Bypass` as "ramp wet to 0, then stop processing", like `SweepFilter` already does. Use `OnePoleSmoother` for send levels and add 2–3 ms fades at roll boundaries.
- **Effort**: M
- **Confidence**: confirmed

## AUD-19: Old prefetch threads keep decoding after every seek

- **Severity**: low
- **Location**: `crates/mix-engine/src/prefetch.rs:89-96` (`Drop` sets `stop` but doesn't join or cancel), `:98-144` (`stop` is only checked between tracks); `service.rs:228` (every `play_range` starts a new `Prefetcher` thread).
- **What's wrong**: Every seek (`play_range`) builds a new engine and prefetch thread. The previous worker finishes its current decode (seconds, and up to about 1 GB with stems at f64) before it notices `stop`.
- **Scenario**: The user clicks around the timeline six times in a few seconds. Six decode threads run at once, using memory and CPU, and the newest producer underruns (AUD-8).
- **Fix**: Share one prefetcher per `EngineService` across transports, with `want()` replacing the list. Or pass a cancel `Arc<AtomicBool>` into `decode_and_resample_track` and `decode_track_stems` and check it between FLAC frames and resampler chunks.
- **Effort**: S
- **Confidence**: confirmed

## AUD-20: Swallowed errors change what the user hears or leave them uninformed

- **Severity**: low
- **Location**: `crates/mix-engine/src/renderer.rs:478-491` (`decode_track_stems` returns `Ok(None)` when a fingerprint or stem decode fails); `prefetch.rs:126` (`.ok().flatten()`); `service.rs:390` (`let _ = ensure_placed_tracks_stems_decoded`); `main.rs:224, 303` (`let _ = eng.refresh_stems()`); `main.rs:504-507` (`open_last_project`: `Err(_) => Ok(None)`); `main.rs:82, 126` (`let _ = thread::Builder::spawn(..)`); `library.rs:286-314` (`let _ = write_atomic(..)` for the index and organisation files).
- **What's wrong**: A corrupt or partly deleted stem cache makes the engine silently play the full mix, which ignores every stem automation. A failed library save (disk full, permissions) loses changes without notice. A last project that fails to parse opens as an empty app. A worker thread that fails to spawn means the library is never analysed.
- **Scenario**: One stem FLAC in the cache is truncated. The user's "vocals out" transition plays with vocals, and nothing hints that the stems are broken. Re-splitting would fix it, but the UI still shows the stems as Ready.
- **Fix**: Return `Err` from `decode_track_stems` on a failed decode of a cached entry. Have the caller mark the library entry `stem_status = Failed("stem cache unreadable")` and log it. Surface persistence failures as an `error` field in `LibrarySnapshot`. In `open_last_project`, return the error so the UI can say "couldn't reopen X: …". Propagate spawn failures from `LibraryWorker::start` to setup.
- **Effort**: S
- **Confidence**: confirmed

---

## Strengths to keep

- **A real-time-safe callback.** The cpal data callback (`player.rs:166-194`) takes no locks, does no allocation, logging or syscalls, and reads from a wait-free `AtomicU64` SPSC ring written without `unsafe` (`player.rs:12-67`). Handling mono and multichannel devices in `write_frame` is correct.
- **No mismatched sample rates.** Files are resampled to the mix rate at decode (`renderer.rs:455-470`), and the mix is resampled to the device's current rate (`player.rs:262-277`). The device is never retuned, which avoids CoreAudio retuning other apps. Mono and multichannel FLAC are folded to stereo at decode.
- **Non-blocking hot reload in the producer.** It uses `try_read` on `live_mix`/`live_stems` (`renderer.rs:900, 942`), so the UI's writer can never stall it, and placements that still play the same audio keep their state across an edit (`renderer.rs:909-924`).
- **Containing panics where it was thought about.** The analysers and the prefetcher use `catch_unwind` and always clear their "busy" state (`main.rs:100-112`, `prefetch.rs:122-141`), and GPU init falls back to CPU (`mix-stems/src/engine.rs:151-182`).
- **The `bounce_placements` pattern** (`main.rs:1544-1691`): snapshot under the lock, render and analyse without it, then re-lock and commit only if the script is unchanged. Use this as the template for AUD-2, AUD-5 and AUD-11.
