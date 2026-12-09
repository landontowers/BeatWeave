# BeatWeave Design Language & UX Specification (v1.1)

> **Scope:** Canonical UX architecture, critique & replacement of prototype testing components, visual token system, interaction state machines, and Svelte 5 component blueprint for BeatWeave (`mix-tauri` + `ui`). *(In v2.1, `SetlistView.svelte` also uses a split header with a `File ▾` menu, hover-revealed song row actions, left-rail transition connectors, and a `Feedback`/`Logs` modal in `StatusFooter`.)*
> **Theme Policy:** Single theme — **Studio Dark Mode only**. No light mode or runtime theme switching.
> **Selected Layout Architecture:** **Proposal B — "Console Dock" (Refined with Per-Deck Track Headers, Master Tempo Strip, and Minimap Scrollbar)**.

---

## 1. Core UX Philosophy & Non-Negotiable Principles

BeatWeave bridges deterministic mix scripting (`.mix` DSL) and tactile DAW/DJ timeline editing. Every design decision follows six strict rules:

1. **Function Over Form, Zero Visual Noise:** Every border, label, and pixel earns its place by communicating audio/timeline state or enabling a direct action. Decorative gradients, drop shadows, glassmorphism, and sluggish UI animations are forbidden.
2. **Waveform & Playhead Supremacy:** At least **78–85%** of the viewport belongs to the multi-deck waveform canvas. Surrounding chrome stays flat, compact, and peripheral.
3. **Non-Jumping Spatial Memory:** Selecting/deselecting a song clip, toggling manual tempo, or switching Play/Pause must **never** cause buttons, toolbars, or inspector sections to wrap, reflow, or shift under the user's cursor. Fixed-width controls and reserved contextual slots preserve muscle memory.
4. **Tabular Numeric Stability:** Every live-updating readout (timecode, `Bar.Beat`, BPM, keyframe drag tooltips, zoom window, snap step) uses a monospace font with `font-variant-numeric: tabular-nums` inside fixed-minimum-width containers so digits never jitter horizontally during 30–60 Hz playback polling.
5. **Direct Manipulation & Safe Reversibility:** Splitting, trimming/re-expanding, moving clips across decks, selecting loop regions, and drawing automation ramps happen directly on the canvas with live ghost previews before AST commit. Destructive mishaps (like accidental single-click keyframe deletion) are prevented by separating *Select* from *Delete*, and every edit is 100% undoable (`Ctrl+Z` / `Ctrl+Shift+Z`) without confirmation modals.
6. **Color = Signal, Never Decoration:** Neutral zinc/charcoal surfaces carry 95% of the interface. Saturated color is reserved strictly for semantic state: live playhead, selected clip, active loop region, solo/mute state, errors, and color-coded automation parameters.

---

## 2. Audit & Critique of Prototype UI Components (What Changes & Why)

The initial `ui/src/` components (`TransportBar.svelte`, `TimelineCanvas.svelte`, `App.svelte`) were built as rapid functional test harnesses. Nothing in those components is treated as permanent. Below is the explicit UX audit of every prototype flaw and its engineered replacement:

