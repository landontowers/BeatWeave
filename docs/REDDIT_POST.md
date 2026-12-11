# Reddit Post Draft — Tester Callout

> **Suggested subreddits:** `r/DJs`, `r/Beatmatch`, `r/opensource`, `r/rust`

---

## Title Options

1. **I built BeatWeave — a free, open-source offline DJ set & transition studio (macOS & Linux) — looking for testers!**
2. **Looking for DJs to test BeatWeave: a free, open-source, timeline-based DJ mix & transition editor (with built-in stem separation)**
3. **[Open Source] BeatWeave: script & timeline-driven DJ set mixer with 24-bit FLAC/MP3 export — seeking beta testers**

---

## Post Body

Hey y'all! I've been working on a little free and open-source (**GPL-3.0**) desktop app called **BeatWeave**, and I'm hoping some of you will find it useful.

At its core, BeatWeave is a DJ set **scripting** app. Before anyone grabs a pitchfork: it's NOT meant to replace DJing live. It fills the gap between a playlist and a live set: you build the mix one beat at a time, as slowly as you like, and get back a finished set.

### So, what is it?

Instead of recording a mix live in one take, you put together a setlist and shape each transition on a **bars-and-beats timeline**, then render the whole thing sample-accurately:

- **Four views:**
  - **Setlist:** Put your tracks in order, pick or reuse saved transitions between each pair, or chain sets together.
  - **Transition:** Zoom into one transition, with the two songs on Decks A and B (and extra audio on C and D), and automate EQ, filters, effects, tempo and beatgrids.
  - **Track:** Open one whole song, with the end of the song before it and the start of the song after it, and edit the song and both its transitions together. Effects, clips and key shifts on the song stay with it in that setlist.
  - **Set:** Play the whole set end to end.
- **Audio analysis built in:** BPM, beatgrid, musical key and loudness (LUFS), worked out for you.
- **Stem separation built in (HTDemucs):** Split any track into vocals, drums, bass and other, for transitions at the stem level. Runs on your GPU (Metal/Vulkan), or the CPU if it has to.
- **Most formats in, clean audio out:** Import FLAC, MP3, WAV, M4A/AAC, ALAC, OGG, AIFF and more. Export the finished mix, or just part of it down to a single song, as **24-bit FLAC** or **MP3**, with a `.cue` sheet and a tracklist.
- **Library and bundles:** Organise tracks in folders (rescanned on launch) and crates, and share a whole set as a portable `.djmix.zip` bundle.

### Who it's for

1. **You love the live sets on YouTube and SoundCloud, and wish your playlists flowed like one.** Drop your favourite songs into a setlist and BeatWeave beatmatches and blends them, with no gaps. Export one long FLAC or MP3 to listen to anywhere.
2. **You want to learn to DJ, without buying gear first.** Practise phrasing, EQ swaps and tempo changes for free, at your own pace, and hear exactly what each move does. Try it here, then buy a deck!
3. **You're a DJ and want to work out a mix idea without the clock running.** Stop, rewind and move a transition a beat at a time until it's right. Hear how it sounds before you take it back to the decks.
4. **You're a DJ and want a transition that's impossible to perform live.** Four decks, stem-level moves (one track's vocal over another's drums), and every effect timed to the beat. Render it and play it in your live set as a single track.
5. **You make edits of single tracks for your own sets.** Edit one song, with effects, extra clips and a key shift, and export just that song: a filtered intro, an outro without the vocals, a version in the key you need.
6. **You prep sets for gigs or a radio show.** Save the transitions you like between two songs, and every setlist that pairs them can reuse them. Rearrange the set and hear the result right away.
7. **You make mixes for an event: a party, a wedding, a workout class.** Set the order and tempo, shift keys so songs sit together, and export it with a tracklist and a CUE sheet.
8. **You post mixes online.** Export 24-bit FLAC or 320 kbps MP3, with a tracklist ready for the description and timestamps.
9. **You mix with a friend.** Send them a portable bundle with the setlist, transitions and clips (and, if you like, the songs and stems) and they can open it and keep going.
10. **You're on Linux, or just want something that works offline.** No account, no subscription, no streaming service: your own files, on your own machine.

### How to try it

- **Runs on:** macOS and Linux (built with Rust, Tauri and Svelte).
- **Download or source:** https://github.com/landontowers/BeatWeave
- **On a Mac:** the app isn't notarized by Apple yet, so the first time you open it macOS will block it. Go to **System Settings → Privacy & Security** and click **Open Anyway** (the README has a one-line Terminal alternative).
- **Building it yourself:** you'll need Rust 1.94+, Node.js 22.18+ and CMake. The README walks through it for macOS and Linux.
- **Not sure what something does?** Press **`?`** (or click the `?` button) to turn on tutorial mode, then hover over any control for a short explanation of what it does.

### What I'm looking for

I'm still actively working on BeatWeave. On my own setup it's running close to flawlessly: I've built and exported a 2+ hour set that plays back perfectly, with no performance issues or bugs I could spot. But I'm a developer by trade, and I know bugs turn up the more people use something. So it's time to open it up to testers!

I'd especially love to hear:

1. **How the workflow feels:** does going from setlist to transition to the full set make sense? Where did you get stuck?
2. **How it sounds on your music:** are the BPM and downbeats detected right, and do the time-stretching and transitions sound good?
3. **How it runs on your machine:** how fast is stem separation on your hardware, and did anything freeze or crash?
4. **Anything that broke:** files that wouldn't import or export, odd formats, or quirks on your version of macOS or Linux.

If you run into anything (a bug, a feature idea, something confusing), click **Feedback** in the bottom right of the app, write a line or two, and hit **Submit on GitHub…**. It opens a GitHub issue already filled in with your note, the app version and where you were in the app, so it only takes a moment (you'll need a GitHub account). Comments here are welcome too. Thanks to anyone willing to give it a spin!
