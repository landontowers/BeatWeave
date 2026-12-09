# DJ Set Mixing Scripter — Feasibility & Open Questions

> **Status:** Feasibility Complete — Ready for Architecture & Design Planning  
> **Goal:** Assess the technical and practical feasibility of building an offline, script-driven DJ set mixing tool that renders transitions, EQs, filters, and effects into a single continuous FLAC file, and resolve open questions before drafting an architecture/design plan.

---

## 1. Locked-In Requirements & Decisions

| Area | Decision |
| :--- | :--- |
| **Language** | **Rust** (safety, performance, single-engine reuse). |
| **License** | **GPL-compatible (GPLv2+/GPLv3)** — allows `librubberband` and GPL MIR/DSP libraries. |
| **Audio Format** | **Multi-format input** (`FLAC`, `WAV`, `MP3`, `M4A`/`AAC`/`ALAC`, `OGG`, `AIFF`, etc.) and **FLAC (24-bit) or MP3 (320 kbps)** export. *(Originally FLAC-only; expanded in v2.1.)* |
| **Quality Bar** | **Release-grade studio mixing quality** (transparent time-stretching, 64-bit float internal DSP, smooth filters, LUFS leveling, true-peak limiting). |
| **Authoring Model** | **Custom DSL** with **transition templates** & **filter presets** that expand into timecoded automation curves/sliders. |
| **DSL ↔ GUI Sync** | **Bidirectional** (edits in the DSL update the GUI timeline/sliders, and edits in the GUI update the DSL file). |
| **Timing** | **Bars & beats** primary, with **seconds** fallback and manual overrides. |
| **Beatmatching** | Both **pitch-locked (Master Tempo)** and **pitch-warped (vinyl style)** modes, plus **smooth tempo ramps** in v1. |
| **DSP / FX (v1)** | Comprehensive DJ mixer & FX suite (isolator EQs, resonant filters, echo/delay, reverb, loops, etc.). **Stem separation** deferred to post-v1. |
| **Decks** | Start with **2 decks** in v1, architected as an **N-deck / N-bus** graph for easy expansion. |
| **Architecture** | **Separate backend & frontend**: decoupled Rust engine crate + **Tauri IPC** for GUI + **CLI** sharing the same core API. |
| **Platforms** | **macOS and Linux**, both actively supported (development alternates between them). Projects use script-relative track paths, and audio preview adapts to whatever rate the output device runs at. |
| **Effect Ownership** | Effects (EQ, filter, FX automation) belong to the **song** they are drawn on, not the deck: moving, trimming, splitting or looping a song carries its effects. |
| **Debugging & Preview** | Export individual transitions *and* play/audition them directly in CLI/GUI. |
| **Metadata** | Export tracklist metadata (timestamps, `.cue` sheet, etc.). |
| **Future (v3)** | Live DJ mixing through the **same audio engine** (block-based real-time-capable architecture). |
| **Audience** | Personal tool initially; potential **open-source** release later. |

---

## 2. Executive Summary

**Verdict: Highly feasible. All major DSP and MIR building blocks—including native Rust beat/downbeat tracking—exist as open-source libraries.**

Choosing **Rust** + a **block-based audio graph** + **Tauri IPC** gives a clean separation between backend and frontend while allowing the exact same DSP engine to power:
1. **v1 Offline FLAC Rendering** (faster-than-real-time pull loop).
2. **v1 Direct Transition Auditioning** (streaming a slice to `cpal`).
3. **v3 Live DJ Mixing** (real-time `cpal` audio callback with lock-free parameter updates).

The two most subtle engineering areas are:
- **Bidirectional DSL ↔ GUI editing** (solvable with a span-preserving AST / Concrete Syntax Tree).
- **Release-grade time-stretching & tempo ramps** (solvable via `librubberband` R3 FFI + `rubato`).

---

## 3. Open-Source Building Blocks by Subsystem

### 3.1 Beatgrid, BPM, Downbeat, & Key Analysis *(Researched)*
We do **not** need to reimplement beat/downbeat detection from scratch. Strong open-source options exist directly in Rust (and C/C++):

| Tool / Crate | Language | Capabilities | Notes |
| :--- | :--- | :--- | :--- |
| **`stratum-dsp`** | Pure Rust | BPM detection (multi-method onset + autocorrelation + comb filterbanks), Key detection (Chroma + Krumhansl-Kessler), HMM-based beatgrid with drift correction. | Purpose-built for DJ track analysis. |
| **`beat-this-rs` / `kithara-beat`** | Rust (ONNX via `rten`/`ort`) | Port of ISMIR 2024 **"Beat This!"** model; detects both **beats and downbeats** with high accuracy. | Best-in-class downbeat ("bar 1") accuracy without needing Python. |
| **`open-bpm`** | Pure Rust | RMS envelope + Hopf oscillators + logistic regression octave-error avoidance; outputs BPM and first-beat offset. | Lightweight, fast, pure Rust. |
| **`aubio` / `essentia`** | C / C++ | Classic MIR toolkits (`aubiotrack`, `RhythmExtractor2013`). | Mature fallbacks if needed via FFI. |

**Recommended Strategy:** Use **`beat-this-rs` / `stratum-dsp`** for automatic BPM, downbeat, and key analysis on track import, cache the analyzed grid, and always allow **manual DSL/GUI overrides** (plus optional Mixxx/Rekordbox import later).