| # | Prototype Component / Pattern | UX Critique (Why It Fails in Production) | Redesigned Studio Component |
| :--- | :--- | :--- | :--- |
| **1** | **`TransportBar.svelte` Wrapping Soup** *(25+ controls in 3 `flex-wrap` divs)* | File I/O, transport, undo, an 18-item `<select>`, solo buttons, deck +/- buttons, target-deck `<select>`, `+ Song`, `Split`, `Loop Region`, conditional `Song BPM`, `Manual BPM`, `exportName` input, 2 export buttons, and `Clear Cache` all fought for one top bar — wrapping into jagged multi-line rows and shifting horizontally whenever contextual inputs appeared. | **Split into 3 dedicated surfaces:** (1) Clean `40px` non-wrapping **Top Transport Bar**, (2) `240px` **Left Console Dock** for Clip/Tempo/Automation inspection, and (3) `104px` **Pinned Deck Track Headers** directly on each lane. |
| **2** | **Top-Bar Export & Cache Clutter** *(`Clear Cache` + `exportName` input + `Export Slice` + `Export Full`)* | Permanently burned `~380px` of header width on rare actions. Worse, `Export Slice` relied on an **invisible side-effect** in `seekToBeat()` (`selectionEndSec = pos.sec + 16`) with zero visual representation on the timeline. | **Compact `⚙` Utility Menu + `Export…` Popover + Explicit Ruler `[In..Out]` Range:** `Clear Cache` moves inside `⚙`. `Export…` (`Ctrl+E`) opens an anchored non-modal popover (`Full Mix` vs `In–Out Range`, name, CUE/Tracklist toggles, progress bar). Slice bounds are visibly marked on the Ruler (`I` / `O` keys). |
| **3** | **2-Step Song Import & Floating Deck Text** *(`<select>Track A</select>` + `+ Song`, `+ Track`/`- Track`, faint canvas `Deck A` text)* | Picking a target deck from a dropdown before clicking `+ Song` is clumsy test-harness UX. Painting `Deck A` inside the canvas forced an `18px` dead margin above every clip, wasting vertical waveform resolution. | **Pinned `104px` Left Deck Header per Lane:** Each lane has its own header cell with `Deck A`, `S` (Solo), `M` (Mute), `+` (Import audio directly to this deck), `×` (Remove deck), and a `4px` stereo peak meter. `+ Add Deck` sits directly below the last header. Clips now fill **94% of lane height**. |
| **4** | **ASCII Transport Text & Raw Seconds** *(`\|<`, `<<`, `>>`, `>\|`, `14.82s` → `247.35s`)* | ASCII characters have uneven optical weight across OS fonts; changing `Play` ↔ `Pause` ↔ `Resume` shifted adjacent buttons; raw seconds (`247.35s`) become unreadable past 60s. | **Geometric SVG Transport Pod + Dual LCD Bezel:** Uniform `14×14px` SVG icons, fixed `84px` Play/Pause button, `MM:SS.cc` formatted timecode, `Bar.Beat` musical counter, and `BPM` readout with live ramp arrow (`↗` / `↘`). |
| **5** | **18-Option `<select>` (`Control:`) + Bottom `.legend` Strip** | Native `<select>` required 2 clicks, lacked grouping, and hid which parameters actually had keyframes. Meanwhile, `.legend` burned `36–52px` of bottom height repeating all 17 color swatches. | **Categorized Automation Pill Matrix (Dock) + Deleted `.legend`:** `.legend` is removed. Dock shows 2-column grouped pills (**Core**, **EQ**, **Filter**, **FX/Sends**) with curve color dots AND **active keyframe count badges** so automated parameters stand out at a glance. |
| **6** | **Single-Click Keyframe Deletion Trap** *(`if (!hasDragged) DeleteKeyframe`)* | Merely clicking an automation node to inspect it (or missing the `4px` drag threshold) instantly **erased** the keyframe! | **Select vs. Intentional Delete:** Single-clicking a keyframe **selects** it (white ring + exact `Beat` & `Value` numeric inputs in Dock). Deleting requires `Right-Click`, `Double-Click`, or `Delete`/`Backspace`. |
| **7** | **Native `<input type="range">` `Pos` & Linear `Zoom` Sliders** | `Pos` gave zero clue of viewport size vs. total mix length. Linear-beat `Zoom` (`maxB + 1 - visibleBeats`) squished all sub-beat editing (`1b–16b`) into the final `< 3%` of slider travel! | **Minimap Overview Scrollbar + Logarithmic Zoom Pod:** `Pos` becomes a DAW-style **Minimap Scrollbar** showing tiny clip silhouettes, playhead, and a draggable/resizable viewport lens. `Zoom` uses a **logarithmic curve** (`1b` → `totalBeats`) so sub-beat, phrase, and full-set zoom get equal travel. |
| **8** | **Hidden Auto-Crossfade Tempo Curve** | In `AutoCrossfade` mode, overlapping songs automatically generate tempo ramps, yet the user couldn't see *where* BPM was changing unless `Tempo` manipulation was selected. | **Pinned `22px` Master Tempo Strip:** Always visible directly beneath the `26px` Ruler, plotting the live master BPM curve (`124.0 → 128.0`) across the timeline. Clicking the strip activates `Tempo` editing. |
| **9** | **Ruler Click Mixed with Canvas Hit-Testing** | Clicking the `26px` ruler fell through into clip deselection without drag-scrubbing support. | **Dedicated Sticky Ruler Scrub Zone:** Clicking and dragging horizontally on the ruler smoothly scrubs the playhead (and `Shift+Drag` sets `[In .. Out]` loop/export bounds). |

---

## 3. Dark-Mode Visual Token System

All components consume a single set of CSS custom properties defined in `ui/src/styles/tokens.css`.

### 3.1 Surface Elevation & Border Ladder

Luminance steps upward subtly from the deep waveform canvas (`#09090b`) to interactive controls (`#27272a`) so visual hierarchy relies on crisp `1px` hairlines rather than drop shadows.

| Token | Value | Role |
| :--- | :--- | :--- |
| `--bg-canvas` | `#09090b` | Deepest surface: waveform background, LCD readout bezel, minimap trench, inputs |
| `--bg-lane-alt` | `#0d0d10` | Alternating deck lane subtle tint & empty deck drop-zone background |
| `--bg-panel` | `#121215` | Left Console Dock background, `104px` Deck Track Headers, bottom Minimap bar |
| `--bg-chrome` | `#18181b` | `40px` Top Transport Bar, `26px` Ruler, `22px` Tempo Strip, `24px` Status Footer |
| `--bg-elevated` | `#1e1e24` | Floating popovers (`Export…`, `⚙ Settings`) & canvas drag tooltips |
| `--bg-control` | `#27272a` | Resting surface for buttons, pills, and segmented switches |
| `--bg-control-hover` | `#323238` | Hover state for interactive buttons and pills |
| `--bg-control-active` | `#3f3f46` | Pressed momentary button state |
| `--border-faint` | `#1b1b20` | Sub-bar beatgrid lines on canvas |
| `--border-subtle` | `#27272a` | Panel dividers, lane separators, bar gridlines |
| `--border-strong` | `#3f3f46` | Control borders, 4-bar phrase gridlines, popover borders |
| `--border-focus` | `#38bdf8` | Keyboard `:focus-visible` ring (`1px solid`, `1px` offset) |

### 3.2 Text & Contrast Hierarchy

