# BeatWeave — Backend Architecture & Design Document

> **Status:** V1 Architecture Reference  
> **Scope:** Rust backend engine, custom `.mix` DSL + bidirectional AST, DSP pipeline, multi-format audio I/O (FLAC/WAV/MP3/M4A/OGG/AIFF input; 24-bit FLAC or 320 kbps MP3 export), beatgrid analysis, reusable transitions (`.trans`), setlists (`.set`), set chains (`.chain`), portable bundles (`.djmix.zip`), live playback engine, CLI, and transport-agnostic API for the GUI.  
> **Related:** [GUI_DESIGN.md](GUI_DESIGN.md) | [DESIGN_LANGUAGE.md](DESIGN_LANGUAGE.md)

---

## 1. Design Goals & Architectural Principles

1. **Single-Engine Reuse (Offline → Preview → Live Set):** All audio processing runs through a pull-based, fixed-block `AudioGraph` (`process_block`). Offline rendering calls it in a tight loop; live preview and live set playback call it from a `cpal` audio callback.
2. **Release-Grade Studio Quality:** Internal `f64` DSP states and summing, zero-delay-feedback (ZDF) filters with per-sample parameter smoothing, `librubberband` R3 pitch-locked time-stretching, `rubato` vinyl-style pitch-warping, automatic EBU R128 loudness leveling, and lookahead true-peak limiting.
3. **N-Deck / N-Bus Extensibility:** V1 exposes 2 decks (`A`, `B`) by default, but the mixer graph, DSL, and Timeline IR model decks and FX buses as dynamic named channels.
4. **Bidirectional DSL ↔ GUI Truth:** The `.mix` DSL file is the persistent source of truth. It parses into a **span-preserving AST**, compiles into a **Timeline IR**, and supports targeted AST patching from GUI slider/keyframe edits without destroying comments, formatting, or templates.
5. **Transport-Agnostic Backend API:** `mix-engine` exposes a synchronous `EngineService` struct and live `PreviewTransport`, while `mix-app` coordinates shared desktop/CLI workflows (`AppPaths`, `LibraryService`, setlist editing, `.djmix.zip` bundles, and export). `mix-cli` and `mix-tauri` both call into `mix-app`.

---

## 2. Cargo Workspace Structure

```text
DjMixScripter/
├── Cargo.toml                  # Workspace manifest (GPLv3)
├── crates/
│   ├── mix-types/              # Pure data types: Timeline IR, TempoMap, DTOs, errors, IPC structs
│   ├── mix-analysis/           # Audio decoding (claxon + Symphonia), 24-bit FLAC & 320 kbps MP3 export, beatgrid/key analysis, peaks, cache
│   ├── mix-dsp/                # AudioGraph, 64-bit DSP nodes, RubberBand FFI, Rubato, LUFS, Limiter
│   ├── mix-stems/              # HTDemucs 4-stem separation and content-addressed stem cache
│   ├── mix-dsl/                # Lexer, span-preserving AST, template expander, IR compiler, AST patcher
│   ├── mix-set/                # `.set` setlists, `.chain` set chains, `.trans` transition store, grid overrides, v1 import
│   ├── mix-library/            # Library index, folders/crates (with subfolder preservation), album art, track relocation, data paths
│   ├── mix-engine/             # Streaming track loader, render/preview/export (FLAC/MP3), EngineService
│   ├── mix-app/                # Shared app services: AppPaths, LibraryService, setlist/chain/bundle/export
│   ├── mix-cli/                # CLI binary (`djmix render|preview|analyze|check|export-meta|set`)
│   └── mix-tauri/              # Thin Tauri v2 desktop host + timestamped diagnostics/feedback (see GUI_DESIGN.md)
├── ui/                         # Svelte 5 frontend for mix-tauri
└── docs/
    ├── BACKEND_DESIGN.md
    ├── GUI_DESIGN.md
    ├── DESIGN_LANGUAGE.md
    └── REDDIT_POST.md
```

The workspace builds and tests on **macOS and Linux** alike; neither is a second-class target.
Tests synthesize their own audio and scripts, so they need nothing from the git-ignored
`examples/`, `songs/` or `exports/` folders.

**Dependency Direction:**
`mix-cli` → `mix-engine` → { `mix-dsl`, `mix-dsp`, `mix-analysis`, `mix-types` }  
`mix-types` has zero heavy audio/FFI dependencies so any frontend or tool crate can depend on it cheaply.

---

## 3. Core Data Model & Timeline IR (`mix-types`)

The **Timeline IR** (`CompiledMix`) is the flattened, sample-accurate representation consumed by `mix-engine`. Every IR node retains an optional `AstOrigin` so GUI interactions can trace back to the exact DSL source:

```rust
pub struct AstOrigin {
    pub node_id: u64,                   // The AST node (e.g. one keyframe of a `ramp`)
    pub byte_start: usize,              // Its span in the `.mix` text
    pub byte_end: usize,
    pub template_call_id: Option<u64>,  // Set when it came from `apply template(...)`
    pub stmt_id: u64,                   // The timeline statement that produced it: the unit
                                        // that is deleted or moved as a whole
    pub song: Option<PlacementId>,      // The song whose `play` block owns it, if any
}
```

