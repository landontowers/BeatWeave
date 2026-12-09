# BeatWeave — GUI Architecture & Design Document

> **Status:** V1 GUI Architecture Reference  
> **Scope:** Tauri v2 desktop host (`mix-tauri`), Svelte 5 + TypeScript frontend (`ui/`), Canvas/WebGL2 waveform & automation timeline, bidirectional `.mix` DSL sync, `SetlistView` (`.set` & `.chain` support, `File ▾` menu, left-rail transitions, `.djmix.zip` bundles), Transition Editor (`SetlistBar`), live playback status, and `DiagnosticsModal` (timestamped `.log` + separate `.md`/clipboard feedback).  
> **Related:** [BACKEND_DESIGN.md](BACKEND_DESIGN.md) | [DESIGN_LANGUAGE.md](DESIGN_LANGUAGE.md)

---

## 1. Design Goals & Architectural Principles

1. **Thin Frontend, Smart Backend:** The UI owns **zero** DSP, beatgrid math, or DSL parsing. All state derives from `mix_engine::ProjectSnapshot`, `WaveformPeaks`, and backend events over Tauri IPC.
2. **60fps Canvas Performance:** Waveforms, beatgrid overlays, playheads, and timecoded automation curves render on HTML5 `<canvas>` (not thousands of SVG/DOM nodes) so zooming and scrubbing multi-hour sets stay fluid.
3. **True Bidirectional DSL ↔ GUI Sync:** Dragging a keyframe slider or nudging a track placement patches the `.mix` file in place via `AstOrigin` spans (`mix_dsl::apply_patch`), preserving comments, formatting, and templates. External edits in VS Code/Neovim reload automatically.
4. **Usability & Rapid Auditioning First:** One-click transition preview with pre/post-roll, seamless loop-auditioning while tweaking EQ/filter curves, deck soloing, and click-track beatgrid verification.
5. **N-Deck & v3 Live Ready:** Deck lanes and mixer strips are data-driven from `CompiledMix.decks` and `CompiledMix.fx_buses`—scaling from 2 decks to 4+ decks or v3 live controls without layout rewrites.

---

## 2. Workspace & Frontend Stack

```text
DjMixScripter/
├── crates/
│   ├── ... (existing backend crates: mix-types, mix-dsp, mix-analysis, mix-dsl, mix-engine, mix-cli)
│   └── mix-tauri/              # Tauri v2 host crate wrapping EngineService
│       ├── Cargo.toml
│       ├── tauri.conf.json     # Embeds ../../ui/dist: build the UI before this crate
│       └── src/
│           └── main.rs         # AppState + every #[tauri::command] handler
└── ui/                         # Svelte 5 + TypeScript + Vite frontend
    ├── package.json
    └── src/
        ├── ipc/                # Typed wrappers over Tauri invoke() (client.ts, types.ts)
        ├── stores/             # Reactive project (snapshot, undo/redo) and UI (viewport, dock) stores
        ├── lib/                # Pure helpers: manipSpecs.ts (parameter registry), wheel.ts (wheel
        │                       #   panning), effectRange.ts (range-clear selection)
        └── components/         # TopTransportBar, ConsoleDock, DeckHeaderColumn, TimelineCanvas,
                                #   MinimapNavBar, StatusFooter (see DESIGN_LANGUAGE.md §7)
```

The planned `notify` watcher, CodeMirror pane and template popovers below are not built yet.

### Stack Rationale
- **Tauri v2:** Native desktop window, direct Rust `EngineService` calls without HTTP/port/CORS boilerplate, and `tauri::ipc::Channel` for low-overhead 60 Hz playhead streaming.
- **Svelte 5 + TypeScript:** Fine-grained signals keep slider/cursor updates fast without virtual-DOM diffing overhead during audio playback.
- **CodeMirror 6:** Lightweight embedded `.mix` editor with custom syntax highlighting, inline diagnostic squiggles, and jump-to-span integration.

---

## 3. Tauri IPC Contract (`mix-tauri`)

### 3.1 Commands (Frontend → Backend)