| Token | Value | Contrast vs `#121215` | Usage |
| :--- | :--- | :--- | :--- |
| `--text-primary` | `#f4f4f5` | `16.4 : 1` | Active labels, clip titles, primary readouts |
| `--text-secondary` | `#a1a1aa` | `7.5 : 1` | Section headers, ruler bar labels, inactive pill labels |
| `--text-muted` | `#71717a` | `4.1 : 1` | Unit suffixes (`BPM`, `LUFS`), empty-lane hints, neutral baseline tags |
| `--text-disabled` | `#52525b` | `2.4 : 1` | Disabled controls (`opacity: 0.45`, `cursor: not-allowed`) |

### 3.3 Semantic Signal & Waveform Tokens

| Token | Value | Usage |
| :--- | :--- | :--- |
| `--accent-primary` | `#2563eb` | Active `Play`/`Pause` button, primary `Apply Loop` / `Start Export` CTA |
| `--accent-bright` | `#38bdf8` | Selected clip `2px` border, live BPM readout, active automation pill border |
| `--accent-playhead` | `#ef4444` | `1.5px` playhead line & `7px` ruler playhead cap |
| `--accent-loop` | `#f59e0b` | Loop region border (`2px`), edge handles, and ruler `[In..Out]` range bar |
| `--accent-loop-fill` | `rgba(245, 158, 11, 0.24)` | Loop region translucent fill |
| `--accent-solo` | `#eab308` | Active Deck `S` (Solo) button (`#422006` bg, `#fde047` text) |
| `--accent-mute` | `#ef4444` | Active Deck `M` (Mute) button (`#450a0a` bg, `#fca5a5` text) |
| `--accent-danger` | `#f87171` | Inline status error text, destructive action hover border |
| `--accent-success` | `#34d399` | Export complete / cache-hit indicator, stereo meter nominal green |
| `--wf-clip-bg` | `rgba(37, 99, 235, 0.14)` | Unselected song clip fill |
| `--wf-clip-border` | `#3b82f6` | Unselected song clip `1px` border |
| `--wf-clip-selected-bg` | `rgba(56, 189, 248, 0.22)` | Selected song clip fill |
| `--wf-low-band` | `rgba(249, 115, 22, 0.84)` | `< 250 Hz` LR4 Low-End bass/kick waveform bars (`256`-sample / `0.5px` columns) |
| `--wf-midhigh-band` | `rgba(56, 189, 248, 0.82)` | `>= 250 Hz` LR4 Mids & Highs waveform bars (`256`-sample / `0.5px` columns) |
| `--wf-tick-beat` | `rgba(255, 255, 255, 0.09)` | Sub-beat & beat tick marks (`3px` top/bottom hairlines) |
| `--wf-tick-bar` | `rgba(255, 255, 255, 0.18)` | Bar downbeat tick marks (`6px` top/bottom hairlines) |

### 3.4 Complete 31-Parameter Automation Color & Mapping Registry

Note: `roll.active` is assigned rose-pink (`#fb7185`) rather than `#ef4444` so horizontal Beat Roll segments never visually collide with the vertical red playhead.

| Category | `ManipulationKind` | UI Label | Line Hex | Node Hex | Physical Range | Law | Neutral Default ("No Effect") | DSL Format |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Core** | `tempo` | Tempo | `#f8fafc` | `#ffffff` | `60.0 – 200.0 BPM` | Linear | Track / `initial_bpm` | `128.0` |
| **Core** | `fader` | Fader | `#f59e0b` | `#fbbf24` | `0 – 100%` | Linear | `100%` (`1.0` unity) | `85%` |
| **Core** | `pan` | Stereo Pan | `#06b6d4` | `#22d3ee` | `-100% (L) – +100% (R)` | Bipolar | `0%` (`0.0` center) | `-25%` |
| **EQ** | `eq.low` | EQ Low | `#10b981` | `#34d399` | `0 – 100%` | Linear | `100%` (`1.0` flat) | `0%` |
| **EQ** | `eq.mid` | EQ Mid | `#14b8a6` | `#2dd4bf` | `0 – 100%` | Linear | `100%` (`1.0` flat) | `100%` |
| **EQ** | `eq.high` | EQ High | `#38bdf8` | `#7dd3fc` | `0 – 100%` | Linear | `100%` (`1.0` flat) | `60%` |
| **Filter** | `filter.cutoff` | Cutoff | `#a855f7` | `#c084fc` | `20 Hz – 18,000 Hz` | Log | `1000 Hz` | `1200Hz` |
| **Filter** | `filter.resonance` | Resonance | `#8b5cf6` | `#a78bfa` | `0.50 – 12.00 Q` | Linear | `0.71 Q` (Butterworth) | `0.71` |
| **Filter** | `filter.mix` | Filter Mix | `#6366f1` | `#818cf8` | `0 – 100%` | Linear | `100%` (`1.0`) | `100%` |
| **Filter** | `color_filter` | Color Filter | `#d946ef` | `#e879f9` | `-100% (LPF) – +100% (HPF)` | Bipolar | `0%` (`0.0` bypass) | `-50%` |
| **FX** | `gate.mix` | Tempo Gate | `#eab308` | `#facc15` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `50%` |
| **FX** | `crush.mix` | Bitcrusher | `#84cc16` | `#a3e635` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `35%` |
| **FX** | `drive.mix` | Drive | `#f97316` | `#fb923c` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `40%` |
| **FX** | `flanger.mix` | Flanger | `#22c55e` | `#4ade80` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `30%` |
| **FX** | `roll.active` | Beat Roll | `#fb7185` | `#fda4af` | `0 (Off)` or `1 (On)` | Step | `0` (Off) | `1` / `0` |
| **Sends** | `send.echo` | Echo Send | `#ec4899` | `#f472b6` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `25%` |
| **Sends** | `send.reverb` | Reverb Send | `#f43f5e` | `#fda4af` | `0 – 100%` | Linear | `0%` (`0.0` dry) | `20%` |