### 3.1 Key Structures

```rust
pub struct CompiledMix {
    pub sample_rate: u32,               // Default: 48_000
    pub target_lufs: f64,               // Default: -14.0 LUFS
    pub true_peak_ceiling_db: f64,      // Default: -1.0 dBTP
    pub decks: Vec<DeckId>,             // e.g. ["A", "B"] in v1; N-deck ready
    pub fx_buses: Vec<BusId>,           // e.g. ["echo", "reverb"]
    pub tracks: HashMap<TrackId, TrackAsset>,
    pub tempo_map: TempoMap,            // Global set tempo & smooth ramps
    pub placements: Vec<TrackPlacement>,
    pub automations: Vec<AutomationTrack>,
    pub markers: Vec<TracklistMarker>,  // For .cue / tracklist export
}

pub struct TrackAsset {
    pub id: TrackId,
    pub path: PathBuf,
    pub duration_samples: u64,
    pub sample_rate: u32,
    pub integrated_lufs: f64,
    pub beatgrid: BeatGrid,
}

pub struct BeatGrid {
    pub bpm: f64,
    pub first_downbeat_sec: f64,        // Exact anchor for Bar 1, Beat 1
    pub time_signature: (u8, u8),       // Default (4, 4)
    pub key: Option<String>,            // e.g. "8A" (Camelot)
    pub custom_beats_sec: Option<Vec<f64>>, // Optional dynamic/manual grid
}

pub struct TrackPlacement {
    pub id: PlacementId,
    pub track_id: TrackId,
    pub deck: DeckId,
    pub set_start_beat: f64,            // Where on the set timeline it begins
    pub track_cue_in_beat: f64,         // Where inside the source track to start
    pub duration_beats: f64,            // Length on timeline
    pub pitch_mode: PitchMode,          // KeyLock (RubberBand) | VinylWarp (Rubato)
    pub sync_mode: SyncMode,            // Beatmatched | FreeRun
    pub gain_trim_db: f64,              // Manual override on top of LUFS match
    pub origin: Option<AstOrigin>,
}
```

### 3.2 Timecoded Automation Curves

Every mixer slider, EQ knob, filter cutoff, and FX parameter is driven by an `AutomationTrack`:

```rust
pub enum ParamTarget {
    DeckGain { deck: DeckId },
    DeckFader { deck: DeckId },
    DeckEq { deck: DeckId, band: EqBand },         // Low | Mid | High | (MidLow/MidHigh)
    DeckFilter { deck: DeckId, param: FilterParam }, // CutoffHz | ResonanceQ | Mix | Mode
    DeckSend { deck: DeckId, bus: BusId },
    DeckInsertFx { deck: DeckId, fx_id: String, param: String },
    Crossfader { position: () },                   // -1.0 (A) .. +1.0 (B)
    BusParam { bus: BusId, param: String },
    MasterTempoBpm,
}

pub struct AutomationTrack {
    pub target: ParamTarget,
    pub keyframes: Vec<Keyframe>,
}

pub struct Keyframe {
    pub time: TimelineTime,             // Resolved to exact sample/beat at compile time
    pub value: f64,                     // Normalized or physical unit
    pub curve: CurveType,               // Segment leading INTO next keyframe
    pub origin: Option<AstOrigin>,
}

pub enum CurveType {
    Linear,
    SCurve,                             // Cosine / smoothstep
    Exponential { tension: f64 },
    Logarithmic { tension: f64 },
    Step,
}
```

**Points are contained.** An effect lasts from its first keyframe to its last. Before the first
and after the last, the parameter is at its neutral default (`AutomationTrack::default_value`),
as if the effect were absent. A lone point therefore has no extent. This holds for every target
the GUI draws as a lane (`ParamTarget::is_contained_effect`): fader, EQ, filter
cutoff/resonance/mix, sends, pan, color filter, the FX mixes, beat roll and per-deck echo time.
Everything else is a setting that holds its last value: filter type (`filter.mode`), FX
sub-settings (rates, feedback, bits, ...), gain, crossfader, bus parameters and tempo.

- **Filter:** the type holds, but the filter runs only while a cutoff curve is between its first
  and last point. Otherwise the held type would go on filtering at the default cutoff after a
  sweep ends.
- **Fades:** a fade-out meant to stay out must end where the song ends: put its last point at
  the song's end, or trim the song there. Otherwise the song comes back up after the last point.
- **Presets:** a preset, like `set`, adds points at one time. Its `mode` holds; its other values
  are points that need later points to last.

---

## 4. Tempo Map & Sample-Accurate Beatmatching

Supporting **smooth tempo ramps** (e.g., 124 BPM → 128 BPM over 16 bars) without two beatmatched tracks drifting apart requires integrating the tempo curve rather than multiplying `60.0 / bpm`.