**Outcome so far:** `stratum-dsp` is integrated; `beat-this-rs` is not yet. On real dance tracks stratum-dsp's raw beats drift through beatless intros, so its first downbeat was often wrong. The analyzer now fits one constant grid to the beats the tracker got right, snaps it to a whole BPM, and finds beat 1 from the kick and bass energy (BACKEND_DESIGN §7.1). Octave errors (half or double tempo) are still unhandled and need a manual `bpm` override.

### 3.2 Audio I/O & Streaming — *Pure Rust + LAME*
- **Decode:** `claxon` for `.flac` and `symphonia` (`0.6`, all codecs/formats) for `.wav`, `.mp3`, `.m4a`/`.aac`/`.alac`, `.ogg`, `.aiff`, `.caf`, `.mka`/`.webm`, streamed in bounded memory around the active timeline window.
- **Encode:** `libflac-sys` (24-bit FLAC) and `mp3lame-encoder` (320 kbps MP3).

### 3.3 Time-Stretching & Smooth Tempo Ramps — *`librubberband` + `rubato`*
- **Pitch-locked (Master Tempo):** `librubberband` (R3 "Finer" engine) via FFI. Supports per-block dynamic time-ratio updates, enabling **smooth tempo ramps** and **v3 live pitch faders**. GPLv2+ compatible.
- **Pitch-warped (Vinyl mode):** `rubato` (pure Rust sinc/polyphase resampler) for clean, artifact-free variable-speed resampling.

### 3.4 Release-Grade DJ DSP & Automation — *Pure Rust*
- **64-bit float (`f64`)** filter states and summing bus to prevent quantization noise in deep bass EQs and resonant sweeps.
- **Zero-delay feedback (ZDF) / State-Variable Filters (SVF)** for resonant LPF/HPF sweeps with per-sample coefficient smoothing (no zipper noise).
- **Isolator (Linkwitz-Riley) & standard 3-band/4-band EQs**, plus tempo-synced Delay/Echo (with post-fader tail support), Reverb, Phaser/Flanger, and beat-accurate Looping.
- **Mastering Chain:** `ebur128` crate for automatic LUFS track leveling + lookahead **True-Peak Limiter** on the master bus.

---

## 4. Key Architectural Recommendations (for Resolved Open Questions)

### 4.1 Backend ↔ Frontend Boundary: Decoupled Core + Tauri IPC
- **Structure as a Cargo workspace:**
  - `mix-core`: Audio graph, DSP nodes, Rubber Band FFI, FLAC I/O, beatgrid analyzer, DSL parser/formatter, Timeline IR.
  - `mix-cli`: Standalone CLI (`render`, `preview`, `analyze`, `export-cue`) calling `mix-core` directly.
  - `mix-gui` (Tauri): Thin Tauri command/event layer exposing `mix-core` to a web/TypeScript frontend (ideal for high-FPS waveform rendering and interactive timecoded slider curves).
- **Why this works:** You get Tauri's zero-boilerplate desktop IPC *and* keep `mix-core` 100% independent—so adding an HTTP/WebSocket daemon or headless server later is trivial.

### 4.2 Bidirectional DSL ↔ GUI Sync
True bidirectional editing between a text DSL and a GUI with timecoded sliders is achievable if we design for it upfront:
- **Use a Span-Preserving AST / CST (e.g., `rowan` or `winnow` with source spans):** Never reconstruct the `.mix` file from flattened audio-engine keyframes (which would destroy comments, formatting, and template calls).
- **Two editing levels:**
  1. **Direct Curve / Keyframe Edits:** Dragging a slider point in the GUI patches the exact keyframe node/span in the AST and formats only that region.
  2. **Template Edits:** Editing a template parameter (e.g., `bars: 16` → `24`) updates the template call; if the user wants to tweak individual curves *inside* a template, provide an explicit **"Unroll / Override"** action that expands the template into explicit keyframes in the DSL.

### 4.3 Practical, Extensible Custom DSL Style
A **declarative, block-structured timeline DSL** (with expression support for presets, templates, and curves) gives the best balance of readability, Git-friendliness, bidirectional GUI mapping, and future extensibility:
- **First-class musical time:** `bar 32`, `32.2` (bar 32, beat 2), `+16b` (relative 16 beats), `12:34.500s` (seconds fallback).
- **Timecoded automation blocks:** Explicit keyframe lists with interpolation modes (`linear`, `s-curve`, `exp`, `step`).
- **Composable `preset` and `template` definitions:** Reusable across sets, parameterized by bars, curves, and target decks/buses.
- **N-deck / N-bus ready:** Tracks target named decks/channels (`deck A`, `deck B`, `fx_bus 1`), so expanding from 2 decks to 4+ decks or live inputs in v3 requires no syntax overhaul.

---

## 5. Next Step

All pre-design feasibility checks and open questions are resolved. The next step is drafting the **System Architecture & Design Document** covering:
1. Cargo workspace & crate layout (`mix-core`, `mix-dsl`, `mix-dsp`, `mix-cli`, `mix-gui`).
2. DSL grammar & bidirectional AST/IR model.
3. Audio graph, time-stretching, tempo-ramp clock, and DSP pipeline.
4. Tauri IPC API contract & preview/playback flow.