---

## 4. Layout Architecture: Refined "Console Dock"

### 4.1 Structural Diagram

```mermaid
flowchart TD
    subgraph App["App Shell (100vw × 100vh, Studio Dark Mode)"]
        TopBar["Top Transport Bar (40px): Project + Undo/Redo | SVG Transport + Master LCD | Settings ⚙ + Export…"]
        subgraph Main["Main Workspace (flex: 1, min-height: 0)"]
            Dock["Left Console Dock (240px default, drag-resizable 200–640px / 36px collapsed): Selected Clip & Loop | Tempo Mode | Automation Matrix + Keyframe Inspector"]
            subgraph Arrange["Arrangement View (flex: 1, min-width: 0)"]
                TopStrips["Pinned Header Gutter (104px) + Sticky Bar/Beat Ruler (26px) + Master Tempo Curve Strip (22px)"]
                Decks["Deck Rows (flex: 1): [104px Deck Header: Name, S, M, +Song, Meter] + [Full-Height Waveform & Curve Canvas]"]
                BottomNav["Navigation Bar (32px): [104px +Add Deck] + [Overview Minimap Scrollbar] + [Logarithmic Zoom Pod]"]
            end
        end
        Footer["Status & Telemetry Footer (24px): Action/Error Log | Hover Bar.Beat | Snap Resolution"]
    end
    TopBar --> Main --> Footer
```

### 4.2 ASCII Wireframe

```
+--------------------------------------------------------------------------------------------------+
| [New][Open] summer_set.mix | [↶][↷]      [|<][<<][ ▶ Play ][■][>>][>|]  [01:14.82 | Bar 17.2 | 126.4 BPM ↗]      [🎧 Click][🔁] [⚙] [Export…] |
+------------------------+----------+--------------------------------------------------------------+
| CONSOLE DOCK       [«] | TIME     | bar 1       bar 5       bar 9  [In=========Out]     bar 17   |
|------------------------+----------+--------------------------------------------------------------|
| SELECTED CLIP   Deck A | BPM Auto | 124.0 ───────────────╲ 126.4 ╲─────────────── 128.0 BPM      |
| midnight_groove.flac   +----------+--------------------------------------------------------------+
| Key: 8A  • -13.9 LUFS  | Deck A × | [ midnight_groove • 124.0 BPM (+1.9%)                      ] |
| Move: [A*][B]          | [S][M][+]| [ ████████████▒▒▒▒█████║Loop 4.0b ×4║████████████╲         ] |
| Song BPM:     [124.0]  |          | [ ─────────────────────●══════════════════════════╲─────── ] |
| [✂ Split] [⟳ Loop Reg] +----------+--------------------------------------------------------------+
| Loop: [×2][×4*][×8][4] | Deck B × |                         [ horizon_pulse • 128.0 BPM        ] |
| [  Apply Loop  ] [Esc] | [S][M][+]|                         [ ▒▒▒▒████████████████████████████ ] |
|------------------------|          |                         [ ────────╱═══════════════════════ ] |
| TEMPO & SYNC           +----------+--------------------------------------------------------------+
| Mode: [Auto X-Fade ▾]  | [+ Deck] | Minimap: [ ▬▬▬ [=======|====] ▬▬▬▬▬ ]   Zoom: [-]──●──[+][Fit]|
|------------------------+----------+--------------------------------------------------------------+
| AUTOMATION  [All (3)]  | Ready — Cached beatmarkers loaded           Hover: Bar 9.1 | Snap: 0.25b|
| [● Tempo•] [● Fader•]  +-------------------------------------------------------------------------+
| [● EQ Low•][○ EQ Mid]  |
| [○ EQ High][○ Cutoff]  |
| ...                    |
| Point: 32.00b @ 85%    |
+------------------------+
```

### 4.3 Viewport Budget & Dynamic Scaling

- **Vertical Chrome Overhead:** `40px` (TopBar) + `26px` (Ruler) + `22px` (Tempo Strip) + `32px` (Minimap/Zoom Bar) + `24px` (Footer) = **`144px` fixed**.
- **Waveform Lane Height:** `clamp(124px, Math.floor((windowHeight - 144) / deckCount), 220px)`. Because `Deck A` headers moved into the `104px` left gutter, clips occupy `laneHeight - 8px` (`4px` top/bottom padding) instead of losing `24px` per lane — yielding **~15% taller waveforms** even with the new `22px` Master Tempo Strip!

---

## 5. Detailed Component Specifications

### 5.1 Top Transport Bar (`40px`)