### 4.1 `TempoMap` Math
- The `TempoMap` consists of ordered `TempoSegment`s over set beats $[b_0, b_1]$:
  - **Constant:** $B(b) = B_0 \implies \Delta t = \frac{b - b_0}{B_0 / 60}$
  - **Linear Ramp:** $B(b) = B_0 + m (b - b_0)$ where $m = \frac{B_1 - B_0}{b_1 - b_0}$:
    $$\Delta t(b) = 60 \int_{b_0}^{b} \frac{du}{B_0 + m(u - b_0)} = \frac{60}{m} \ln\left(\frac{B(b)}{B_0}\right)$$
  - **S-Curve Ramp:** Evaluated via fine piecewise-linear subdivision (e.g., 64 sub-steps per beat) with precomputed cumulative time lookup table for $O(\log N)$ bidirectional `beat_to_sample(b)` and `sample_to_beat(s)` conversion.
- **Per-Block Stretcher Ratio:**
  - At block start sample $s$, the engine queries $b_{\text{start}} = \text{sample\_to\_beat}(s)$ and $b_{\text{end}} = \text{sample\_to\_beat}(s + N)$.
  - For a beatmatched track with native $\text{BPM}_{\text{src}}$:
    - $\text{source\_beats\_needed} = b_{\text{end}} - b_{\text{start}}$
    - $\text{source\_samples\_needed} = \text{source\_beats\_needed} \times \frac{60 \cdot f_s}{\text{BPM}_{\text{src}}}$
    - Instantaneous time-stretch ratio for the block: $\text{ratio} = \frac{N}{\text{source\_samples\_needed}}$.
  - Because `beat_to_sample` is exact and cumulative, **two tracks locked to the same `TempoMap` stay phase-aligned to within < 1 sample across arbitrary tempo ramps**.

### 4.2 Tempo Modes & Keyframe Timing
- **Manual** (`tempo_mode = manual`): the tempo is `initial_bpm` plus any scripted `ramp tempo`.
- **Auto Crossfade** (default): with no scripted tempo ramps, the songs set the tempo: the first song's BPM, then an S-curve ramp from each song's BPM to the next one's across every overlap where they differ. `initial_bpm` is not used.
- Each keyframe stores both a beat (what the GUI draws) and a sample (what the renderer follows), and markers store a start beat and seconds. All of them must come from the tempo map the mix actually plays. The songs' tempo is only known once the timeline has been compiled, so in Auto Crossfade mode the compiler compiles the timeline a second time against it whenever it differs from `initial_bpm`. Before this, a mix whose songs ran at a different BPM from `initial_bpm` played every effect off from where it was drawn, by more the later it was.

---

## 5. Custom DSL & Bidirectional Sync (`mix-dsl`)

### 5.1 DSL Syntax Design
Declarative, block-structured `.mix` format with first-class musical time, presets, templates, and explicit curves:

```hcl
set {
  sample_rate = 48000
  target_lufs = -14.0
  default_pitch_mode = key_lock
  initial_bpm = 124.0
  riser_style = 1       # riser sound: 0 noise sweep, 1 snare roll, 2 synth rise, 3 siren, 4 Shepard tone, 5 whoosh
  riser_pitch = -2      # tonal riser sounds start on G3 (semitones from A3)...
  riser_range = 24      # ...and climb two octaves by the peak of the build
}

# Track declarations (auto-analyzed on first load, overridable here)
track t1 "music/track_one.flac" {
  bpm = 124.0
  downbeat = 0:00.412s
  gain_trim = -0.5dB
}

track t2 "music/track_two.flac" {
  bpm = 126.0
  downbeat = 0:01.105s
  hash = "9e734e51f32baa1e095763bf159e71f723f2cce0d65318925f0e89587d0b1bf1"  # finds the file in the library if moved
}

# Reusable filter/FX preset
preset warm_hpf : filter {
  mode = hpf
  resonance = 0.35
}

# Reusable transition template (expands into automation curves)
template bass_swap(from_deck, to_deck, bars = 16, curve = s_curve) {
  ramp deck[to_deck].fader   from 0%   at +0b          to 100% at +bars*0.5b curve curve
  ramp deck[from_deck].eq.low from 100% at +bars*0.5b-1b to 0%  at +bars*0.5b+1b curve linear
  ramp deck[to_deck].eq.low  from 0%   at +bars*0.5b-1b to 100% at +bars*0.5b+1b curve linear
  ramp deck[from_deck].fader from 100% at +bars*0.5b    to 0%   at +bars*1b   curve curve
}

timeline {
  # Place Track 1 on Deck A at Bar 1, Beat 1
  play t1 on deck A at bar 1.1 {
    cue_in = bar 1.1
    duration = 64b
  }

  # Place Track 2 on Deck B starting at Bar 49.1. Statements inside the block are the song's
  # own effects: they move with the song (in time or to another deck) and keep through trims,
  # splits and loops. They target the song's deck implicitly (`eq.low`, never `deck[B].eq.low`)
  # and are timed on the song's own beat grid (counted from the track's first downbeat, like
  # `cue_in`), so `at 96b` here is the song's beat 96 wherever the song is placed.
  play t2 on deck B at bar 49.1 {
    cue_in = bar 9.1
    duration = 72b
    pitch_mode = key_lock
    set send.echo = 40% at 92b
    ramp send.echo from 40% at 96b to 0% at 100b curve linear
    use preset warm_hpf at 64b
  }

  # Apply transition template at Bar 49.1
  at bar 49.1 {
    apply bass_swap(from_deck = A, to_deck = B, bars = 16)
    ramp tempo from 124.0 at +0b to 126.0 at +16b curve s_curve
  }

  # Explicit manual timecoded slider override (example)
  at bar 65.1 {
    use preset warm_hpf on deck B
    ramp deck[B].filter.cutoff from 20Hz at 03:10.000s to 800Hz at 03:18.000s curve exp
  }
}
```

