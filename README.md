# BeatWeave

Offline, script-driven DJ set mixer. A `.mix` script or `.set` setlist places audio tracks on decks along a
bars-and-beats timeline and automates EQ, filters, FX, stems, and tempo; the engine renders the set
to 24-bit FLAC or MP3 with a `.cue` sheet and tracklist. A Tauri + Svelte desktop app edits the
same mix both ways.

Developed on both **macOS** and **Linux**; keep both working.

Design docs: [backend](docs/BACKEND_DESIGN.md),
[GUI](docs/GUI_DESIGN.md), and [design language](docs/DESIGN_LANGUAGE.md).

![BeatWeave Setlist View](docs/images/setlist-view.png)

## Prerequisites

Both platforms need **Rust 1.94+** (via [rustup](https://rustup.rs)) and **Node.js 22.18+**.
Rubber Band (v4.0.0) is compiled statically from `crates/mix-dsp/vendor/rubberband` by default
(set `DJMIX_SYSTEM_RUBBERBAND=1` to link system `librubberband >= 3.0.0` via `pkg-config` instead).
FLAC files are written with libFLAC, the reference encoder, compiled from source by the
`libflac-sys` crate: building needs **CMake** (`brew install cmake`, `apt install cmake`,
`dnf install cmake`, or without root `pip install --user cmake`).

rustup installs `cargo` into `~/.cargo/bin`. If a new shell can't find it, run
`source "$HOME/.cargo/env"` (or add that line to your shell profile).

### macOS

```sh
xcode-select --install          # C toolchain, if not already installed
brew install node cmake
```

### Linux

The desktop app needs Tauri's WebKitGTK prerequisites; preview playback needs ALSA headers,
and optional GPU stem separation uses Vulkan drivers (`vulkan-icd-loader` + GPU driver; falls back to CPU otherwise).
See [Tauri's Linux prerequisites](https://v2.tauri.app/start/prerequisites/#linux) for other
distributions.

Debian / Ubuntu (22.04+):

```sh
sudo apt install build-essential cmake pkg-config libasound2-dev \
  libwebkit2gtk-4.1-dev libxdo-dev libappindicator3-dev librsvg2-dev patchelf
```

Fedora:

```sh
sudo dnf install alsa-lib-devel cmake pkgconf-pkg-config \
  webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel libxdo-dev patchelf
sudo dnf group install c-development
```

Arch:

```sh
sudo pacman -S --needed base-devel cmake pkgconf alsa-lib \
  webkit2gtk-4.1 appmenu-gtk-module libappindicator-gtk3 librsvg xdotool patchelf
```

## Build, test, run, and package

```sh
npm --prefix ui ci
npm --prefix ui run build          # the desktop app embeds ui/dist; build it before mix-tauri
cargo test --workspace

cargo run --release -p mix-tauri    # desktop app (embeds ui/dist)
cargo run --release -p mix-cli -- set new my_set.set song1.flac song2.flac
cargo run --release -p mix-cli -- set check my_set.set
cargo run --release -p mix-cli -- set render my_set.set         # -> exports/my_set/

# Hot-reload UI dev loop: the app loads the Vite server on localhost:1420 instead of ui/dist.
# Without the default `custom-protocol` feature the window is white unless that server runs.
npm --prefix ui run dev &           # or: (cd crates/mix-tauri && ../../ui/node_modules/.bin/tauri dev -- --no-default-features)
cargo run -p mix-tauri --no-default-features

# Build installable OS bundles (.dmg/.app on macOS, .deb/.AppImage on Linux):
(cd crates/mix-tauri && ../../ui/node_modules/.bin/tauri build)
```

For `cargo run`, rebuild `ui/dist` after changing anything under `ui/` (`tauri dev` hot-reloads UI changes automatically). The tests synthesize their own audio, so
they need nothing in `examples/` or `songs/`.

### Installing on macOS

The macOS app is signed ad hoc, not notarized by Apple, so the first time you open a downloaded
copy macOS blocks it ("can't be opened" or "is damaged"). Allow it once, either way:

- Open it, then go to **System Settings → Privacy & Security** and click **Open Anyway**.
- Or, after copying it to Applications: `xattr -dr com.apple.quarantine /Applications/BeatWeave.app`

An app you build yourself opens without this, since it was never downloaded.

---

## User Guide

**Tutorials.** New to the app? Turn on **Tutorials** with the **?** button at the right of the top
bar (or press `?`). Then point at any button, panel or lane: a small card follows the pointer
and says what it does, how to use it, and what any DJ terms mean. Tutorials are on at first
launch; the same button turns them off. With the keyboard, tabbing to a control shows its card.

### 0. Setlists and saved transitions

The **Setlist | Transition | Set** switch at the left of the top bar picks one of three views
(`Ctrl/Cmd+1`, `2`, `3`):

- **Setlist** is where a set is put together: the songs in order, and between each pair, a
  transition.
- **Transition** edits one transition in the timeline: its two songs on decks A and B, its
  effects, and extra audio on decks C and D. Open one with **Edit** in the setlist; the view
  then keeps it, unsaved changes and undo history included, until you save or discard it, so
  you can go to the setlist or the set and come back.
- **Set** shows the whole set in the timeline, every deck, song and transition, built from the
  saved transitions. Try things freely there: changes in the Set view are not kept. To keep one,
  edit that transition.

![BeatWeave Setlist view](docs/screenshots/setlist.png)

- **Start:** **New setlist**, **Open setlist**, or **Import a v1 mix…**. Importing saves each
  overlap between two songs in the mix as a transition, and keeps a gap (the first song
  stopping before the next comes in) as a transition with a gap. Files made with **Combine into
  file** (`combined/combined_….flac`) become clips of the transition they play in, not songs.
  It lists anything it could not carry over (effects in a song's body, loops).
- **Rendered files listed as songs:** a setlist imported before rendered files became clips
  lists them as songs, which splits one transition into several. The setlist marks them
  *Rendered file* and offers **Move into transitions**: the songs either side get one saved
  transition that plays the renders as clips, and the set sounds as it did. One step to undo.
- Each song shows its album art (embedded in the FLAC, else a `cover.jpg` or `folder.jpg`
  beside it), with the title and artist beside the art. A small letter on the art is its deck.
  The transition into the next song sits between the two, with its picker, **Edit** and **⋯**.
- **Add songs:** drag them from the library panel on the right, or double-click them.
  A song already in the setlist has a blue badge with its place in the set (`3`, or `3+` when
  it is in more than once). Each song shows its BPM, key (Camelot), length and loudness (LUFS). Click a column heading
  to sort by it (again to reverse, a third time for the usual order). The search box also
  matches a key (`8A`) or a tempo (`128`). Drag the panel's left edge to resize it; wider
  shows more columns, and double-clicking the edge resets it.
  **⇄** beside a song's art, then a click on a library song, swaps it. **×** removes it. Its
  transitions stay in the library.
- **Reorder:** drag a song. Drag a **transition** to move it together with its two songs; hold
  **Alt** while dragging to move its whole run of saved transitions.
- **Transitions:** each one is marked *Saved*, *Auto* (generated: a 16-bar blend with a bass
  swap), or *Does not fit*. That last one is a saved transition that clashes with its
  neighbours, so the auto transition plays instead. The menu on each transition picks the pair's
  default, another saved variant, or auto. **⋯** makes a variant the default, renames it, or
  deletes it.
- **Edit a transition:** **Edit** opens the two songs in the Transition view, with a few bars of
  each around the overlap. A pair with no saved transition yet starts blank: the automatic
  blend's timing and tempo match, but none of its effects. **Edit** on the transition already
  open goes back to it as you left it. Move the incoming song to change where the transition starts and how long
  it lasts, and draw effects inside the overlap as usual. **Save** updates the transition in
  every setlist that uses it. **Save as variant…** keeps the original and adds a new version.
  **Discard** leaves it unchanged. **Save & next →** saves and opens the next transition in the
  setlist. The editor opens with the overlap set as the loop range and Loop on, so **Space**
  repeats the transition while you work. Drag on the ruler to loop just part of it.

![BeatWeave Transition editor](docs/screenshots/transition.png)
- **Add extra audio to a transition:** in the editor, use **+ Add Deck** and put audio on deck
  C or D. It can be another song from the library, or one of its stems: solo it with **S**, or
  an effect on just one stem mutes the others. It can also be an acapella or sample, or a file
  you made with **Combine into file**. It's saved as one of the transition's **clips** and
  plays wherever the transition is used. The setlist shows **+N clips** on that transition.
  Clips can start before the overlap or run past it. Extra audio left on deck A or B (another
  song, a sample, a second piece of either song) is moved to deck C or D when you save, to
  whichever is free for its whole length, and a note says so. If both are busy there, saving
  stops and says which audio to make room for. Files that aren't library songs are copied
  into the app's data folder (`transitions/media`) when you save. Decks A and B always hold the
  transition's two songs.
- **Change a transition's length:** in the editor's bar, **Length** shows the overlap in bars
  (negative for a gap, shown as *N bars gap* in the setlist).
  Use **−**/**+** (4 bars at a time) or type a number and press Enter. The effects and tempo
  change inside stretch or shrink to fit. **end moves** lets the first song play on longer, and
  the rest of the setlist keeps its timing; past the end of its audio it plays silence, which
  leaves room at the end of the transition for the next song alone (its effects and clips).
  **start moves** brings the next song in sooner, and the songs after it move earlier with it.
  The next song always comes in at the same beat of its own. A length the next song has no
  audio for, that starts before the first song's audio, or that would run into the transition
  before or after, is refused, and the message gives the longest that fits. A gap can be made shorter, longer,
  or into an overlap; an overlap stays at least a beat. It's one undo step, and nothing is kept
  until you **Save**. The loop covers the whole transition: its overlap or gap, and its clips.
- **Play set** (or **Space**) plays the set right on the setlist screen. Click a song's album
  art to start from that song. Keep editing while it plays. Changes after the
  next song are heard when the set gets there. The song playing and the next one are locked
  (marked *Playing now* and *Up next*), but the transition into the next song can still be
  switched until it starts. **Edit** on a transition needs the set stopped.
- While the set plays, the song playing grows into a **Now Playing** card. It shows the song's
  cover, its tempo and deck, and a seek bar. Striped parts of the bar are where it mixes in and
  out. Click the bar to play from there, or use **←**/**→** for 5 s jumps (with **Shift**, 30 s).
  Previous goes back to the song's start; press it again near the start for the song before.
  Next skips to the transition into the next song. Below that, **Up next** shows the next song,
  how long until it comes in, and which transition brings it in.

![BeatWeave Now Playing card](docs/screenshots/nowplaying.png)
- **Set timeline** opens the whole set in the Set view.
- **Export…** renders the set as it plays now to 24-bit FLAC or MP3 in `exports/<name>/` beside the
  setlist file. With **CUE sheet and tracklist** on (the default), it also writes a `.cue` and a
  `tracklist.txt`, timing each song from where its transition starts. Rendering uses its own
  engine, so you can keep listening and editing while it runs. A long set takes a few minutes,
  with progress shown, and **Show in Finder** opens the folder when it's done.
- Transitions and song grid fixes are saved in the library data folder
  (macOS `~/Library/Application Support/BeatWeave`, Linux `~/.local/share/beatweave`;
  `DJMIX_DATA_DIR` overrides it), so every setlist can use them. Setlists are `.set` files kept
  wherever you like. See [the backend design](docs/BACKEND_DESIGN.md) and [the GUI design](docs/GUI_DESIGN.md).

### 1. Projects & Track Library

- **Older `.mix` projects** come in through **Import a v1 mix…** on the setlist screen, which
  turns one into a setlist with its transitions saved. The timeline no longer opens `.mix` files
  by itself: it shows a transition being edited, or the whole set.
- **Import audio into the Library:** Open the **Library** tab in the left Console Dock (`B` toggles dock collapse):
  - **+ Files** imports one or more audio files (FLAC, WAV, MP3, M4A/AAC, ALAC, OGG, AIFF, CAF, etc.) into the selected library folder.
  - **+ Folder** recursively scans a folder for supported audio tracks. It comes in as a library folder
    of the same name, its subfolders as folders inside it, and is automatically rescanned on future
    app launches to pick up any newly added tracks.
  - The Library holds each song once, recognised by its audio fingerprint: a file it already
    has at another path is skipped (the status bar says how many). If the old copy's file is
    gone, the song moves to the new path instead, keeping its folder, crates and analysis.
  - Imported tracks are analyzed in the background for **BPM**, **first downbeat**, **musical key**, **integrated loudness (LUFS)**, and dual-band waveform peaks, then cached locally on disk. Several tracks are analyzed at once (about 1 s per track in a release build). You can quit at any time: finished tracks are kept and the rest resume on the next launch.
- **Folders and crates** (**Folders & crates** in the Library tab, and on the setlist screen's
  library panel). Both are saved with the library (`library/organization.json` beside `library/index.json`
  in the data folder) and leave the files on disk where they are.
  - **Folders** nest, and each song is in exactly one folder or in none (**Not in a folder**).
    Click a folder to list its songs, its subfolders' included. **+** makes a folder (inside
    the selected one), a double-click (or `F2`) renames it, and **×** deletes it: its songs and
    folders move up a level, and no song leaves the library. Drag songs onto a folder to move
    them into it, or onto **Not in a folder**. Drag a folder onto another to nest it, or onto
    the **Folders** heading to bring it back to the top level. A library from before folders
    starts with one folder per folder its songs are in on disk.
  - **Crates** are named lists of songs. A song can be in any number of crates. Drag songs onto
    a crate to add them; while a crate is shown, a song's **×** takes it out of that crate only.
    Deleting a crate keeps its songs in the library. Removing a song from the library takes it
    out of its folder and every crate.
- **Browse, search, & place on decks:**
  - Filter tracks by title, artist, BPM, or key, and sort by **A-Z**, **BPM**, or **Key**. The Library header and search bar stay pinned while you scroll through your track list.
  - Set **Target Deck** (`A`–`D`) and click **+** on any track (or click **+** inside a deck header) to append it cleanly at the next measure boundary, or **drag & drop** a track straight onto any deck lane at the exact beat you want.

### 2. Timeline, Waveforms & Decks

![BeatWeave Set timeline view](docs/screenshots/timeline.png)

- **Dual-band waveforms:** Audio is colored by frequency energy—low end (`< 250 Hz`) in **warm orange** and mids/highs (`>= 250 Hz`) in **sky cyan**—with zoom-adaptive beat and bar ticks along the top/bottom edges of each clip.
- **Clip badges:** Each clip header displays `<song_name> - <artist_name> - <bpm> - <key>` with an emerald key badge next to the tempo. When time-stretched away from native tempo, it shows `<fileBpm> → <playBpm> BPM (<delta>%)`.
- **Decks (`A`–`D`):** Mixes start with 2 decks and can hold up to 4 decks (`+ Deck` / `×` on the last empty deck in the Inspector or deck header).
  - **S** (`1`–`4` keys, `0` clears solo): Solo a deck.
  - **M**: Mute a deck.
  - Real-time level meters sit next to each deck's controls.
  - **Resize decks:** Drag any deck header/lane bottom divider (double-click to auto-fit).
- **Zoom & scroll:**
  - Use **Wheel** over the timeline to zoom horizontally, and **Shift+Wheel**, a horizontal trackpad swipe, or the bottom minimap viewport to pan.
  - Drag the bottom minimap viewport or logarithmic zoom slider, or press **`Z`** to zoom-to-fit the whole mix and **`F`** to toggle playhead auto-follow.

### 3. Editing Clips (Move, Trim, Split & Loop)

Click a clip (when no effect is active—press `Esc` to exit effect-drawing mode) to select it and inspect it under the **Inspector** tab:

- **Move & multi-select:** Drag a clip horizontally in time or vertically onto another deck; all effects attached to that song move with it. Hold **`Ctrl`** (or **`Cmd`** on macOS) while dragging—or toggle **Ripple** in the top bar—to also shift every song starting after it by the same beat delta (keeping each following song on its own deck) so downstream transitions stay in sync. Hold **`Alt`** while dragging to bypass grid snapping, and use **`Ctrl/Cmd+Click`** or **`Ctrl/Cmd+A`** to select multiple clips.
- **Box select:** With no effect selected, drag from empty lane space to draw a box: it selects every song lying wholly inside it (in time) on the decks it touches. `Ctrl/Cmd+Drag` adds to the selection; `Esc` cancels the box.
- **Right-click menu:** Right-click a song (it is selected first unless it is already part of the selection) for **Split at playhead**, which splits every selected song the playhead is inside, **Combine clips** and **Delete**. Combining touching parts of a split song joins them back into one clip, with their effects still editable. Any other selection of two or more songs (on any decks, touching or not) is rendered into a new FLAC in `combined/` beside the script, exactly as it sounds with its effects baked in, and one clip of that file replaces them: a mashup you can move, trim and add effects to as a single song. It needs one steady tempo across the selection; undo brings the songs back (the file stays on disk). With an effect selected, right-clicking one of its points still deletes the point.
- **Copy, cut & paste songs:** Select songs and press **`Ctrl/Cmd+C`** (or **`Ctrl/Cmd+X`** to cut), or use the right-click menu. **`Ctrl/Cmd+V`** pastes them at the playhead, keeping their spacing, properties and effects (deck effects lying wholly inside a song come along too). Pasted songs stay on their own decks when those are free; if not, the decks swap round together to a layout where they don't land on other songs. To choose the spot yourself, right-click empty lane space and pick **Paste here**: the first song goes on that deck at that beat, and the others keep their places relative to it. The clipboard lasts until the app closes, so you can copy from one project and paste into another; songs from the same file with the same settings reuse the existing track instead of declaring it twice.
- **Insert a song between two songs:** Right-click a song → **Insert song after…**, then pick a song in the Library (its add button reads **Insert**; `Esc` or **Cancel** backs out). The new song starts exactly where that song ends, and the song that followed starts exactly where the new one ends, with no overlap: it and every later song move back by whole bars, keeping their decks and their effects. Make the transitions overlap afterwards by dragging. You can also drag a Library song onto a song with **Ripple** on (or `Ctrl/Cmd` held): a marker shows where it will go. The new song goes on a deck the previous song isn't on when one is free.
- **Replace a song:** Right-click a song → **Replace with…**, then pick a song in the Library (its add button reads **Swap**). The new song takes the old one's deck, start and end, lined up on the same downbeat when the old song had a lead-in. The old song's effects go with it; the new one arrives with none.
- **Trim (`cue_in` / `duration`):** Drag the left or right edge of any clip to crop or reveal its intro/outro cleanly along the beatgrid.
- **Split at playhead:** Position the playhead inside a selected clip and click **Split** in the Clip Inspector (or use the right-click menu). Automation crossing the split is partitioned cleanly across the two resulting clips.
- **Loop a region:** Click **Loop Reg** in the Clip Inspector, drag across the clip waveform to highlight a region, pick **`×2`**, **`×4`**, **`×8`**, or a custom repeat count (`2–64`), and click **Apply**.

### 4. Tempo, Beatmatching & Key/BPM Controls

- **Master Tempo (Top LCD & Inspector):**
  - Displays current timecode, `bar:beat`, and Master BPM. Click **`−`/`+`** (`Shift+Click` for `±0.5 BPM`) or type a BPM directly into the LCD.
  - Switch between **Auto Transitions** (default: smoothly S-curve ramps the mix tempo between clips with different **Play BPM** targets) and **Manual Lock** (locks playback across the entire mix to Master BPM).
- **Per-clip BPM controls (Clip Inspector):**
  - **Play BPM** (`−1`, `+1`, input box, **Native**, **Master**): Overrides the target tempo for a specific clip in Auto Transitions mode.
  - **File BPM** (`×½`, `×2`, input box, **Auto**): Fixes half-time/double-time beat detection on a track without changing the mix's target tempo; click **Auto** to restore the analyzer's detected BPM.
  - **Stretch (`KeyLock` / `Vinyl`):** `KeyLock` preserves musical pitch via Rubber Band R3 time-stretching; `Vinyl` links pitch to playback speed.

### 5. Automation, Filters & Effects

Select a parameter under **Automation & FX** in the Inspector (or click a stem lane button) to draw automation curves:

| Category | Parameters |
| :--- | :--- |
| **Core** | `Fader`, `Stereo Pan`, `Pitch Keyshift` |
| **3-Band EQ** | `EQ Low`, `EQ Mid`, `EQ High` (LR4 isolator) |
| **Filter** | `Low Pass Filter` (`lpf.mix`), `High Pass Filter` (`hpf.mix`), `Filter Cutoff`, `Filter Resonance`, `Filter Mix`, `Color Filter (LPF/HPF)` |
| **FX & Sends** | `Tempo Gate`, `Bitcrusher`, `Drive / Saturator`, `Flanger`, `Beat Roll`, `Echo Send`, `Echo Time (Beats)`, `Reverb Send`, `Phaser Mix`, `Chorus Mix`, `Sidechain Ducking`, `Tempo Auto-Pan`, `Tempo Tremolo`, `Shimmer Delay`, `Riser` |
| **Stems** | `Vocals Stem`, `Drums Stem`, `Bass Stem`, `Other / Melody Stem` |

- **Drawing keyframes:** With a parameter selected, click over a clip to place point 1, move the pointer, and click again to place point 2 (or snap onto an existing point to connect regions). Press **`Esc`** (or click the selected parameter pill again) to exit drawing mode.
- **Bending lines into S-curves:** Grab and drag any sloped automation segment **away from its dashed centerline** to shape a variable-tension **S-curve** (`1.0` to `12.0`); drag back toward the centerline to straighten it cleanly back to **Linear**. Single-clicking a line without dragging, dragging a flat segment, or **`Alt+Drag`** inserts an intermediate keyframe point.
- **Editing & deleting points:** Drag any keyframe dot to move it (`Alt` disables snap). Click a dot and press **`Del`/`Backspace`** (or right-click it) to delete it. Adjust FX sub-parameters (delay beats, resonance Q, reverb size, etc.) in the Inspector's parameter controls below the grid.
- **Range-clear:** Hold **`Shift+Drag`** diagonally across deck lanes to delete all automation inside the highlighted window (filtering to the selected parameter if one is active), or use **Clear `<FX>`** / **Clear All** in the Inspector for the selected song.
- **Riser sounds:** Draw the **Riser** curve up over a build (`0%` silent, `100%` the peak) and cut it at the drop; every sound rises with the curve, so a shorter ramp builds faster. Pick its **Sound** in Effect Controls:
  - **Noise**: white noise through a resonant filter that opens as it builds (the original riser).
  - **Snare**: a snare roll on the beat grid that speeds up from quarter notes to 8ths, 16ths and 32nds as the curve passes 25%, 50% and 75%, climbing in pitch.
  - **Synth**: a detuned supersaw that climbs in pitch while its filter opens.
  - **Siren**: a rising tone that wails faster and wider toward the peak.
  - **Shepard**: an endlessly rising Shepard tone that speeds up as it builds.
  - **Whoosh**: airy noise through a narrow sweeping band, swirling across the stereo field once every 4 beats.

  Effect Controls shows only the settings the chosen sound uses: **Start Note** (A2–A4; match it to the track's key) for the tonal sounds, **Rise** (how far they climb by the peak, up to 3 octaves) for Snare, Synth and Siren, and **Resonance Q** for the filtered ones. These are mix-wide (`riser_style`, `riser_pitch`, `riser_range`, `riser_res` in the script's `set { }` block). In the script you can also switch a deck's riser partway through a set with `set riser.style = 1 at 64b` (and `riser.pitch`, `riser.range`) inside a song; that setting then holds for that deck.
- **Effect containment:** Parameters stay neutral outside their connected segments—if you want a fade-out or filter sweep to stay down until the end of a clip, end your final keyframe at the clip's end.

### 6. Hardware-Accelerated Stem Splitting (HTDemucs)

BeatWeave integrates local 4-stem separation (**Vocals**, **Drums**, **Bass**, **Other**) using HTDemucs via Burn (`burn-wgpu`):

- Uses **Metal GPU** on macOS and **Vulkan GPU** on Linux when available, falling back automatically to **CPU SIMD**.
- On your first stem split, the open-source `htdemucs` model weights (~84 MB) download once into your local cache; separated stem FLACs are also content-cached per track so you never split the same song twice.
- **Ways to split & mix stems:**
  - Click the **Stems** split button on any track in the **Library**, or click **Split Stems** inside the **Clip Inspector**.
  - Once split, toggle per-clip stem **S** (Solo) / **M** (Mute) buttons or draw per-stem automation curves (`stem.vocals`, `stem.drums`, `stem.bass`, `stem.other`).
  - **One stem, others out:** when a song's only stem effect is on one stem (say a vocals curve), the other three are muted automatically over that effect's span. Their **M** buttons show dashed. Give a second stem an effect and those mutes are lifted, so you set each stem yourself. Deleting the lone effect lifts them too. The mutes are ordinary `0%` stem keyframes in the script, part of the same undo step, and **M** still unmutes any stem by hand.
  - Click **Extract → A–D** in the Clip Inspector to replace a clip with 4 aligned stem clips across Decks A–D, or expand a track's **Stems** drawer in the Library to drag individual stem files onto decks.

### 7. Playback, In–Out Markers & Exporting

- **Live preview playback:** Uses `cpal` (CoreAudio on macOS, ALSA/PipeWire on Linux) and hot-reloads timeline/FX edits seamlessly while playing. Enable **Click** in the top bar for a beat/bar metronome, or **Loop** (`L`) to loop playback across the full mix or active In–Out range.
- **Loop range (cycle):** drag across the top beat ruler to mark a range. Looping turns on, and
  playback repeats that range while you keep editing. Edits are heard on the next pass, and if an
  edit moves the range's timing (a tempo change), the loop follows. Drag the range's edges to
  resize it, or its top band to move it. Click the band to turn looping on or off (amber = on,
  grey = off), and double-click the ruler to clear it. A plain click on the ruler moves the
  playhead; dragging along the tempo strip below it scrubs. **`I`** and **`O`** set the range's
  ends at the playhead. The same range is the **In–Out Range** for exports.
- **Exporting (`Ctrl/Cmd+E`):** Opens the **Render & Export** popover:
  - Choose **24-bit FLAC** or **MP3**, **Full Mix** or **In–Out Range**, and toggle `.cue` sheet + `.json`/`.txt` tracklist generation.
  - Renders the mix to `exports/<bundle_name>/` beside your open setlist or script (or `~/Music/BeatWeave/exports/<bundle_name>/` for unsaved workspaces).
- **Portable Setlist Bundles (`.djmix.zip`):** Export/import from the **Setlist** view packages the `.set` file, library songs, saved transitions & variants, extra clip audio, beat-grid overrides, and optional separated stems for moving a set between machines.
- **Feedback & Diagnostic Logs:** Open the feedback/logs modal from the top bar to copy feedback, save a `.md` report or `.log` file, or click **Submit on GitHub…** to open a pre-filled GitHub issue.

![BeatWeave Feedback and Diagnostic Logs modal](docs/screenshots/feedback.png)

### 8. `.mix` DSL & CLI (`djmix`)

Every GUI action edits the underlying `.mix` text script atomically (and undoably) so you can mix visually, in code, or from the CLI:

```hcl
track silence "../songs/Silence.flac" {
  bpm = 138.00
  downbeat = 0.000s
}

timeline {
  play silence on deck B at bar 15.1 {
    cue_in = 0b
    duration = 168b

    set eq.low = 0% at 0b
    ramp fader from 0% at 0b to 100% at 32b curve s_curve(2.40)
    ramp eq.low from 0% at 39b to 100% at 40b curve linear
  }
}
```

Supported curves include `linear`, `s_curve`, `s_curve(<tension>)`, `exp`, `exp(<tension>)`, `log`, `log(<tension>)`, and `step`. Mix-wide tempo ramps, crossfader, bus sends, and reusable `template` blocks sit outside `play` blocks; see [the DSL design doc](docs/BACKEND_DESIGN.md#5-custom-dsl--bidirectional-sync-mix-dsl) for the full grammar.

CLI commands (`cargo run --release -p mix-cli -- <command>` or `djmix`):
- `check <script.mix>` — parse, analyze/load metadata, and report total tracks, placements, automations, and duration.
- `analyze <track.flac>` — run BPM, downbeat, key, and LUFS analysis on a single FLAC file.
- `render <script.mix> [--from SEC] [--to SEC] [-o OUT.flac] [--name NAME] [--cue OUT.cue] [--solo DECK] [--click-track]` — render offline 24-bit FLAC.
- `preview <script.mix> [--from SEC] [--to SEC] [--solo DECK] [--click-track]` — render and play a slice through the system audio output.
- `export-meta <script.mix> --audio-name <FILE.flac> [--cue ...] [--json ...] [--txt ...]` — generate `.cue`, JSON, or TXT tracklists.
- `set new | import | check | script | render | grid` — setlists: start one from audio files, import a `.mix` (`set import old.mix new.set`), list its songs and transitions, print the `.mix` it plays as, render it (`--joint N` renders one transition), or fix a song's BPM and downbeat for every setlist (`set grid song.flac --bpm 125`). `--data <dir>` uses another library data folder.

### 9. Keyboard & Mouse Shortcuts

| Action | Shortcut |
| :--- | :--- |
| Turn Tutorials On / Off | `?` |
| Play / Pause | `Space` |
| Stop Playback | `Shift+Space` |
| Skip to Start / End of Mix | `Home` / `End` |
| Previous / Next Song Boundary | `[` or `PageUp` / `]` or `PageDown` |
| Set In / Out Point at Playhead | `I` / `O` (or drag on the ruler) |
| Toggle Loop Playback | `L` |
| Toggle Playhead Follow | `F` |
| Zoom to Fit Mix | `Z` |
| Collapse / Expand Dock | `B` |
| Solo Deck 1–4 / Clear Solo | `1`–`4` / `0` |
| Setlist / Transition / Set view | `Ctrl/Cmd+1` / `Ctrl/Cmd+2` / `Ctrl/Cmd+3` |
| Export | `Ctrl/Cmd+E` |
| Undo / Redo | `Ctrl/Cmd+Z` / `Ctrl/Cmd+Shift+Z` (or `Ctrl/Cmd+Y`) |
| Select All Clips | `Ctrl/Cmd+A` (when no text field is focused) |
| Copy / Cut Selected Songs | `Ctrl/Cmd+C` / `Ctrl/Cmd+X` |
| Paste Songs at Playhead | `Ctrl/Cmd+V` (or right-click empty lane space → **Paste here**) |
| Delete Selected Keyframe or Clip(s) | `Del` or `Backspace` (or right-click a point of the selected effect) |
| Box-Select Songs | Drag from empty lane space with no effect selected (`Ctrl/Cmd+Drag` adds) |
| Song Menu: Split at Playhead / Combine Clips / Copy / Cut / Paste / Insert Song After… / Replace With… / Delete | Right-click a song |
| Insert Library Song After a Song | Drag it onto the song with `Ctrl/Cmd` held (or **Ripple** on) |
| Cancel Drag / Deselect Effect / Clear Selection | `Esc` |
| Unsnap Beat Grid (Clip or Keyframe Drag) | Hold `Alt` |
| Ripple Sync Following Songs During Clip Drag | Hold `Ctrl/Cmd` (or toggle **Ripple** in top bar) |
| Shape Line into S-Curve / Insert Point on Line | Drag sloped line / Click line (`Alt+Drag` to insert) |
| Range-Clear Automation | `Shift+Drag` across deck lanes |
| Zoom / Pan Timeline | `Wheel` over lanes / `Shift+Wheel` or Trackpad swipe |

## Working across machines

- `examples/`, `exports/` and `songs/` are local and git-ignored. Track paths in a `.mix` are
  resolved relative to the script, and the app writes them that way.
- Song locations do not have to match between machines: when a song is not at the script's
  path, the app finds it in your **Library** (by the `hash` fingerprint the app writes on each
  `track`, or else by file name). Import your music folders into the Library on each machine
  and the same `.mix` opens on both. Songs the Library does not have are named when the mix
  opens, and load as soon as you import their folder. `djmix check` reports them too.
- Track analysis (BPM, downbeat, key, loudness), `htdemucs` weights, and cached stems live in
  `~/.cache/beatweave/` on Linux (`$XDG_CACHE_HOME/beatweave`) and
  `~/Library/Caches/com.beatweave.studio` on macOS (migrating legacy `~/.cache/djmixscripter` or `com.djmixscripter.studio` if present); analysis is recomputed automatically when the analyzer version changes.
- Preview playback opens the output device at the rate it is already running at and resamples
  the mix to it, so it behaves the same under CoreAudio and ALSA/PipeWire.