1. **Left — Project & Undo Cluster:**
   - `New` (`Ctrl+N`), `Open` (`Ctrl+O`), active project pill (`summer_set.mix` with full path tooltip; auto-restored from `last_project.txt` on launch), divider, icon-compact `Undo` (`Ctrl+Z`) and `Redo` (`Ctrl+Shift+Z`).
2. **Center — SVG Transport Pod & Master LCD Bezel:**
   - **6 SVG Transport Buttons:** `Mix Start` (`Home`), `Prev Song Boundary` (`[`), `Play / Pause` (`Space`, fixed `84px` width so label changes never shift neighbors), `Stop` (`Shift+Space`), `Next Song Boundary` (`]`), `Mix End` (`End`).
   - **Inset Master LCD (`#09090b`, `1px solid #27272a`, `tabular-nums`):**
     - `MM:SS.cc` wall-clock time (`01:14.82`)
     - `Bar B.b` musical counter (`Bar 17.2`)
     - `126.4 BPM` in `--accent-bright` (shows `↗` or `↘` when ramping).
3. **Right — Session & Output Cluster:**
   - Compact icon/pill toggles for `Click` (metronome) and `Loop` (`L` — loops `[In..Out]` range if set, otherwise full mix) + `Follow` (`F` — auto-scrolls playhead, auto-disengaged on manual scroll).
   - `⚙` **Settings Menu Popover:** Houses `Clear Analysis Cache` (with cached file count), `Sample Rate` (`44.1 / 48 kHz`), and `Target LUFS` (`-14.0 LUFS`).
   - `Export…` **Primary Action (`Ctrl+E`):** Toggles an anchored `280px` popover:
     - `Export Name` text input
     - Scope radio pills: `Full Mix` vs `Ruler Range (In–Out)` (disabled if no range set, showing exact `MM:SS – MM:SS` span when set!)
     - Checkboxes: `CUE Sheet + Tracklist (.cue, .json, .txt)`
     - `Render 24-bit FLAC` button → transforms into an inline progress bar during render.

---

### 5.2 Left Console Dock (`240px` Default, Resizable / `36px` Collapsed)

Collapsible via header `«` button (`B` shortcut). Ordered by frequency of inspection.

**Resizable edge:** a `7px` hit strip on the dock's right border (a `col-resize` separator that
highlights in `--accent-bright` on hover or drag) resizes the dock between `200px` and `640px`,
never more than `60%` of the window. Double-clicking it resets to `240px`. When it has keyboard
focus, `←`/`→` step `16px` (`Shift` = `64px`) and `Home`/`End` jump to the limits. The width is
saved in `localStorage` (`djmix.dockWidth`) and restored on launch. Width transitions are off
while dragging so the edge tracks the pointer exactly.

#### 1. Selected Song & Loop Region Card (Reserved `168px` min-height)
- **Empty State:** Quiet dashed frame: *"Click any clip on the timeline to inspect BPM, key, split, or loop."* (Prevents vertical jumping of panels below.)
- **Selected State:**
  - **Title & Badges:** Track ID, source filename tooltip, musical `Key` badge (`8A` / `Am`), `LUFS` badge (`-13.9 dB`), and instant **Deck Mover** segmented buttons (`[A][B][C][D]`) to reassign deck in one click.
  - **Timing & Speed:** `Native BPM` numeric input (`40–240`, step `0.1`, updates `track.bpm`) + `Pitch Mode` toggle (`KeyLock` vs `Vinyl`).
  - **Clip Tools:**
    - `✂ Split (S)` — splits clip at `cursorBeat` (down to `0.0625b` from edges).
    - `⟳ Loop Region (R)` — enters amber drag-selection mode on canvas.
    - `🗑` (`Del`) — removes clip (undoable).
  - **Loop Region Controls (visible when `loopSelectMode` or `loopRegion` active):**
    - Region readout (`16.00b – 20.00b (4.00b)`) + quick repeat chips (`×2`, `×4`, `×8`, `×16`) + custom numeric input (`2..64`) + `Apply Loop (Enter)` + `Cancel (Esc)`.

#### 2. Tempo Mode Strip
- Compact segmented switch: **`Auto Crossfade`** (default — crossfades BPM across overlapping clips) vs **`Manual Override`**.
- When `Manual Override` is active, reveals `Master BPM` numeric input (`40–240 BPM`) right inline.

#### 3. Categorized Automation Matrix & Keyframe Inspector
- **Header Row:** `AUTOMATION` title + `All Curves (N)` pill (where `N` is the count of currently automated parameters).
- **2-Column Categorized Pill Grid** (*Core*, *EQ*, *Filter*, *FX & Sends*):
  - Each pill shows its `7px` color dot + short name.
  - **Selecting an effect is a drawing mode.** Clicking a pill selects that effect: its lanes come forward, empty-lane clicks place points and curve segments take new points. Clicking the selected pill again, the `×` beside its name in *Effect Controls*, `All Active`, or `Esc` deselects it. With no effect selected, every curve stays visible and existing keyframes can still be selected and dragged, but a click never adds a point: it selects, moves or trims songs, or seeks. The lane cursor says which mode is on: `crosshair` where a click would draw, the normal arrow where it would not.
  - **Active-Automation Indicator:** Parameters that already contain `>= 1` keyframes on any deck render a **solid glowing color dot** and subtle `#1e1e24` fill; unused parameters at neutral default render a **hollow ring dot** so the user immediately sees what is automated on the mix!
