# Reddit Post Draft — Tester Callout

> **Suggested subreddits:** `r/DJs`, `r/Beatmatch`, `r/opensource`, `r/rust`  
> **Note:** Replace `[GitHub Repo / Releases Link]` with your actual URL before posting.

---

## Title Options

1. **I built BeatWeave — a free, open-source offline DJ set & transition studio (macOS & Linux) — looking for testers!**
2. **Looking for DJs to test BeatWeave: a free, open-source, timeline-based DJ mix & transition editor (with built-in stem separation)**
3. **[Open Source] BeatWeave: script & timeline-driven DJ set mixer with 24-bit FLAC/MP3 export — seeking beta testers**

---

## Post Body

Hey everyone,

I've been building **BeatWeave**, a free and open-source (**GPL-3.0**) desktop app + CLI for planning, editing, and rendering DJ mixes offline — and I'm looking for willing testers to try it out and tell me what works, what feels awkward, and what breaks.

### What is it?

Instead of recording a mix live in one take, BeatWeave lets you assemble a setlist and sculpt each transition on a **bars-and-beats timeline** with sample-accurate rendering:

- **Three-view workflow:**
  - **Setlist:** Order your tracks, pick or reuse saved transitions between pairs, or chain sets together.
  - **Transition:** Zoom into a single transition on Decks A & B (plus extra audio/clips on Decks C & D) and automate EQ, filters, FX, and tempo/beatgrids.
  - **Set:** Preview the entire rendered timeline end-to-end.
- **Built-in audio analysis:** Automatic BPM, beatgrid, musical key, and integrated LUFS loudness analysis.
- **Built-in HTDemucs stem separation:** Split tracks into vocals, drums, bass, and other (GPU-accelerated via Metal/Vulkan, with CPU fallback) for stem-level transitions.
- **Multi-format input & clean export:** Import FLAC, MP3, WAV, M4A/AAC, ALAC, OGG, AIFF, and more; export the finished mix as **24-bit FLAC** or **MP3** alongside a `.cue` sheet and tracklist.
- **Library & portable bundles:** Organize tracks with folders (auto-rescanned on launch) and crates, or export/import portable `.djmix.zip` bundles.
- **In-app Tutorials:** Hit the `?` button (or press `?`) to hover over any control for a quick explanation of what it does.

### Platforms & How to Try It

- **Supported OS:** macOS and Linux (built with Rust + Tauri + Svelte).
- **Repo / Downloads:** `[GitHub Repo / Releases Link]`
- Building from source requires Rust 1.94+, Node.js 22.18+, and CMake (full macOS & Linux setup steps are in the README).

### What I'm Looking For

Since this is actively being developed (`v2.1`), I'd love honest feedback from real DJs and producers:
1. **Workflow & UX:** Does the Setlist → Transition → Set flow make sense when building a mix? Where do you get stuck?
2. **Audio & Beatgrids:** How well do the BPM/downbeat detection, Rubber Band time-stretching, and transitions sound on your tracks?
3. **Stem Separation & Performance:** How does HTDemucs perform on your hardware, and are there any UI freezes or crashes?
4. **Bugs & Edge Cases:** Any import/export issues, weird file formats, or OS-specific quirks on macOS or Linux.

You can drop feedback right here in the comments, open an issue on GitHub, or use the built-in feedback modal in the app (**Submit on GitHub…** opens a pre-filled issue directly). Thanks to anyone willing to give it a spin!