**Song effects vs. mix-wide statements.** An effect drawn on a song is part of how that song is
played, so it belongs in the song's `play` block. Statements outside any song (in `timeline` or
an `at` block) are for things that belong to the whole mix: tempo, the crossfader, bus
parameters and templates. Deck-wide statements (`deck[B].…` at mix times) still compile, but
nothing keeps them with a song; the GUI only writes one when there is no song on that deck.

Inside a `play` block, a line whose first token is followed by `=` is a property (`cue_in`,
`duration`, ...); anything else is a timeline statement. Song statements may use `set`, `ramp`
and `use preset <name> at <time>` (the deck is implied). The compiler rejects, with a message
pointing at the statement, wall-clock times, `deck[..]`, tempo, crossfader and bus targets,
`apply`, and a nested `play`.

**Track paths** are resolved relative to the script's folder. When the app writes a path
(`add_song_to_deck`), `mix_engine::path_for_script` makes it relative whenever the script and
the song share a folder below the filesystem root, so a project opens unchanged under
`/home/<user>` on Linux and `/Users/<user>` on macOS. Paths with nothing in common (another
volume) stay absolute.

**The library finds files that are not at their path** (`mix_engine::locate::TrackLocator`,
used by `EngineService` on every compile). A path is only right on the machine that wrote it,
so when a track's file is not there the engine looks in the app's library
(`library/index.json` in the cache folder), in order:
1. a stem path (`…/stems/<fingerprint>/<stem>.flac`, from any machine's cache) in this
   machine's stem cache;
2. the library file with the track's content fingerprint, given as `hash = "<fingerprint>"` in
   the `track` block (the same BLAKE3 fingerprint that keys the analysis cache; the app writes
   it for every song it adds);
3. the library file with the same name, preferring the one whose folders match the script's
   path most closely from the file upwards; with a `hash`, only a file with that fingerprint.

The script is not rewritten. The snapshot lists `relocated_tracks` (found this way) and
`missing_tracks` (not found: they compile with no audio). The GUI names missing songs and, when
the library later gains a file of the same name, recompiles the mix so it loads.

### 5.2 Musical Time Resolution
Supported time literals:
- **Absolute musical:** `bar 32` or `bar 32.1` (1-indexed bar and beat, fractional beats like `32.25` supported).
- **Relative musical:** `+16b` or `-2b` (resolved relative to the enclosing `at <time>` block).
- **Inside a song's `play` block:** times are on the song's own beat grid. Its beat 0 is the
  track's first downbeat, the same scale as `cue_in`, so on the mix timeline it sits at
  `zero_beat = set_start_beat - cue_in`. `bar X.Y` and `Nb` count from `zero_beat`; `+Nb` counts
  from `zero_beat` or from an enclosing `at` inside the block. Wall-clock times are rejected
  there, because a song's effects have to follow the song when it moves.
- **Wall-clock fallback:** `03:10.000s` or `190.5s` (converted to beats via `TempoMap` or kept as exact sample time for non-beatmatched events).

### 5.3 Bidirectional AST Patching
- **Parser:** Built with `rowan` (lossless Concrete Syntax Tree—the same tech used by `rust-analyzer`) or `winnow` with byte-span tracking.
- **Zero-Loss Edits:** Every `Keyframe`, `TrackPlacement`, and `TemplateCall` in the Timeline IR stores its `AstNodeId` / `ByteSpan`.
- **Supported GUI → DSL Mutations** (`mix_dsl::AstPatch`):
  1. `UpdateKeyframe { origin, replacement }` → rewrites only that keyframe's `value at time` tokens. For a song's keyframe the GUI writes the time on the song's grid.
  2. `DeleteKeyframe { origin }` → deletes the statement that made the keyframe (a whole `ramp` for either of its points).
  3. `DeleteStatements { ids }` → deletes timeline statements by `stmt_id` (or template-call id) at any depth, including song effects; `at` blocks left empty go too. Used by the GUI's range clear.
  4. `ReplaceSpan { byte_start, byte_end, replacement }` → replaces an arbitrary span, e.g. a template argument.
  5. `UnrollTemplate { call_id }` → replaces `apply bass_swap(...)` in the `.mix` file with its expanded `ramp` statements so the user can hand-edit individual curves.

### 5.4 Song Edits Keep Their Effects (`mix_dsl::song_edit`)
Song operations from the GUI rewrite the script through `song_edit`. Each one parses the script
once, computes all of its edits against that parse and applies them together:

- **Move** (`move_song`): rewrites only the `play` header (deck and start). The song's effects
  come along because they live in its block. Old-style `deck[X]` effects on the song's current
  deck that lie wholly inside the song are adopted into its block, rewritten onto its grid.
- **Trim** (`set_song_bounds`): changes `at`, `cue_in` and `duration` and keeps every other
  property and every effect. Effects stay on the song's grid, so they stay on the same audio.
- **Split / Loop** (`split_song`): the first part keeps the original `play` statement and
  each later part becomes a new one. Each effect goes to the part in which its first keyframe
  falls. For a loop, effects inside the looped region go with the first pass, and effects
  after it go with the part after the loop (or the last loop copy when there is none).
- **Combine split parts** (`combine_split_songs`): two touching parts of a split song become
  one `play` again; the first keeps its statement and takes the second's effects.
- **Combine into a file** (`replace_songs_with_track`, behind the GUI's `bounce_placements`):
  any songs are rendered with `mix_engine::render_placements_aligned` (only those songs, through
  their decks, sends, crossfader and limiter, with the limiter's lookahead removed so the file
  sits on the grid) and replaced by one `play` of a new `track` declared at the mix's tempo with
  `lufs` set to the mix target, so loudness normalization leaves it at the level it was rendered
  at. Their effects are baked in and go with them. The file keeps one BPM, so the tempo must be
  steady across the selection. Played back, the file passes through the deck's stretcher once
  more: the same level and timing within about 2 ms, though not bit-identical.
- **Copy / paste** (`copy_songs`, `paste_songs`): a copy is each song's `play` statement text
  (its effects included, and deck effects wholly inside it adopted as a move would), its
  track's properties and its file. Pasting rewrites only the copy's track id, deck and `at`
  and adds it at the timeline's end, so the effects stay on the song's grid. A track is
  declared again (under a free id) unless the script already declares that file with the same
  properties. Decks: an explicit deck for the earliest song, the rest keeping their offsets;
  otherwise the songs' own decks, or the first rotation of the deck list that puts none of them
  on another song.
- **Insert after** (`insert_song_after`, planned by `plan_insert_after`): the new song starts at
  the song's end and the next song (the earliest other song starting after the song's start and
  ending after its end) starts at the new song's end, with no overlap. The next song and every
  song starting at or after it move back by the same whole number of bars (through
  `move_songs`, so their effects go with them); no song changes deck. The new song is cut short
  only if it would run past where the next song lands. It goes on the first deck other than the
  song's that is free over its span, else the song's own.
- **Replace** (`replace_song`): a new `track` and `play` take the song's deck, start, end and
  stretch mode; a lead-in (negative `cue_in`) is kept as far as the new song's intro allows,
  so the downbeats line up. The old `play` statement is deleted with its effects.
- **Pitch mode and other properties** (`set_song_props`): rewrite only the named properties.
- **Remove**: deletes the `play` statement, its effects with it.
- **New keyframe** (`add_effect_keyframe`): a GUI keyframe joins the song on that deck that
  covers the beat, or else the nearest song whose beat 0 is at or before it, and is timed on
  that song's grid. With no such song it becomes a deck-wide timeline statement. Tempo is
  always mix-wide.

Songs placed by a template must be unrolled before they can be edited this way.

**Compile before save.** `EngineService::commit_script_text` compiles the edited text first
and writes the `.mix` file only if it compiles, so a failed edit never leaves a broken script on
disk. `apply_ast_patch` and every song edit go through it.

---

## 6. Audio Graph & DSP Pipeline (`mix-dsp`)

### 6.1 Block-Based Graph Topology
Internal processing runs in fixed blocks (default `512` frames, `48_000 Hz`, stereo `f64` internal precision).

```text
[Deck N]
  ├── Streaming FLAC Reader (background decode ringbuf)
  ├── Time-Stretcher (RubberBand R3 FFI | Rubato Sinc)
  ├── Looper / Beat-Repeat (beat-synced ring buffer)
  ├── Auto-LUFS Gain + Manual Trim
  ├── 3-Band / 4-Band Isolator EQ (Linkwitz-Riley 24dB/oct) OR Standard DJ EQ
  ├── ZDF State-Variable Filter (LPF / HPF / BPF, resonant, 2x oversampled)
  ├── Insert FX Chain (Phaser, Flanger, Bitcrusher, Tremolo/Gate)
  ├── Channel Fader + Crossfader Assign (A / Thru / B)
  └── Post-Fader Aux Sends ──► [FX Bus 1: Tempo-Synced Ping-Pong Echo] ──┐
                           └──► [FX Bus 2: Algorithmic / Convolution Reverb] ─┼──► [Master Bus]
                                                                                     ├── Master Sum (f64)
                                                                                     ├── Bus Glue Compressor (optional)
                                                                                     └── Lookahead True-Peak Limiter (-1.0 dBTP)
                                                                                           └──► [FLAC Encoder | cpal Output]
```

### 6.2 Release-Grade DSP Requirements
- **Zero Zipper Noise:** All continuous parameters (fader, EQ gain, filter cutoff, resonance, send level) pass through a per-sample `OnePole` / linear ramp smoother over the block.
- **True-Kill Isolator EQ:** 4th-order Linkwitz-Riley (`LR4`) crossover network splits signal into Low / Mid / High bands that sum flat (`0 dB` phase-coherent) when all knobs are at 12 o'clock, and attenuate cleanly to $-\infty$ dB at 0%.
- **Post-Fader FX Sends:** Echo and Reverb buses sit *after* the channel fader. Pulling a deck's fader to 0% cuts the dry signal while letting the delay/reverb tail ring out naturally.
- **V3 Live Readiness:**
  - `AudioGraph` owns pre-allocated scratch buffers (zero heap allocations inside `process_block`).
  - Live mode (v3) feeds parameter updates via a lock-free SPSC ring buffer (`rtrb`), while offline/preview mode evaluates `AutomationTrack`s at the current block sample index.

---

## 7. Analysis, Streaming I/O, Previewing & Exports

### 7.1 Track Analysis & Caching (`mix-analysis`)
- **Analyzers:**
  - `beat-this-rs` (ONNX) for high-accuracy beat & downbeat ("bar 1") timestamps *(planned; not yet integrated)*.
  - `stratum-dsp` for beat tracking, BPM, and Chroma/Camelot key detection.
  - `ebur128` for integrated LUFS and true-peak measurement.
  - Banded waveform peaks (low band below 250 Hz and mid/high above it, 256 samples per bucket) for fast GUI waveform rendering.
- **Beatgrid refinement (`beatgrid.rs`):** a beat tracker is reliable where there are drums and unreliable elsewhere: it drifts through beatless intros and breakdowns, and can come out of a breakdown locked to the off-beat. The renderer plays every track on one constant grid (`first_downbeat + n * 60/bpm`), so the analyzer does not use stratum-dsp's first beat or BPM directly:
  1. `fit_constant_grid` searches tempos within ±1.5% of the median inter-beat interval for the grid the most detected beats lie on (within 12 ms), ignoring the rest.
  2. `snap_to_integer_bpm` rounds to a whole BPM when that moves no on-grid beat by more than 3 ms; produced dance music is almost always a whole BPM.
  3. `downbeat_phase_from_audio` picks which beat of the bar is beat 1 by voting on rises in low-band (kick and bass) energy from one beat to the next, since drops, bass entries and returns from breakdowns land on beat 1. If that vote is too close to call, the tracker's own downbeats decide.
  4. If no grid fits reliably (no steady tempo), the tracker's own BPM, first downbeat and per-beat list (`custom_beats_sec`) are kept.
  - Still unhandled: octave errors (a track read at half or double its tempo). Correct them with `bpm` and `downbeat` overrides on the `track` block.
- **Cache:** One JSON file per track in `~/.cache/djmixscripter/` on both platforms, keyed by a BLAKE3 hash of the file's length and its first and last 64 KiB, so re-opening a project is instant. Each entry records the `ANALYSIS_VERSION` that produced it. Bump that constant whenever analysis output changes, and stale entries are recomputed on next load. *Clear Analysis Cache* in the GUI deletes all entries.
- **Library queue (`mix-tauri`):** imported tracks are analyzed by several worker threads at once (half the cores, at most four: each analysis is single-threaded and peaks near 2 GB). A release build takes about 3 s per track on an M-series Mac; a debug build is about 20 times slower. Each finished track is saved immediately, so quitting mid-analysis loses only the tracks in progress: tracks saved as *Analyzing* are queued again on the next launch. Cache entries and `library/index.json` are written with `write_atomic` (temporary file, flushed, then renamed), so a quit or crash mid-write leaves the old file or the new one, never a truncated one; an index that still fails to load is moved aside to `index.json.unreadable` rather than overwritten.

### 7.2 Streaming Audio Reader & Writer (`mix-engine` / `mix-analysis`)
- **Reader:** `StreamingFlacReader` uses `claxon` for `.flac` and `symphonia` (`0.6`, all codecs/formats) for `.wav`, `.mp3`, `.m4a`/`.aac`/`.alac`, `.ogg`, `.aiff`, `.caf`, `.mka`/`.webm`, decoding only tracks active around the playhead on a background prefetcher thread.
- **Writer:** `libFLAC` via `libflac-sys` (24-bit FLAC) or `mp3lame-encoder` (`320 kbps` CBR MP3), selected via `ExportFormat`.

### 7.3 Debugging, Previewing & Metadata Export
- **Transition / Range Export:** `render_mix_to_audio` / `render_range` renders any time window or named transition (with configurable pre-roll/post-roll, e.g., ±4 bars) to FLAC or MP3 in seconds.
- **Direct Playback:** `play_range(start, end)` streams `AudioGraph` directly to the OS audio device via `cpal` with live pause/seek/loop-transition support.
  - The device is opened at the rate it is already running at, never the mix's rate. Asking for the mix's rate works on ALSA/PipeWire, which resample silently, but on CoreAudio it retunes the device for every app or fails outright (common with Bluetooth headphones).
  - Instead the preview resamples the mix to the device rate itself. `RingFeeder` pushes each engine block through `mix_dsp::StreamResampler` (fixed-ratio, block-streaming sinc) into the playback ring. The playhead cursor still counts mix samples, so seek and loop maths are unchanged. `play_audio_blocking` (CLI preview) resamples the whole buffer with `resample_stereo`.
- **Click-Track Verification Mode:** Optional `--click-track` flag mixes a subtle metronome click on beat 1/2/3/4 per deck so users can verify beatgrids by ear in seconds.
- **Metadata Export:**
  - `.cue` sheet (`FILE "..." WAVE` for FLAC or `FILE "..." MP3` for MP3, `TRACK 01 AUDIO`, `TITLE`, `PERFORMER`, `INDEX 01 MM:SS:FF`).
  - `.txt` / `.json` tracklist with exact rendered timestamps and transition durations.

---

## 8. Backend Service API (`EngineService`)

The backend exposes a clean async Rust API (`mix-engine::EngineService`) that `mix-cli` uses directly and `mix-tauri` wraps 1:1 in Tauri commands/events:

| Category | Methods / Events |
| :--- | :--- |
| **Project & DSL** | `load_script(path)` → `ProjectSnapshot` (IR + diagnostics + AST map)<br>`update_script_text(text)` → re-parse & re-compile<br>`apply_ast_patch(patch)` → patches `.mix` file + returns updated IR<br>`commit_script_text(text)` → compiles, then saves only if it compiled (used by every GUI edit)<br>`path_for_script(script_dir, target)` → how a script should refer to a song file |
| **Analysis** | `analyze_track(path)` → `TrackAnalysis` (BPM, downbeat, key, LUFS)<br>`get_waveform_peaks(track_id, start, end, buckets)` |
| **Preview / Transport** | `play_range(start, end, options)` / `pause()` / `seek(time)` / `stop()`<br>`set_solo_deck(deck_id)` / `toggle_click_track(bool)` |
| **Rendering & Export** | `render_full(output_flac_path)`<br>`render_range(start, end, output_flac_path)`<br>`export_metadata(cue_path, json_path)` |
| **Event Stream** | `Progress { job_id, percent, eta }`, `PlaybackCursor { sample, beat }`, `ClipWarning { sample, db }`, `Diagnostics(Vec<DslError>)` |

---

## 9. Transitions, Setlists, Set Chains & Live Playback (`mix-set`, `mix-library`, `mix-app`)

BeatWeave separates reusable song-to-song **transitions** (`.trans`), ordered **setlists** (`.set`), multi-set **chains** (`.chain`), and **live set playback** from the underlying two-deck `.mix` timeline compiler.

### 9.1 Transitions & `TransitionStore` (`.trans`)

A transition is a reusable `.trans` file stored in the app data directory under `transitions/` and indexed by `TransitionStore` (which groups transitions by `(from_song, to_song)` pair, supporting multiple named variants per pair and one default variant):

```ini
version 1
from "songs/track_a.flac"   # canonical/relative library song ref
to   "songs/track_b.flac"
name "8-bar bass swap"      # variant name; default = unmarked or chosen in store

exit  192                   # beats into `from` where transition begins
entry 32                    # beats into `to` where transition aligns to `exit`
length 32                   # transition length in beats
tempo_start 124.0
tempo_end   128.0
tempo_curve smooth          # linear | smooth

from.gain    0 -> -inf over 32 linear
from.eq_low  0 -> -24  over 16 linear
to.gain      -inf -> 0 over 32 linear
to.eq_low    -24 -> 0  over 16 at 16 linear

# Optional stem lanes (when stem separation is enabled)
# stem.from.drums.gain 0 -> -inf over 16 linear

# Optional embedded audio clips (stored under transitions/media/)
# clip "transitions/media/riser.wav" at 8 gain -3
```

Key properties:
- **Beat-grid snapshots:** Each `.trans` file records whether `from`/`to` beat-grid overrides were active when saved, so stale transitions can be flagged if a song's grid changes later.
- **Variants & Defaults:** Multiple transitions can exist for the same `(from, to)` pair; `TransitionStore` resolves the default variant when no explicit variant is specified in a `.set`.
- **Media clips:** External audio clips dropped into a transition are copied/referenced under `transitions/media/` so transitions remain portable.

### 9.2 Transition Editor Workspace (`workspace.rs`)

Editing a transition opens a temporary two-song `.mix` workspace (`workspace.rs`):
1. Projects the `.trans` file into a standard `.mix` AST (`from` on Deck A, `to` on Deck B, aligned at `exit`/`entry`, plus any `clip` lanes and automation curves).
2. Supports all standard timeline tools (waveform scrubbing, beatgrid nudge, keyframe editing, stem lanes, `resize_workspace` to extend/shrink the preview window around the transition, and `take_clips` to capture newly added clip files).
3. On save, extracts the `exit`/`entry`/`length`, tempo ramp, deck/stem automation, and clips back into the `.trans` file.

### 9.3 Setlists (`.set`), Set Chains (`.chain`) & Compiler

A `.set` file is a plain-text list of songs with optional explicit transition overrides:

```ini
version 1
name "Friday Warmup"
song "songs/track_a.flac"
transition "8-bar bass swap"   # optional; omitted => default variant or auto crossfade
song "songs/track_b.flac"
song "songs/track_c.flac"
```

- **Setlist Compiler (`compile_setlist`):**
  - Resolves every song against `library/index.json` and `song_grids.txt`.
  - Groups consecutive songs with valid transitions into continuous **runs**.
  - Falls back to an automatic crossfade when no saved transition exists (or flags conflicts such as overlapping transitions or missing audio files).
  - Produces a `CompiledSet` containing beat/sample timelines, per-song play ranges, transition boundaries, and validation diagnostics.
- **Set Chains (`.chain`):**
  - Strings multiple `.set` files together while keeping each `.set` editable independently, with explicit cross-set transitions between the end of set $N$ and the start of set $N+1$.
  - `flatten_chain` resolves the constituent `.set` files and inter-set transitions into a single `CompiledSet` for seamless playback or export.
- **`.mix` Import (`import_mix`):**
  - Imports an existing `.mix` script into `Setlist` + `.trans` files by extracting consecutive `play` pairs and their overlapping automation into `TransitionStore`.

### 9.4 Portable Bundles (`.djmix.zip`)

`mix-app` / `mix-set` can export and import portable `.djmix.zip` archives containing:
- The `.set` (and/or `.chain`) definition and referenced `.trans` files.
- Transition audio clips (`media/`).
- Song metadata / beat-grid overrides (`song_grids.txt` entries).
- **Optional** original song audio files (`include_songs`, default off when the target machine already has the library FLACs/MP3s) and **optional** cached stems (`include_stems`).

### 9.5 Live Set Playback & Edit Horizon (`mix-engine`, `mix-app`)

`CompiledSet` drives real-time playback with a **4-zone edit horizon** relative to the current playhead:

| Zone | Meaning | Editability |
| :--- | :--- | :--- |
| **Played** | Already heard before the current track | Locked / historical |
| **Playing** | Currently sounding audio | Locked for structural edits |
| **Armed** | Next transition / incoming track already pre-rendered or buffering | Warning / gated (`check_live_edit`) |
| **Future** | Later tracks and transitions beyond the prefetch horizon | Freely editable live (reorder, swap variant, edit transition) |

- **`Prefetcher` (90s lookahead):** Background worker renders upcoming segments ~90 seconds ahead of the playhead so transitions play gaplessly without CPU spikes during live sets.
- **`check_live_edit`:** Validates whether a proposed setlist or transition edit touches Played/Playing/Armed audio before applying it, invalidating and re-prefetching only affected Future segments.
- **CLI (`djmix set`):** Supports `djmix set play`, `djmix set render`, `djmix set check`, and `djmix set import-mix`.

### 9.6 Data Directory Layout

Platform app data directory (macOS `~/Library/Application Support/BeatWeave`, Linux `~/.local/share/beatweave`, overrideable via `DJMIX_DATA_DIR`):

```text
<data_dir>/
  transitions/            # Saved .trans files
    media/                # Audio clips referenced by transitions
  song_grids.txt          # Manual beatgrid / BPM / downbeat overrides
  library/
    index.json            # Scanned library tracks + metadata
    organization.json     # Folders / crates / tags
  cache/
    peaks/                # Cached WaveformPeaks
    stems/                # Cached Demucs stem separations
  logs/
    djmixscripter.log     # Timestamped diagnostics & performance log
```

---

## 10. Backend Verification & Post-V1 Roadmap

1. **M1 — DSP & Tempo Core:** `mix-types` + `mix-dsp` (`RubberBand` FFI, `rubato`, LR4 isolator EQ, ZDF-SVF filter, `ebur128`, true-peak limiter) + `TempoMap` math.
   - *Verify:* Unit tests for `beat_to_sample` / `sample_to_beat` round-trips across ramps; null-test LR4 crossover unity sum; verify 0 dBTP ceiling on limiter.
2. **M2 — Analysis & Streaming Audio:** `mix-analysis` (`beat-this-rs`, `stratum-dsp`, cache) + streaming `claxon`/`symphonia` reader + `libFLAC`/`mp3lame-encoder` writer.
   - *Verify:* Analyze test audio, render 2-track beatmatched blend with tempo ramp, verify with `--click-track`.
3. **M3 — Custom DSL & Bidirectional AST:** `mix-dsl` parser, template/preset expander, IR compiler, and CST patcher.
   - *Verify:* Golden tests for DSL → IR compilation; round-trip tests ensuring `apply_ast_patch` preserves comments and formatting.
4. **M4 — Transitions, Setlists, Chains & Live Playback:** `mix-set`, `mix-library`, `mix-app`, `TransitionStore`, `compile_setlist`, `flatten_chain`, `.djmix.zip` bundles, and 90s `Prefetcher`.
   - *Verify:* Compiler validity tests, bundle round-trip tests (with and without song audio), and live horizon edit-gating tests.

**Post-V1 Roadmap:** Live queue / hold-at-loop-end controls and live set performance recording (`LiveSession` extensions).
4. **M4 — `EngineService` & `mix-cli`:** Full CLI (`render`, `preview`, `analyze`, `check`, `export-meta`) + `cpal` playback + `.cue` export.
   - *Verify:* End-to-end 10-minute test mix rendered to 24-bit FLAC + `.cue` sheet + live transition preview via CLI.