- **Selected Parameter / Keyframe Footer (`tabular-nums`):**
  - Shows active parameter's neutral default (`Fader • Default: 100% (Unity)`).
  - When a keyframe node is selected on the canvas, displays exact **`Beat`** (`32.2500b`), **`Value`** (`85%`), **`Curve`** (`Linear` / `S-Curve` / `Step`), and a `Delete Point` button for precision keyboard entry without mouse-slip! `Beat` is a mix beat; for a song's keyframe it is written back on the song's grid and cannot go before the song's beat 0.
  - With no parameter selected, the hint reads *"Select an effect below to edit its settings. Shift+drag across the lanes to clear the effects inside a window."*

---

### 5.3 Arrangement View: Headers, Ruler, Tempo Strip, Lanes & Minimap

#### 1. Pinned Left Gutter (`104px` wide)
- **Ruler Corner (`26px`):** Displays `BAR . BEAT`.
- **Tempo Corner (`22px`):** Displays `BPM` + `Auto`/`Man` micro-tag.
- **Per-Deck Header (`laneHeight`):**
  - `Deck A` label + hover `×` remove button (guarded if deck has clips: confirms or moves clips cleanly).
  - `S` (Solo, `1`–`4` keys), `M` (Mute), and `+` (Import FLAC directly onto this deck).
  - `4px` vertical stereo level bar on the right border of the header.
- **Bottom Gutter Cell (`32px`):** `+ Add Deck` button (enabled when `decks.length < 4`).

#### 2. Sticky Bar/Beat Ruler (`26px`) & Master Tempo Strip (`22px`)
- **Ruler (`26px`):**
  - `Click / Drag` anywhere on ruler = smooth playhead scrub.
  - `Shift + Drag` on ruler (or `I` / `O` keys at playhead) = sets/clears amber `[In .. Out]` range bracket for slice export and range looping (`Double-Click` ruler bracket clears it).
- **Master Tempo Strip (`22px`):**
  - Plots `TempoMap` BPM across `viewStartBeat .. viewEndBeat` in `#f8fafc` (`1.5px` line) with subtle min/max BPM labels (`124 → 128`), making auto-crossfade transitions transparent at all times. Clicking inside the strip selects `tempo` manipulation.

#### 3. Zoom-Adaptive Grid, Beatmarkers & 4× Finer Snap Engine
Waveform beatmarkers (`custom_beats_sec` from cached `stratum-dsp` analysis, linearly subdivided when `tickStep < 1`) and magnetic beat snapping scale across 7 zoom tiers:

| Zoom Window (`visibleBeats`) | Visible Measures | Ruler Grid (`stepBeats`) | Waveform Beatmarkers (`tickStep`) | Magnetic Snap (`tickStep / 4`) | `+ Alt` Key |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **`> 320b`** | `> 80 bars` | `16b` | **`8b`** (2 bars) | **`2.0b`** | Free (`0.0001b`) |
| **`160b – 320b`** | `40 – 80 bars` | `16b` | **`4b`** (1 bar) | **`1.0b`** | Free |
| **`64b – 160b`** | `16 – 40 bars` | `4b` | **`2b`** (half bar) | **`0.5b`** (8th) | Free |
| **`32b – 64b`** *(Default)* | `8 – 16 bars` | `4b` | **`1b`** (every beat) | **`0.25b`** (16th) | Free |
| **`16b – 32b`** | `4 – 8 bars` | `1b` | **`0.5b`** (8th notes) | **`0.125b`** (32nd) | Free |
| **`4b – 16b`** | `1 – 4 bars` | `0.5b` | **`0.25b`** (16th notes) | **`0.0625b`** (64th) | Free |
| **`1b – 4b`** *(Micro)* | `0.25 – 1 bar` | `0.25b` | **`0.125b`** (32nd notes) | **`0.0625b`** (64th) | Free |

#### 4. Waveform Clips, Trim Re-Expansion Ghosts & Automation State Machine
- **Full-Height Clips:** Drawn from `y0 + 4` to `y0 + laneHeight - 4`, aligned to `downbeatBeats + cueInBeats`. Semi-transparent top-left pill badge (`rgba(9, 9, 11, 0.72)`) keeps `track_id • 124.0 BPM` legible over loud waveforms.
- **Trim Re-Expansion Ghost:** While dragging a clip's `8px` left/right trim handle, a faint dotted outline displays the recording's full un-cropped boundaries (`[startBeat - cueIn .. startBeat + maxRemaining]`), showing exactly how far a split/cut song can be expanded back out.
- **Automation Curve State Machine (Safe Select & Neutral Default):**
  - **Points are contained:** an effect lasts from its first point to its last. Before the first point and after the last, the parameter is at its neutral default, in the audio as on screen. So no line is drawn there, and nothing extends to the end of the song.
  - **0 Keyframes:** With the effect selected, a faint dashed reference line at `default_value` shows "no effect". First click creates **Point #1**.
  - **1 Keyframe:** Just the point: a lone point has no extent and no effect. Second click creates **Point #2**, forming the **first line/ramp**.
  - **2+ Keyframes:** A solid `2px` line from the first point to the last, point to point. Each segment is drawn in its curve's shape (`Linear`, `S-Curve`, `Exp`, `Log`, `Step`), the same shape the audio follows, and segment hit-testing follows the drawn shape.
  - **Node Gestures:** `Click` = Select node (white outer ring); `Drag` = Move `(beat, value)` with floating `85% @ 32.25b` tooltip; `Drag on segment` = Insert intermediate node; `Right-Click` / `Double-Click` / `Del` = Delete node; `Esc` = Cancel in-progress drag.