| Command | Payload | Returns | Purpose |
| :--- | :--- | :--- | :--- |
| `open_project` | `{ path: string }` | `ProjectSnapshotDto` | Loads `.mix`, analyzes/caches FLACs, compiles IR. |
| `update_script_text` | `{ text: string, save: boolean }` | `ProjectSnapshotDto` | Re-parses & compiles edited `.mix` text; optionally writes to disk. |
| `apply_ast_patch` | `{ patch: AstPatchDto }` | `ProjectSnapshotDto` | Patches a keyframe/span/template arg in `.mix` (`UpdateKeyframe`, `DeleteKeyframe`, `DeleteStatements`, `ReplaceSpan`, `UnrollTemplate`), compiles, and saves only if it compiled. |
| `add_effect_keyframe` | `{ deck: string, beat: number, path: string, value: string }` | `ProjectSnapshotDto` | Adds a `set <path> = <value>` keyframe at mix `beat`. It joins the owning song on `deck`, timed on the song's grid (see BACKEND_DESIGN §5.4); with no song there it is a deck-wide statement; `tempo` is always mix-wide. |
| `move_song_placement` | `{ placement_id, new_deck, new_start_beat }` | `ProjectSnapshotDto` | Moves a song in time and/or to another deck; its effects move with it. |
| `trim_song_placement` | `{ placement_id, new_start_beat, new_cue_in_beat, new_duration_beats }` | `ProjectSnapshotDto` | Trims or re-expands a song; effects stay on the same audio. |
| `split_song_placement` | `{ placement_id, split_beat }` | `ProjectSnapshotDto` | Splits a song in two; each effect goes to the part its first keyframe falls in. |
| `combine_split_placements` | `{ left_id, right_id }` | `ProjectSnapshotDto` | Joins two touching parts of a split song (same deck, song, stretch, sync, BPM and gain, continuous in time and audio) back into one `play` block, keeping both parts' effects. |
| `copy_songs` | `{ placement_ids: number[] }` | `CopiedSong[]` | Each song's whole `play` statement with its effects (deck effects wholly inside it adopted, as a move would), its track's properties and its file made absolute, earliest first. Changes nothing; the UI keeps the result in `projectStore.clipboard` across projects. |
| `paste_songs` | `{ songs: CopiedSong[], at_beat, deck? }` | `ProjectSnapshotDto` | Writes the songs back with the earliest at `at_beat`, keeping their spacing. With `deck`, the earliest goes on it and the others keep their deck offsets (wrapping). Without, they keep their decks if free over their spans, else the first rotation of the decks that is, else their own. A track declaring the same file with the same properties is reused; otherwise it is declared again under a free id, its path written relative to the script where possible. |
| `insert_song_after` | `{ placement_id, flac_path, bpm_override?, downbeat_override? }` | `ProjectSnapshotDto` | Analyzes the file (cached) and puts it right after the song with no overlap: it starts at that song's end and the next song (the earliest other song starting after the song's start and ending after its end) starts at the new song's end; that song and every later one move back by whole bars (`song_edit::plan_insert_after`), keeping decks and effects. The new song is cut short only if it would run past where the next song lands. Deck: the first deck other than the song's that is free over its span, else the song's own. |
| `replace_song` | `{ placement_id, flac_path, bpm_override?, downbeat_override? }` | `ProjectSnapshotDto` | Analyzes the file and plays it in the song's place: same deck, start and end (shorter if the file is), same stretch mode. A lead-in (negative `cue_in`) is kept up to the new song's own intro so the downbeats line up. The old `play` statement and its effects are removed. |
| `bounce_placements` | `{ placement_ids: number[] }` | `ProjectSnapshotDto` | Renders two or more songs exactly as they sound (effects, sends, crossfader, limiter; the limiter's lookahead removed) into a new FLAC in `combined/` beside the script, and replaces them with one `play` of it. The file starts on the bar line at or before the first song and is declared at the mix's tempo, with `downbeat = 0s` and `lufs` = the target, so it plays at the level it was rendered at; the clip ends at the last song's end or later while an effect tail still sounds (up to 16 beats). It lands on the first song's deck if free over its span, else the first free deck. Refused if the tempo changes across the selection. Runs off the engine lock and refuses to save if the script changed meanwhile. |
| `loop_song_region` | `{ placement_id, loop_start_beat, loop_end_beat, loop_count }` | `ProjectSnapshotDto` | Repeats a region of a song; effects in the region stay on the first pass. |
| `remove_song_placement` / `set_placement_pitch_mode` | `{ placement_id, … }` | `ProjectSnapshotDto` | Deletes a song with its effects / changes only its `pitch_mode`. |
| `unroll_template` | `{ call_id: number }` | `ProjectSnapshotDto` | Expands `apply template(...)` into explicit `ramp` statements in `.mix`. |
| `analyze_track` | `{ path: string }` | `TrackAsset` | Runs `AnalysisCache::load_or_analyze` for a newly dropped FLAC file. |
| `get_waveform_peaks` | `{ track_id: string, start_sample: number, end_sample: number, buckets: number }` | `Uint8Array` (RGBA texels) | Returns downsampled RGBA8 peak texels (`low`, `midHigh`, `envelope`, `rms`). |
| `play_range` | `{ start_sec: number, end_sec?: number, loop_range: boolean, options: RenderOptionsDto }` | `void` | Starts/restarts non-blocking `cpal` preview playback. |
| `pause_playback` | `{}` | `void` | Pauses active preview playback. |
| `seek_playback` | `{ sec: number }` | `void` | Seeks preview playhead (re-renders slice or jumps within buffer). |
| `stop_playback` | `{}` | `void` | Stops playback and resets cursor to loop/range start. |
| `set_debug_flags` | `{ click_track: boolean, solo_deck?: string }` | `void` | Updates live audition debug flags. |
| `render_bundle` | `{ name: string, from_sec?: number, to_sec?: number, options: RenderOptionsDto, export_cue: boolean, format?: 'flac' \| 'mp3' }` | `string` (`export_dir`) | Renders full mix or slice into `exports/<name>/` (`.flac` or `.mp3` + optional `.cue`/tracklists). |
| `cancel_job` | `{ job_id: string }` | `void` | Cancels an in-progress FLAC render job. |

Also implemented: `set_deck_count`, `add_song_to_deck`
(writes the track path relative to the script when it can), `set_track_bpm`, `set_tempo_mode`,
`set_fx_default`, `clear_analysis_cache`, `beat_to_seconds`, `cancel_export`, and `get_cursor`
(the UI polls the cursor instead of a Channel), plus all `v2.rs` setlist, set-chain (`chain_new`, `chain_edit`), transition, bundle (`setlist_export_bundle` with `include_songs`/`include_stems`, `setlist_import_bundle`), and diagnostics/feedback (`diag_summary`, `diag_export_log`, `diag_log_event`, `feedback_save`) commands. Not built yet: `unroll_template` as its own command (reachable via `apply_ast_patch`), `analyze_track`, `seek_playback`, `set_debug_flags`.

### 3.2 Events & Channels (Backend → Frontend)

- **`PlaybackCursor`** *(60 Hz Tauri Channel while playing)*:
  ```ts
  interface PlaybackCursor {
    sample: number;
    sec: number;
    beat: number;
    bpm: number;
    is_playing: boolean;
  }
  ```
- **`JobProgress`:** `{ job_id: string, kind: "render" | "analyze", percent: number, message: string }`
- **`ProjectUpdated`:** `ProjectSnapshotDto` (emitted when external `.mix` file changes are detected).
- **`Diagnostics`:** `Array<{ severity: "error" | "warning", byte_start: number, byte_end: number, message: string }>`
- **`ClipWarning`:** `{ sample: number, sec: number, peak_db: number }`

---

## 4. State Management & Bidirectional Sync Flow

### 4.1 Optimistic Drag + Exact AST Patch Cycle
Dragging a timecoded slider keyframe must feel instantaneous (60fps) without re-parsing the `.mix` file on every mousemove:

1. **Pointer Down:** UI snapshots the selected `Keyframe` (`AstOrigin`, `time`, `value`).
2. **Pointer Move:** UI mutates a local **transient overlay** (`pendingKeyframeOverride`) so the canvas curve and live mixer knob move at 60fps.
3. **Pointer Up (Commit):** UI formats the new DSL snippet (e.g., `"65% at +4b"` or `"800Hz at 03:12.500s"`), sends `apply_ast_patch`, clears the transient overlay once `ProjectSnapshotDto` returns, and reconciles all `AstOrigin` byte spans.
   - A keyframe with `AstOrigin.song` set belongs to that song: the UI writes its time on the song's grid (`mix beat - (set_start_beat - cue_in)`) and does not let it be dragged before the song's beat 0. The Inspector's numeric `Beat` field does the same.
   - Every GUI edit pushes the previous script text onto the undo stack, so it can be undone.

### 4.1b Effects Belong to Songs
Effects are tied to the song they were drawn on, not to the deck:
- A new keyframe goes through `add_effect_keyframe`, which puts it in the owning song's `play`
  block (BACKEND_DESIGN §5.4).
- While a song is dragged, its keyframes are drawn as ghosts at the song's new place, and on
  drop `move_song_placement` carries them along. Trims, splits and loops keep them on the same
  audio; deleting a song deletes them.

### 4.1c Range Clear
`Shift+Drag` across the lanes draws a window over the decks it spans. On release, every effect
lying **wholly** inside the window is deleted with one `DeleteStatements` patch (undoable);
`Esc` cancels. The selection logic lives in `ui/src/lib/effectRange.ts`:
- An **effect** is a run of keyframes on one lane, from where the value leaves its resting
  (default) value to where it returns, or to the lane's last point, where every effect ends.
- An effect that starts before the window or ends after it is kept.
- The script is edited a statement at a time (`set`, a whole `ramp`, a preset, a template call),
  so a statement goes only when every keyframe it makes, on any lane, is inside a cleared effect.
  Otherwise the effects it touches stay whole. This is resolved by repeatedly dropping such
  effects until nothing changes.
- With one parameter selected in the Inspector, only that parameter's lanes are cleared; with
  `All`, every lane on the spanned decks.
- While dragging, the keyframes that would go are ringed and the window is labelled
  `Clear N effects`.

### 4.2 External Editor Sync (`notify` Watcher)
- `mix-tauri` watches the active `.mix` file path.
- Before `apply_ast_patch` or `update_script_text` writes to disk, `AppState` records a `last_self_write_hash` (BLAKE3) so the watcher ignores its own writes.
- When an external editor saves the `.mix` file, the watcher reloads, recompiles, and pushes `ProjectUpdated` (or `Diagnostics` if syntax is temporarily invalid—keeping the last valid `CompiledMix` playable until fixed!).

### 4.3 Template Grouping & Unrolling
- Keyframes whose `AstOrigin.template_call_id` is `Some(id)` render visually inside a **Template Bracket** (e.g. `bass_swap (32b, s_curve)`) with a locked/dimmed curve style.
- Clicking the bracket opens a compact popover to edit template arguments (`bars`, `curve`) via `ReplaceSpan`.
- Clicking **"Unroll to Curves"** invokes `unroll_template(call_id)`, expanding the `apply` call in `.mix` into explicit `ramp` statements whose individual keyframes can then be dragged freely.

---

## 5. Core UI Surfaces & Usability Workflows

### 5.1 Top Transport & Export Bar
- **Transport:** Play / Pause / Stop, **Loop Transition** toggle, current readout (`Bar 17.1 | 00:30.236 | 127.4 BPM`).
- **Debug Controls:**
  - **Click Track** toggle (overlays beat/downbeat metronome on preview).
  - **Solo Deck** pills (`All` | `A` | `B` | ...) to isolate one deck's stretch/EQ/filter output.
- **Export Actions:**
  - **Export Transition:** Opens pre-filled `exports/<name>/` dialog using the current selection/transition bounds.
  - **Export Full Mix:** Renders full set to `exports/<name>/` with `.flac`, `.mix`, `.cue`, and `.json`/`.txt` tracklist.

### 5.2 Multi-Deck Timeline & Waveform Canvas
- **Unified Ruler:** Displays both **Bars/Beats** (with shaded `TempoMap` ramp regions showing `127 → 132 BPM`) and **Wall-Clock Time** (`MM:SS`).
- **Dynamic Deck Lanes:** One lane per `DeckId` in `CompiledMix.decks`:
  - Renders `WaveformPeaks` (min/max envelope + RMS core) aligned to the `TempoMap` (visually stretching/compressing when a track's BPM is matched).
  - Draws vertical **Beatgrid Lines** (brighter on Bar 1 downbeats, subtle on beats 2/3/4).
  - **Snapping:** Dragging placements or keyframes snaps to `1/4 beat`, `1 beat`, or `1 bar` by default; holding `Alt` disables snapping for millisecond precision.
- **Wheel navigation:** Horizontal wheel input (a mouse side wheel, `Shift+Wheel`, a trackpad swipe) pans the timeline from anywhere in the arrangement: lanes, deck headers, the minimap, or the empty space below the decks. A vertical wheel zooms around the mouse beat over the lanes or ruler (or anywhere with `Ctrl`/`Cmd`). `ui/src/lib/wheel.ts` turns wheel events into pixels: 1:1 for smooth devices, but a lone notch moves at least 40 px, because macOS reports a slow side-wheel notch as about 4 px while WebKitGTK reports about 40.
- **Drag-and-Drop Track Import:** Dropping a `.flac` file onto a deck lane triggers `analyze_track` and inserts a `track` + `play` block into the `.mix` script.

### 5.3 Timecoded Automation Lanes & Virtual Mixer Strip
- **Expandable Automation Lanes:** Each deck can toggle lanes for `fader`, `eq.low/mid/high`, `filter.cutoff/resonance/mix`, `send.echo/reverb`, plus global `crossfader` and `tempo`.
- **Effect selection is a mode:** picking a parameter in the Inspector lets lane clicks draw it. `Esc`, clicking the selected parameter again, or its `×` deselects it; with none selected, clicks select, move and trim songs and never add points (existing keyframes can still be selected and dragged). See DESIGN_LANGUAGE §5.2.
- **Selecting and editing songs:** with no effect selected, a drag from empty lane space boxes songs: it selects those wholly inside its beat range on the decks it touches (`Ctrl/Cmd` adds; `placementSelection.ts`). Right-clicking a song opens the song menu: **Split at playhead** (every selected song the playhead is inside), **Combine clips** and **Delete**. Combine rejoins touching parts of a split song losslessly (`clipSplitSeam.ts`, `combine_split_placements`) and renders any other selection into one new file (`bounce_placements`). The menu also has **Copy**, **Cut** and **Paste at playhead** (`Ctrl/Cmd+C/X/V` in `App.svelte`; `copy_songs` / `paste_songs`), and with something copied a right-click on empty lane space opens a one-item menu, **Paste here**, at that beat and deck. With exactly one song selected the menu also offers **Insert song after…** and **Replace with…**: each sets `projectStore.libraryAction` and opens the Library, whose add buttons then read **Insert** / **Swap** under a banner with Cancel (`Esc` also cancels) and call `insert_song_after` / `replace_song`. Dropping a Library song onto a song with Ripple on or `Ctrl/Cmd` held inserts it after that song; the overlay marks that song's end while dragging.
- **Keyframe Interactions:**
  - **Double-click** on a lane → inserts a `ramp` point at `(snapped_beat, value)`.
  - **Drag** node → updates time/value with live numeric tooltip (`45% @ +12b`).
  - **Right-click** node → switch `CurveType` (`Linear`, `SCurve`, `Exponential`, `Logarithmic`, `Step`) or delete.
- **Timecoded Mixer Strip (Side/Bottom Inspector):**
  - Displays virtual faders, 3-band isolator EQ knobs, LPF/HPF cutoff/Q, and Echo/Reverb send knobs **following the playhead in real time**.
  - Clicking **"Punch Keyframe"** (or moving a knob while paused on a beat) inserts/updates a keyframe at the current playhead position.

### 5.4 Split `.mix` Script Editor & Diagnostics
- Collapsible CodeMirror 6 pane synced to the active `.mix` file.
- Clicking any placement or keyframe on the timeline highlights its `AstOrigin` byte range in the editor; clicking a diagnostic error jumps to the offending line.

---

## 6. Backend Additions Required for GUI Phase

Before/during **G1**, a few targeted additions to `mix-engine` and `mix-dsl` will support the interactive UI:

1. **Non-Blocking Preview Transport (`mix-engine::player`):**
   - Refactor `play_audio_blocking` into a `PreviewTransport` handle with `Arc<AtomicU64>` sample cursor, pause/resume/seek atomics, and loop-region bounds (`[loop_start, loop_end)`), plus a 60 Hz cursor callback for Tauri `Channel`.
2. **Dynamic Peak Slice Query (`mix-engine::service`):**
   - Add `get_waveform_peaks(track_id, start_sample, end_sample, target_buckets)` to re-bin cached `WaveformPeaks` to the exact pixel width of the GUI canvas.
3. **Template Unrolling (`mix-dsl::patcher`):**
   - Implement `UnrollTemplate { call_id }` in `mix-dsl` to render an `ApplyTemplateStmt` into formatted `ramp` / `set` statements in place.

---

## 7. GUI Implementation Milestones & Verification

1. **G1 — Tauri Host, IPC & Bundle Export:**
   - Scaffold `crates/mix-tauri` + `ui/` (Svelte 5 + TypeScript), wire `open_project`, `render_bundle` (into `exports/<name>/`), and `Diagnostics`.
   - *Verify:* Open a `.mix` from the (local, git-ignored) `examples/` folder in the desktop window and export a bundle via GUI button.
2. **G2 — Canvas Timeline, Waveforms & Non-Blocking Preview:**
   - Implement `PreviewTransport`, `get_waveform_peaks`, high-DPI `<canvas>` ruler/waveforms/beatgrid, zoom/pan, and `PlaybackCursor` playhead.
   - *Verify:* Smooth 60fps scrolling/zooming on 5-track mix; click-to-seek and loop-transition playback with solo/click-track toggles.
3. **G3 — Timecoded Automation Curves & Bidirectional DSL Sync:**
   - Implement expandable automation lanes, keyframe dragging, `apply_ast_patch`, `unroll_template`, virtual mixer strip, and CodeMirror 6 split pane + `notify` file watcher.
   - *Verify:* Dragging a fader keyframe updates `.mix` on disk preserving comments; editing `.mix` in an external editor updates the canvas immediately.
4. **G4 — Drag-and-Drop Track Import & Polish:**
   - Drag `.flac` onto deck lane → auto-analyze BPM/downbeat/key/LUFS → insert `track` + `play` blocks; keyboard shortcuts for DJ workflow (`Space` play/pause, `L` loop selection, `S` solo).

---

## 8. Setlist View, Transition Editor & Diagnostics UI

Alongside the direct `.mix` timeline editor, BeatWeave V1 provides a setlist-first workflow backed by `mix-tauri` commands (`commands/v2.rs` and `commands/diagnostics.rs`):

### 8.1 `SetlistView` (`.set` & `.chain`)
- **Split Header & `File ▾` Menu:** Houses setlist/chain name, Undo/Redo, Play/Export actions, and a consolidated `File ▾` menu for Open/Save `.set`, Import `.mix`, Create/Open `.chain`, Export/Import `.djmix.zip` bundles (with optional `include_songs` / `include_stems` toggles), and Render (24-bit FLAC or 320 kbps MP3).
- **Song Rows & Hover-Revealed Actions:** Each row displays track title, artist, BPM/key, and beat-grid override status; row actions (move, preview, remove, open grid editor) reveal on hover to keep the list uncluttered.
- **Left-Rail Transition Connectors:** Between consecutive songs, a left-rail connector badge shows the active transition variant name (or `Auto` / conflict warning), lets the user switch between saved variants for that `(from, to)` pair, or click through to edit the transition in the timeline workspace.
- **Set Chains (`.chain`):** Displays chained `.set` blocks as distinct sections while preserving per-set independence, with explicit cross-set transition connectors between the last song of set $N$ and the first song of set $N+1$.

### 8.2 Transition Editor Workspace & `SetlistBar`
- Clicking a transition connector opens the two-song transition workspace (`workspace.rs`) inside the standard Timeline/Waveforms/Automation view, showing a contextual **`SetlistBar`** above the timeline (naming the `from → to` pair, variant selector, `Resize Window` control, and `Save Transition` / `Back to Setlist` actions).
- Saving writes the `.trans` file (plus any newly added clips in `transitions/media/`) and immediately updates the setlist run status.

### 8.3 Live Playback Feedback (`NowPlaying` & Edit Horizon)
- During live set playback, the transport/footer shows the active track, next transition countdown, and prefetch status.
- Rows in `SetlistView` reflect the 4-zone edit horizon (**Played**, **Playing**, **Armed**, **Future**): Played/Playing rows are locked, Armed edits prompt/gate via `check_live_edit`, and Future rows/transitions remain freely editable without interrupting audio.

### 8.4 `DiagnosticsModal` (`Feedback` / `Logs` in `StatusFooter`)
- Accessible from `StatusFooter`, `DiagnosticsModal` separates:
  - **Logs:** Exports or copies the single timestamped `logs/djmixscripter.log` file (capturing errors, audio/render timings, and performance metrics).
  - **Tester Feedback:** Structured form for bug reports, annoyances, and feature requests exported separately as Markdown or copied to clipboard.