- **Effects Belong to Songs:** Keyframes drawn on a lane join the song under them on that deck (or the nearest earlier one) and are stored in that song's `play` block. Dragging a clip shows its keyframes as faint ghosts at the drop position, and the keyframes travel with the clip when it moves in time or to another deck. Trims, splits and loops keep them on the same audio. A song's keyframe cannot be dragged before the song's beat 0.
- **Range Clear (`Shift+Drag` on lanes):** Draws a translucent window across the decks it spans, labelled `Clear N effects`, with a rose (`#fb7185`) ring on every keyframe that would go. On release, effects lying **wholly** inside the window are deleted in one undoable edit; anything reaching past either edge stays (and so does anything sharing a script statement with it). `Esc` cancels. If nothing qualifies, the footer says *"No effects lie wholly inside …"* and nothing changes. With one parameter selected in the Dock only its lanes are cleared; with `All Curves`, every lane.

#### 5. Bottom Overview Minimap & Logarithmic Zoom Bar (`32px`)
- **Overview Minimap (`flex: 1`):** Draws mini colored bars for every clip across `0 .. totalBeats`, the red playhead line, amber `[In..Out]` region, and a bright-bordered viewport window (`viewStartBeat .. viewEndBeat`). Dragging the window pans freely past the playhead (auto-unchecking `Follow`); dragging its edges zooms horizontally.
- **Wheel Panning:** Horizontal wheel input pans the decks from anywhere in the Arrangement View (lanes, deck headers, the minimap bar, or the empty space below the last deck) and unchecks `Follow`. Panning is 1:1 in pixels for trackpads and smooth wheels; a lone side-wheel notch moves at least `40px` so it never feels stuck (macOS reports a slow notch as about `4px`).
- **Logarithmic Zoom Pod (`220px`):** `-` button, logarithmic slider (`visibleBeats = 1 * Math.pow(totalBeats, 1 - sliderNorm)`), `+` button, `Fit` button, and fixed `48px` readout (`32.0b`).

---

## 6. Interaction & Keyboard Shortcut Matrices

### 6.1 Pointer & Modifier Matrix

| Surface / Target | Primary Gesture | Secondary / Modifier | Cursor | Result |
| :--- | :--- | :--- | :--- | :--- |
| **Ruler (`26px`)** | Click / Drag | `Alt` = free; `Shift+Drag` = set `[In..Out]` | `ew-resize` | Scrubs playhead or defines export/loop range |
| **Master Tempo Strip (`22px`)** | Click | — | `pointer` | Switches active parameter to `tempo` |
| **Keyframe Node (`< 12px`)** | Click = Select; Drag = Move | `Right-Click` *(effect selected, or off a song)* / `Dbl-Click` = Delete; `Alt` = free | `grab` / `grabbing` | Selects/edits node without accidental deletion |
| **Curve Segment (`< 9px`)** | Drag *(effect selected)* | `Alt` = free | `ns-resize` | Inserts & drags new intermediate keyframe; with no effect selected the click goes to the song beneath |
| **Empty Lane (`< 2` pts)** | Click *(effect selected)* | `Alt` = free | `crosshair` | Places Point #1, then Point #2 (first line), even over a song |
| **Clip Edge (`< 8px` L/R)** | Drag | `Alt` = free | `ew-resize` | Trims or re-expands clip with full-extent ghost |
| **Clip Body (Normal)** | Click = Select + Seek; Drag = Move | `Alt` = free; `Right-Click` = song menu | `move` | Moves clip across beats or between Deck lanes; the menu (selecting the song first unless already selected) offers Split at playhead (every selected song the playhead is inside), Combine clips (touching parts of a split song rejoin losslessly; any other two or more songs are rendered into one new file that replaces them), Copy, Cut, Paste at playhead, Insert song after… and Replace with… (one song; both pick the song in the Library) and Delete. With no effect selected a right-click on a song always opens the menu, never deletes a point |
| **Empty Lane** *(no effect selected)* | Click = Deselect + Seek; Drag = Box select | `Ctrl/Cmd+Drag` = add to selection; `Esc` cancels; `Right-Click` = Paste here (when songs are copied) | `default` | Selects the songs lying wholly inside the box's beat range on the decks it touches, live as it grows. Paste here puts the first copied song on that deck at that (snapped) beat, the others in their places relative to it |
| **Clip Body (`Loop Region`)** | Drag (or drag amber handles) | `Alt` = free | `col-resize` | Defines/refines `[startBeat..endBeat]` loop window |
| **Minimap Lens** | Drag body = Pan; Drag edge = Zoom | Click outside = Jump | `grab` / `ew-resize` | Navigates entire mix; unchecks `Follow` |
| **Canvas Wheel** | `Wheel` over lanes/ruler = Zoom at cursor | Side wheel / `Shift+Wheel` / `deltaX` = Pan from anywhere in the arrangement, incl. empty space below the decks, deck headers and minimap (`lib/wheel.ts`: 1:1 px, a lone notch moves ≥ 40 px) | — | Zooms around mouse beat or pans independently |
| **Lanes Range Clear** | `Shift+Drag` across lanes = window | Release = clear effects lying wholly inside the window on the decks it spans (`Esc` cancels) | — | Effects reaching past either edge stay; preview rings what goes; undoable |
| **Inspector Edge** | Drag = resize Console Dock (200–640 px, ≤ 60% of window) | Double-click = reset to 240 px; arrows when focused | `col-resize` | Width remembered across launches |

### 6.2 Keyboard Shortcuts

| Key | Action | Key | Action |
| :--- | :--- | :--- | :--- |
| `Space` | Play / Pause / Resume | `S` | Split selected clip at playhead |
| `Shift + Space` | Stop playback | `R` | Toggle Loop Region tool (`Enter` = Apply) |
| `Home` / `End` | Mix Start / Mix End | `I` / `O` | Set Ruler `In` / `Out` point at playhead |
| `[` / `]` | Prev / Next song boundary | `Delete` / `Backspace` | Delete selected keyframe or selected clip |
| `1` – `4` / `0` | Solo Deck `A`–`D` / Clear Solo | `L` / `F` / `B` | Toggle Loop / Follow / Collapse Dock |
| `Z` | Zoom to Fit (`0 .. totalBeats`) | `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo |
| `Ctrl+N` / `O` / `E` | New / Open / Export Popover | `Escape` | Cancel active drag, loop tool or selected keyframe; with none of those, deselect the selected effect |

---

## 7. Svelte 5 Component Architecture & Migration Plan

The prototype `TransportBar.svelte` is retired and replaced by modular Svelte 5 runes components:

```
ui/src/
├── styles/
│   └── tokens.css                 # Single dark-mode token sheet & tabular-nums utilities
├── stores/
│   ├── project.svelte.ts          # ProjectSnapshot, transport, undo/redo, loopRegion, inOutRange
│   └── ui.svelte.ts               # dockCollapsed, dockWidth, selectedKf, viewport + panByWheel, popovers, hoverBeat, altHeld
├── lib/
│   ├── manipSpecs.ts              # The 17-parameter registry (§3.4): ranges, laws, defaults, DSL formats
│   ├── wheel.ts                   # Wheel events → pan pixels (side wheel, trackpad, notch minimum)
│   └── effectRange.ts             # Which effects a range clear removes
├── components/
│   ├── TopTransportBar.svelte     # 40px header + anchored Settings & Export popovers
│   ├── ConsoleDock.svelte         # Resizable (200–640px) / 36px left inspector (Clip/Loop card, Tempo Mode, Automation Matrix)
│   ├── TimelineCanvas.svelte      # Arrangement: Ruler + TempoStrip + lanes, clip/keyframe gestures, range clear, wheel
│   ├── DeckHeaderColumn.svelte    # Pinned 104px per-deck headers (Name, Solo, Mute, +Song, Remove, Meter)
│   ├── MinimapNavBar.svelte       # 32px Overview Minimap lens + Logarithmic Zoom pod
│   └── StatusFooter.svelte        # 24px action/error log + Hover Bar.Beat & live Snap readout
└── App.svelte                     # Root layout grid, dock resize edge, drag-and-drop FLAC listener, global shortcut router
```

### Implementation Sequence
1. **Step 1 — Tokens & Layout Shell:** Create `tokens.css` and `ui.svelte.ts`; build `TopTransportBar.svelte` (with SVG icons, fixed-width Play/Pause, `MM:SS.cc` + `Bar.Beat` LCD, and `⚙` / `Export…` popovers) and `StatusFooter.svelte`.
2. **Step 2 — Pinned Deck Headers & Console Dock:** Build `DeckHeaderColumn.svelte` (1-click per-deck `+ Song`, `Solo`, `Mute`, `+ Add Deck`) and `ConsoleDock.svelte` (fixed-height Selected Clip/Loop card + categorized Automation Matrix with active-keyframe dots & keyframe numeric inspector); delete old `TransportBar.svelte` and `.legend`.
3. **Step 3 — Canvas, Ruler, Tempo Strip & Safe Keyframes:** Add sticky `26px` Ruler scrub + `[In..Out]` range brackets, `22px` Master Tempo Strip, full-height clip rendering, trim re-expansion ghosts, neutral `default_value` reference lines, and safe Click-to-Select / Right-Click-or-Del-to-Delete keyframes.
4. **Step 4 — Minimap & Logarithmic Zoom:** Build `MinimapNavBar.svelte` with clip silhouettes, viewport lens pan/zoom, and logarithmic zoom curve.

---

## Appendix A: Evaluated Layout Alternatives

- **Proposal A ("Studio Rail" — Two-Row Top Toolbar):** Rejected because placing contextual clip, loop, and automation controls in horizontal headers causes toolbar wrapping or shifting buttons.
- **Proposal B ("Console Dock" — Selected & Refined):** Combines a single `40px` transport header, a collapsible `240px` left inspector for stable contextual cards, and a `104px` per-deck track header gutter for direct lane actions.
- **Proposal C ("Bottom Tool Strip"):** Rejected due to excessive vertical eye travel between top readouts and bottom editing controls.
