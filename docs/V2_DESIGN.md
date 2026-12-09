# BeatWeave v2 — Transitions, Setlists & Live Playback

> **Status:** Implemented through `v2.1` (`.set` setlists, `.chain` set chains, `.trans` transition store, transition editor, live playback with playhead-safe edits, multi-format audio input + FLAC/MP3 export, optional-songs `.djmix.zip` bundles, and tester diagnostics/feedback). The live queue, hold, and recording remain future work ([§12](#12-implementation-status)). Decisions made and still open are in [§11](#11-decisions-and-open-questions).
> **Scope:** The move from editing a whole set as one timeline to editing **transitions** between
> two songs, saving them to the **library**, arranging them in a **setlist**, and **playing the
> setlist live** while it is being rearranged.
> **Related:** [BACKEND_DESIGN.md](BACKEND_DESIGN.md) | [GUI_DESIGN.md](GUI_DESIGN.md) |
> [DESIGN_LANGUAGE.md](DESIGN_LANGUAGE.md)

---

## 1. Why v2

v1 treats a set as one `.mix` timeline. Every song sits at an absolute beat on a deck, and its
effects live in its `play` block. That makes a finished set precise, but it makes the set rigid:

- Inserting, removing or reordering songs means moving everything after them. This is what
  ripple moves, **Insert song after…** and deck reassignment work around.
- A good transition between two songs is locked inside the mix it was made in. Using it in
  another set means rebuilding it by hand.
- Playback is a preview of a fixed timeline. You cannot perform with it.

v2 makes the **transition** the unit of work, and the **setlist** an ordered list of songs joined
by transitions. Absolute positions are no longer stored. They follow from the order of the songs
and the transitions between them. Transitions are saved to the library, so a transition made
once can be dropped into any setlist. Playback becomes a **live session**: the setlist can be
rearranged while it plays, and the audio follows. The skill being exercised shifts from
mastering each transition to choosing the next song.

What v1 got right carries over unchanged: song-scoped effects timed on a beat grid, the DSP chain
and its quality bar, analysis and stems, library lookup by content fingerprint, and the
scripts-as-source-of-truth approach.

## 2. Concepts

| Term | Meaning |
| :--- | :--- |
| **Song** | A library entry, identified by its content fingerprint (`content_hash`), with its beat grid. |
| **Transition** | A saved, reusable passage from song **A** (outgoing) into song **B** (incoming): where it starts in A, where B comes in, how long the two overlap, the tempo change across it, and every effect, stem and sound effect in it. It is stored in the library and is not tied to any setlist. |
| **Setlist** | An ordered list of songs. It is the v2 equivalent of a `.mix` file. |
| **Joint** | The gap between two adjacent songs in a setlist. Each joint holds one of: a saved transition for exactly that pair, the **auto transition** (a generated default, see §4.4), or a **conflict** (see §3.4). |
| **Body** | The part of a song between its incoming and outgoing transitions. It plays on its own. |
| **Run** | Consecutive songs whose joints all hold saved transitions. A run is the unit that keeps its internal transitions when it is moved (§4.2). |
| **Lane** | A track inside a transition. `from` and `to` play songs A and B. **Aux** lanes play stems of A or B, samples, or generated sounds such as the riser. Lanes are the v2 replacement for extra decks. |
| **Live session** | Playing a setlist in real time while it remains editable (§5). |

## 3. The Transition

### 3.1 Anatomy and timing

A transition has its own time axis, `t`, measured in beats from the moment it starts:

```text
song A (from)  ──────────── body ───────────[ exit ··· overlap ··· ]
song B (to)                               [ entry ··· overlap ··· ]──────── body ────────
                                          t = 0                t = L
```

- **`exit`**: the beat on A's grid where the transition starts (`t = 0`).
- **`entry`**: the beat on B's grid that plays at `t = 0`. It can be negative, to start B before
  its first downbeat, just like v1's `cue_in`.
- **`length` (`L`)**: how many beats the songs overlap. Negative is a gap: A stops at `t = L`,
  before B comes in at `t = 0`. At `t`, A plays its beat `exit + t` and
  B plays its beat `entry + t`. Both are beatmatched to the playing tempo, as v1's
  `Beatmatched` placements are, so their beats advance together.
- **Effects** on every lane are timed on `t`, not on a song's grid or on set time. That makes
  the whole transition, effects included, independent of where it lands in a set. It also lets a
  transition be turned into a song-independent **template** later: drop `exit` and `entry` and
  keep the shapes (§10).
- **Effect settings** belong to the transition. v1's mix-wide `fx_defaults` (riser sound, echo
  time, resonance and so on) become per-transition values, falling back to library-wide
  defaults. This removes v1's limit of one riser sound per mix.
- **Containment** works as in v1. Outside its keyframes an effect is neutral. Nothing from a
  transition sounds before `t = 0` or after `t = L`, except tails from the echo, reverb and
  shimmer sends.

### 3.2 Tempo

Each song in a setlist has a **body tempo**. By default this is its own BPM; a setlist can
instead hold one master tempo, like v1's `Manual` mode. A transition stores its tempo change as
a **normalized curve** over `t`, where `0` means A's body tempo and `1` means B's: for example
"hold A, then an S-curve to B over the last 8 beats". Because the curve is normalized, a
transition still works if either song's body tempo differs in another setlist.

### 3.3 Lanes

- `from` and `to` are always present and play A and B.
- Aux lanes can play:
  - a stem of A or B, from the stem cache, aligned to that song's grid;
  - a sample file (a one-shot or a loop) placed at a `t`;
  - a generated source such as the riser.
- Lanes are logical. The engine assigns them to physical decks from a fixed pool when the
  transition plays (§6.4). The user never manages decks. This removes the v1 problem that
  inserting a song forced every later song to swap between decks A and B.

### 3.4 Validity in a setlist

A song's incoming transition must finish before its outgoing one starts. For a song **S** with
incoming transition `in` and outgoing transition `out`:

```text
in.entry + in.length  ≤  out.exit        (S's body has zero or more beats)
out.exit + out.length ≤  S's length      (S does not run out of audio mid-transition)
```

A transition that breaks either rule at a joint makes that joint a **conflict**. Conflicts are
shown, never repaired silently. The editor offers fixes:

- open either transition to adjust it;
- use the auto transition at that joint instead;
- pick another saved variant for the pair.

A conflict at a joint the live session is approaching falls back to the auto transition, so
playback never stops (§5.4).

### 3.5 Saved form and identity

- A transition names its songs by **content fingerprint**, so it is valid in any setlist and on
  any machine where the library can find the files. `TrackLocator` already does this lookup
  ([locate.rs](../crates/mix-engine/src/locate.rs)).
- A pair can have several saved transitions (**variants**). Each has an id, a name and a revision,
  and one variant per pair is the pair's default.
- **Setlists reference transitions; they do not copy them.** Editing a saved transition changes
  it in every setlist that uses it, which is what makes transitions library-wide. **Save as
  variant** forks a transition into a new variant of the same pair, leaving the original as it was.
- A transition also records the **beat grid** (BPM and first downbeat) of each song at save
  time. Its anchors are beats, so a changed grid would silently move them. When a song's grid in
  the library changes (an analysis-version bump or a manual fix), affected transitions are
  flagged and can be re-anchored through seconds. This matters in practice: the analyzer's raw
  grid is unreliable and octave errors are not yet handled.
- **Song grid overrides move into the library.** In v1, `bpm` and `downbeat` overrides live in
  each `.mix` file's `track` declaration. In v2 a song has one grid, stored in the library, used
  by every transition and setlist.

The file format (`<id>.trans`, one file per transition) reuses the v1 DSL's lexer and parser,
and its effect lines are written exactly as in a `.mix` song block. Every effect time is `t`,
beats from the start of the transition:

```text
transition "Nasty into Winny" {
  id = "tr_7f3a0c51d2e8"
  revision = 3
  default = true       # this pair's default variant
  exit = 256b          # A's beat at t = 0
  entry = -4b          # B's beat at t = 0
  length = 32b
  tempo_start = 24b    # the tempo moves from A's body tempo to B's between these t
  tempo_end = 32b
  tempo_curve = s_curve
}
fx {
  riser_style = 1      # effect settings for this transition (v1 `set { }` keys)
}
from "Kungs - Nasty.flac" {
  hash = "9f2c…"  bpm = 129.000  downbeat = 0.0130s
  ramp eq.low from 100% at 15b to 0% at 17b
  ramp fader from 100% at 24b to 0% at 32b curve s_curve
}
to "Fred again - Winny.flac" {
  hash = "41ab…"  bpm = 140.000  downbeat = 1.2920s
  ramp eq.low from 0% at 0b to 0% at 15b to 100% at 17b
}
stem to vocals {
  ramp fader from 0% at 24b to 100% at 32b
}
clip "Acapella.flac" {
  hash = "77d0…"  bpm = 128.000  downbeat = 0.2000s
  start = 8b  cue_in = 32b  duration = 16b    # t where it starts, its own beat there, its length
  pitch_mode = key_lock
  ramp fader from 0% at 8b to 100% at 12b
}
```

A **clip** is extra audio the transition plays on a deck of its own: another song or its stems
(stem effects such as `set stem.drums = 0%` work as in any song block), an acapella, a sample,
or a file rendered with Combine into file. A clip may start before `t = 0` or run past the
overlap. A library song is found by `hash`. Any other file is copied on save into
`<data dir>/transitions/media/<hash>.<ext>`, so the transition does not depend on where the file
was. The setlist compiler plays clips on decks C, D and on, a deck for each clip that overlaps
another (`compile::clip_decks`). Clip effects go in the clip's `play` block, on its own grid. A
clip whose audio is missing is left out with a warning. Making a transition longer or shorter
moves its clips with the stretch, but keeps each clip's length and its effects in place
relative to it. A transition's **reach** (`Transition::reach`) is its overlap or gap together
with its clips; its effects must lie inside it, so A can fade out over a clip that starts well
before `t = 0`.

## 4. The Setlist

### 4.1 What it stores

A setlist is a small file the user keeps wherever they like, as with `.mix` today. It holds:

- the ordered songs, by fingerprint;
- each song's body tempo, or the master tempo;
- for each joint, a transition id, `auto`, or nothing;
- the first song's start cue and the last song's end cue.

It stores no absolute positions. The **setlist compiler** derives them by walking the list: the
first song starts at 0, and each joint places the next song where the previous song reaches
`exit`. It then produces the existing `CompiledMix`, which the v1 renderer and DSP play
unchanged.

### 4.2 Moving transitions and runs

All setlist edits are list edits; nothing is "pushed back" by beats. Example: dragging the
transition **A→B** out of `… X, A, B, Y …` to the end of the set.

- **Default: move the pair.** A and B move together with their transition, giving
  `… X, Y, …, A, B`. The joint they left (`X→Y`) and the joint they join (`last→A`) are
  re-resolved (§4.3).
- **Move with neighbours.** A toggle, or a modifier key while dragging, extends the move to the
  whole **run** containing A→B: every song chained to it by saved transitions on either side.
  The run keeps all its transitions, so it lands with the same internal timing. This answers
  "former and subsequent transitions move with it".
- **Partial runs.** Selecting a range of songs moves exactly that range, keeping the transitions
  inside it.
- **Removing a song** keeps both of its transitions in the library and re-resolves the new joint
  between its neighbours.
- **Replacing a song** keeps its position. Its transitions no longer match the pair, so both
  joints are re-resolved.

### 4.3 Resolving a joint

When a joint gets a new pair of songs, it is filled in this order:

1. The pair's default variant.
2. Otherwise the **auto transition** (§4.4), marked as auto so it is easy to find and replace.

Every joint shows its state: saved, auto, or conflict. A joint holding a saved transition also
shows a **variant picker** listing every variant for its pair. Picking one changes which variant
that setlist uses at that joint; it does not change the pair's default.

### 4.4 The auto transition

The auto transition is a deterministic, generated default, so any order of songs is playable. A
reasonable first version:

- start 16 bars before A's last downbeat, or at A's end if A is shorter;
- bring B in on its first downbeat;
- overlap for 16 bars with an EQ bass swap halfway through and an S-curve tempo change.

Phrase detection would improve it later. It is a template applied to the pair, so it is simply a
transition that has not been saved yet. "Save as transition" turns it into a real one.

### 4.5 File format

A `.set` file lists the songs in order. `then` names the transition into the next song: a saved
one by id, or `auto`. With no `then`, the pair's default saved transition is used, else the auto
transition. Each song keeps a `uid` that survives every edit.

```text
setlist "Friday warm-up" {
  master_bpm = 126     # optional: every song plays at this tempo
  start = 0b           # optional: the first song's starting beat
}
fx {
  riser_style = 2      # optional: set-wide effect settings
}
song "Kungs - Nasty.flac" { uid = 1  hash = "9f2c…" }
then "tr_7f3a0c51d2e8"
song "Fred again - Winny.flac" { uid = 2  hash = "41ab…"  bpm = 128.000 }
then auto
song "salute - Run Away With You.flac" { uid = 3  hash = "c0de…" }
```

### 4.6 Offline rendering stays

A setlist still renders offline, to FLAC plus a cue sheet, through the same compiler. Exporting a
setlist as a v1 `.mix` file keeps the v1 editor available for detailed one-off work on a whole set.

## 5. Live Playback

### 5.1 Goal

While a setlist plays, the user can:

- drop saved transitions in from the library (**hot-loading**);
- reorder songs and runs, and add or remove songs;
- swap the variant at a joint.

Playback must follow every change that concerns music not yet played, with no audible glitch, and
must never stop because of an edit.

### 5.2 The horizon

At any moment the setlist splits into four zones:

| Zone | What it is | Editable while playing? |
| :--- | :--- | :--- |
| **Played** | Everything before the playhead. | Yes, but it is history and does not change the audio. |
| **Playing** | The transition or body under the playhead. | **No.** It is locked. |
| **Armed** | The next joint, once the playhead is within the **lock margin** of its `exit`. | **Only to switch variant** (§5.3a). Its songs are decoded and committed. |
| **Future** | Everything after that. | Yes, freely. |

- The lock margin is long enough to guarantee that the incoming song is decoded and the
  stretchers are primed. A starting point is the longer of 16 beats and 8 seconds; it should be
  measured, not assumed.
- The UI shows the zones directly: locked items look locked, the armed joint shows a countdown,
  and an edit dropped into a locked zone is refused with the reason given.

### 5.3 Following edits without glitches

The v1 player already accepts edits mid-playback, which is a good base. `MixPlaybackEngine`
re-reads a versioned `CompiledMix` at each block and keeps songs playing if their placement did
not change ([renderer.rs](../crates/mix-engine/src/renderer.rs), `next_block`). Four things stop
it from working in a live session:

1. **Absolute set time.** Placements are positioned in set beats from the start. Moving a song
   earlier in the set shifts everything after it, including what is playing. v2 anchors
   compilation at the playhead: the live compiler builds the Playing, Armed and Future zones
   starting from the current song's real start sample, so locked material keeps its exact sample
   positions however the list before or after it changes.
2. **Unstable placement ids.** The compiler numbers placements in script order
   ([compiler.rs](../crates/mix-dsl/src/compiler.rs)), so any earlier insertion renumbers every
   later placement, and the player drops them. Ids must be derived from stable keys: the
   setlist entry's uid plus the lane.
3. **Whole-tempo-map comparison.** If the new mix's tempo map differs anywhere, the player drops
   every playing song and restarts it. A future tempo change must not disturb the present. The
   comparison should cover only the locked span, which needs a tempo map that can be compared and
   spliced by range.
4. **Decoding on the audio thread.** When a song starts and is not cached, the player decodes the
   whole FLAC on its producer thread (`ensure_track_sources`). Only about 370 ms of audio is
   buffered (`RING_CAP`, [player.rs](../crates/mix-engine/src/player.rs)), so a decode there
   means a dropout. In v2, playback never decodes. A **prefetcher** decodes ahead in setlist
   order, not time order: the armed song, then the next one or two. A joint cannot arm until its
   incoming song is ready.

Memory has to be budgeted with this. `DecodedFlac` holds `f64` samples, about 210 MB for a
5-minute stereo song at 44.1 kHz, and the player caches up to 8 songs. A live session needs only
the playing, armed and next songs resident, and storing them as `f32` halves the cost.

### 5.3a Switching variants on the fly

Variants can be switched at any joint during a session, including the armed one. A variant
covers the same two songs, which are already decoded, so a switch changes only `exit`, `entry`,
`length`, the tempo curve, the effects and the aux lanes. An armed joint accepts a switch until
the transition starts (`t = 0`), provided that:

- the new variant's `exit` is still ahead of the playhead in song A; otherwise it would have to
  start in the past;
- its aux audio (stems and samples) is ready. Stems are already cached and samples are small,
  so the prefetcher loads the aux audio of every variant of the armed pair ahead of time.

If neither condition holds, the switch applies the next time that pair plays, and the UI says so.
Once a transition has started, it is in the Playing zone and switching waits too.

Editing a saved transition in the library during a session follows the same rule as any edit.
Future joints using it update at once; a playing transition keeps the version it started with.

### 5.4 When the next song is not ready

Something will eventually be late: a slow disk, a huge file, or a drop made inside the lock margin.

- A drop inside the margin applies to the **following** joint, and the UI says so.
- If an armed song is still not ready at its deadline, the current song **holds**: it loops its
  last whole phrase before `exit` until the song is ready, then the transition starts on the next
  phrase boundary. The same **hold** is available as a deliberate performance control:
  "extend this song by 8 or 16 bars".
- A joint in conflict, or with no transition, plays the auto transition.

### 5.5 Live controls

- **Queue view:** a now-playing card, the armed joint with a countdown, then the future songs
  with their joint states.
- **What can follow:** saved transitions out of the last queued song, ranked. This is the
  song-selection surface v2 is built around.
- **Joint actions:** hold or extend, and a variant picker on every upcoming joint, armed
  included (§5.3a). The armed joint's picker shows which variants can still start in time.
- **Record:** captures the output to FLAC, with a log of what played and when, so a live set can
  be saved as a setlist or exported as a v1 `.mix` for offline polishing.

## 6. Engine Changes

### 6.1 What is reused

- **As is:** the DSP graph and every effect (`mix-dsp`); analysis, the analysis cache, peaks and
  stems; `TrackLocator`; the library worker; the export path.
- **Extended:** the DSL parser and compiler, for transition files and the setlist compiler;
  `song_edit`, which becomes the transition editor's backend; `MixPlaybackEngine`, with the
  changes in §5.3.

### 6.2 New pieces

| Piece | Responsibility |
| :--- | :--- |
| `TransitionStore` | Reads and writes transition files in the library data directory and indexes them by `(from hash, to hash)`. Handles variants, revisions and grid-change flags. |
| `Setlist` model and `setlist_edit` | Ordered entries with stable uids, plus the edits in §4.2. Pure and unit-testable, like `song_edit`. |
| Setlist compiler | Turns a setlist and the store into a `CompiledMix`: offline from the start, or live from a playhead anchor. Applies validity rules and auto transitions, assigns lanes to decks and builds stable ids. |
| `LiveSession` | Owns the horizon, the prefetcher and the playback engine. Applies setlist edits by recompiling the unlocked zones and publishing them to the player's versioned `CompiledMix`. |
| Prefetcher | A background decoder working in setlist order, with a memory budget, reporting readiness for each joint. |

### 6.3 Where library data lives

The library index, folders/crates (`organization.json`), transitions, and song grid overrides all
live in the user data directory (migrated once from legacy cache paths):

- macOS: `~/Library/Application Support/BeatWeave`
- Linux: `~/.local/share/beatweave`

Analysis results, peaks and stems stay in the cache, since they can be regenerated. Portable
`.djmix.zip` setlist transfer bundles package the `.set`, referenced songs, transitions, extra
clips, grid overrides, and optional stems for moving sets across machines.

### 6.4 Deck pool

The audio graph is built with a fixed set of decks when playback starts. v2 fixes a pool, for
example two song decks plus four aux decks, and the setlist compiler assigns them:

- `from` and `to` alternate between the two song decks from joint to joint;
- aux lanes take any free aux deck for the transition's span.

Joints never overlap in time (§3.4), so aux decks are reused from one transition to the next.

## 7. GUI

- **Setlist view (home):** song cards in order, with a joint chip between each pair showing
  saved, auto or conflict. It supports the drags in §4.2 and dropping a library transition onto a
  joint. An overview strip shows the derived timeline.
- **Transition editor:** the v1 timeline canvas scoped to one transition. It shows `from`, `to`
  and the aux lanes over `t`, with some context of each body. Box select, the right-click menu,
  copy and paste, effect drawing and riser sounds all carry over. **Save** updates the transition
  everywhere it is used. **Save as variant** writes a new variant of the pair, and offers to switch
  the current joint to it.
- **Library:** songs and transitions. Selecting a song lists its saved transitions in and out.
- **Setlist view, joints:** each joint chip opens its variant picker.
- **Live view:** the queue and controls in §5.5, built for glancing at while performing, with
  large targets and clear lock states.

## 8. Moving from v1

- **Import to setlist:** a v1 `.mix` set is converted into a `.set` setlist by taking songs in
  order of start time. Each overlap between consecutive songs becomes a transition: `exit`,
  `entry` and `length` come from the overlap, and the effects inside it are rebased onto `t`.
- What has no v2 home is reported, not dropped silently:
  - effects in song bodies, which v2 does not support yet (§11);
  - three songs overlapping at once;
  - songs played from templates that were not unrolled.
- Track `bpm` and `downbeat` overrides from the `.mix` file become library grid overrides, after
  asking if they conflict with an existing override.

## 9. Milestones

1. **Formats:** settle §11 and freeze the transition and setlist formats.
2. **Model and store:** `TransitionStore`, the `Setlist` model and `setlist_edit`, all
   unit-tested, plus import of a v1 overlap as a transition.
3. **Setlist compiler, offline:** a setlist must render the same as an equivalent v1 `.mix`.
   Includes stable ids, the deck pool, the auto transition and conflict detection.
4. **Setlist and transition GUI:** the setlist view, the transition editor (reusing the v1
   canvas) and library transitions.
5. **Live engine:** the prefetcher (including aux audio for every variant of the armed pair),
   horizon locking, switching variants at the armed joint, compiling from a playhead anchor, and
   the locked-span tempo comparison.
6. **Live GUI:** the queue, what-can-follow, hold and extend, and recording.
7. **Afterwards:** transition templates, auto-transition phrase detection, MIDI controller mapping.

## 10. Verification

- **Live equals offline.** Script a live session with edits at set times: reorders, hot-loads,
  a variant switch at the armed joint just before it starts, and a late drop that triggers a hold. The recorded output must be sample-identical to an offline
  render of the setlist as it actually played. This one test covers anchoring, stable ids, tempo
  splicing and locking.
- **No decoding on the audio path.** Instrument the producer thread and fail if a block ever
  decodes or takes longer than its real-time budget.
- **Relocation.** A transition rendered at two different points in two setlists sounds identical
  across `t ∈ [0, L]`, apart from the tails of whatever came before.
- **Validity.** Unit tests for each conflict rule, and for the fixes offered.

## 11. Decisions and Open Questions

### Decided

1. **Transitions are shared.** Setlists reference library transitions by id, so editing a
   transition changes every setlist that uses it. **Save as variant** forks a new variant of the
   same pair. Variants can be picked per joint in the setlist and switched on the fly during a
   live session (§4.3, §5.3a). *Decided 2026-12-05.*
2. **Song bodies play straight through** in v2: no body effects, loops or per-setlist end cues.
   This may change. If body edits arrive, they belong to the setlist entry, not the library
   song, so the same song can be played differently in different sets. The live **hold** (§5.4)
   is a playback action, not a stored body edit. *Decided 2026-12-05.*

### Open

1. **Nudging live:** should a DJ be able to shift a joint's `exit` by whole phrases during a
   session ("go 16 bars earlier") without editing the saved transition? This would be a per-joint
   override in the setlist.
2. **Repeated songs:** may one song appear twice in a setlist? Stable uids support it; the
   question is whether it is wanted.
3. **Sharing setlists between machines:** setlists reference library transitions. Should a
   setlist export bundle the transitions it uses, so that it opens on a machine with a different
   library?
4. **Master tempo versus song tempo:** is per-song body tempo with normalized transition curves
   the right default, or should v2 start with one master tempo as most live DJ sets do?
5. **Hardware:** is MIDI controller support part of v2, or later?

## 12. Implementation Status

Built on the `v2` branch:

| Piece | Where | Notes |
| :--- | :--- | :--- |
| Transition model and `.trans` format | [transition.rs](../crates/mix-set/src/transition.rs) | Parse, write, self-checks (effects inside `[0, L]`, tempo order). |
| `TransitionStore` | [store.rs](../crates/mix-set/src/store.rs) | `<data dir>/transitions/<id>.trans`, written atomically. Variants, default per pair (the first saved becomes it; deleting it passes it on), revisions. Unreadable files are reported and skipped. |
| `Setlist` model and `.set` format | [setlist.rs](../crates/mix-set/src/setlist.rs) | Insert, remove, replace, move a range, move a transition with its two songs, find the run around a joint, pick a joint's variant. Any edit that gives a song a new neighbour resets that joint to "resolve". |
| Setlist compiler | [compile.rs](../crates/mix-set/src/compile.rs) | Produces a v1 `.mix` script, so the v1 compiler, renderer and DSP play it unchanged. Resolves each joint (picked, then default, then auto), falls back to auto with a warning when a saved transition does not fit, and warns when a transition was saved on a different beat grid. |
| Library lookup | [set_songs.rs](../crates/mix-engine/src/set_songs.rs) | Finds songs by fingerprint in the library index, then in the analysis cache (whose files are named by fingerprint). Reads the index without changing it. |
| Song grids | [grids.rs](../crates/mix-set/src/grids.rs) | Library beat-grid overrides in `<data dir>/song_grids.txt`, one per song by fingerprint, used by every setlist in place of the analyser's grid. |
| v1 import | [import.rs](../crates/mix-set/src/import.rs) | §8: songs by start time, split parts joined back, each overlap saved as a transition with its effects moved onto `t`, tempo ramps carried over, `.mix` grid overrides offered to the library. Whatever has no v2 home is listed. Importing the same mix twice reuses the transitions already saved. |
| Setlist screen | [SetlistView.svelte](../ui/src/components/SetlistView.svelte), [setlist.svelte.ts](../ui/src/stores/setlist.svelte.ts), [v2.rs](../crates/mix-tauri/src/v2.rs) | §7. Songs, shown by their album art ([art.rs](../crates/mix-engine/src/art.rs): the embedded front cover, else a cover image beside the file, cached as 128 px thumbnails), and joint chips (saved, auto, does not fit); drag to reorder, drag a transition to move it with its songs (Alt: its run); a variant picker per joint; make default, rename, delete; add, replace and remove songs from a library panel; undo and redo; tempo for the whole set; import a v1 mix. **Play set** plays it right there (live playback, below); **Timeline** opens the generated mix in the timeline. |
| Transition editor | [workspace.rs](../crates/mix-set/src/workspace.rs), [SetlistBar.svelte](../ui/src/components/SetlistBar.svelte) | The v1 timeline on a working two-song mix (the transition plus 8 bars of each song around it). The songs play on decks A and B. Whatever the user puts on decks C and D is read back as the transition's clips: `take_clips` removes them from the mix before the importer reads the songs, and fingerprints files with no `hash`. Combine into file is refused on decks A and B only. Effects sit in each song's block on its own grid, as v1 keeps them. **Save** reads it back through the importer: the overlap gives `exit`, `entry` and `length`, and effects outside it are reported. **Save as variant** forks it, and the joint picks the new variant. Saving an auto transition creates a saved one. **Length** (`resize_workspace`, `Transition::resized`) rebuilds the working mix with the transition made longer or shorter: effect times and the tempo change scale by the new length over the old, and `entry` stays. With the end moving, `exit` stays and A plays on. With the start moving, `exit` moves back by the change and the songs after B move with it. It is refused past either song's audio, before the transition into A ends, past a saved transition out of B, or when the working mix holds something the rebuild would drop. |
| Live playback | [live.rs](../crates/mix-set/src/live.rs), [prefetch.rs](../crates/mix-engine/src/prefetch.rs), [renderer.rs](../crates/mix-engine/src/renderer.rs), [v2.rs](../crates/mix-tauri/src/v2.rs) | §5, first cut. The set plays on the setlist screen (Space, or ▶ on a song to start there). Each edit made while it plays is checked against the playhead, compiled, and handed to the playing engine, which carries on into the new mix. The screen shows played, playing and next songs, a progress bar and a countdown to the next transition. |
| CLI | `djmix set …` | `new` builds a setlist from FLAC files. `import` converts a v1 `.mix`. `check` lists songs, joints and warnings. `script` prints the generated `.mix`. `render` exports the `.flac`, the generated `.mix` and a copy of the `.set`; `--joint N` renders one transition with a bar either side. `grid` sets or clears a song's grid. `--data <dir>` picks another library data folder. |

**Checked against v1.** Importing `examples/TechHouseSpotifyMix.mix` gives 55 songs and 54
transitions, and 53 of the transitions play as saved. The one that does not fit overlaps a
looped ending, and the import notes report that loop. After that first joint, every song lands
at the same place as in v1, apart from a constant shift, with the same cues and the same tempo
curve. Rendered across saved transitions, the loudness (RMS over 100 ms windows) matches v1
within 0.1–0.3 dB on average. Samples differ, because the key-lock stretcher places its frames
relative to where a render starts.

Interim choices, to revisit:

- **Decks.** Songs alternate between decks A and B, with a `deck_count` of 2. The deck pool in
  §6.4 is not built yet.
- **Stem lanes.** A stem lane's `fader` drives that stem's level on its song's own deck
  (`stem.vocals` and so on). Other parameters on a stem lane are skipped with a warning. Sample
  and generated-source lanes are not built.
- **Per-transition `fx`.** At every joint the compiler sets each effect setting that any
  transition uses, on both of that joint's decks: the transition's own value, else the set-wide
  value, else the default. `reverb_*` and other bus-wide settings belong in the setlist's `fx`.
- **Auto transition.** Up to 16 bars, ending on A's last whole bar and limited to half of B. B
  enters on its first downbeat, with an S-curve fader blend and a 2-beat bass swap halfway. The
  tempo moves over the whole transition. With less than a bar of room it cuts straight over, with
  a warning.
- **Grids.** A song plays on its library grid override, else on its analysed grid. Import offers
  a `.mix`'s overrides to the library, but never replaces a different existing override without
  `--replace-grids`. Grid changes do not yet flag the transitions saved on the old grid, beyond a
  warning when compiling.
- **Overshoot.** A transition may run up to a bar past either song's last beat, since that only
  plays silence. v1 mixes do this often, because a song's audio seldom ends on a whole beat.
- **Output settings.** `sample_rate`, `target_lufs` and `true_peak_ceiling` live in the setlist
  header.

A gap between two songs is kept as a negative `length`. A file made with Combine into file
(its path is `combined/combined_….flac`) is not a song: it becomes a clip of the transition it
plays in (or the nearest one), effects and all. `setlist_fold_renders` does the same for a
setlist that already lists such files as songs: it reads the setlist's own generated mix back
in, saves one transition for each pair of songs that had renders between them, and removes the
renders from the list.

Import limits, reported per mix: effects in song bodies (including an effect that starts in a
transition and runs on into the body), loops and jumps inside a song, three songs at once,
presets (`use preset`), and effects outside every song.
Per-track `lufs` overrides in a `.mix` are not carried over.

GUI limits for now:

- The transition editor shows stem lanes as the stem levels (`stem.vocals`) of each song's own
  deck, and saves them that way.
- Undo on the setlist screen covers setlist edits, not the library: saving or deleting a
  transition stays done.
- The setlist screen has no timeline overview of the derived set yet.

**Live playback, as built.** §5.3 listed four problems; they were solved more simply than planned:

1. **Absolute set time.** An edit is refused when it would move anything that has started or
   comes next (`check_live_edit`). So the song positions up to the playhead never change, and
   compiling from a playhead anchor is not needed. Zones, from the playhead: *started* is
   anything beginning within 2 beats, which covers the output buffer and the time an edit takes
   to arrive. Started songs keep their place, cue and tempo. *Armed* is any song starting within
   the lock margin (the longer of 16 beats and 8 s). It keeps its place and tempo, but the
   transition into it may still be switched, as long as it then still starts ahead of the
   2-beat guard (§5.3a). Everything later is free. A started transition cannot change. The
   setlist screen greys out the controls that would be refused, and the backend refuses them
   anyway with a message naming the song. That covers setlist edits, undo and redo, making a
   transition the pair default, and deleting one.
2. **Unstable placement ids.** When a new mix arrives, the engine keeps each playing placement
   whose audio is unchanged, matching by content (track, start, cue, gain, pitch and sync
   modes, beat grid) rather than by id, and files it under its new id. A placement's length may
   change, because a playing song ends wherever its transition out now says.
3. **Tempo-map comparison.** Playing songs are kept when the new tempo map gives the same beat
   and tempo at the playhead (`tempo_continues`). Later tempo changes are picked up as they
   come.
4. **Decoding on the audio thread.** A prefetcher thread decodes the tracks starting within the
   next 90 s, nearest first, with their stems. The engine takes a track from it when the track
   starts. If the prefetcher is still decoding that track, the engine waits for it instead of
   decoding it twice. It also serves the v1 timeline.

Tests: a playing song survives being renumbered, its next song being replaced, its own end
moving, and a later tempo change; a tempo change at the playhead re-seeks it. Prefetched
playback renders sample-identical to unprefetched. Setlist edits ahead of the playhead, compiled
to v1 mixes, leave every playing placement matchable. Through the commands, a playing setlist
refuses edits to its playing and next songs and publishes the others.

Built in `v2.1` on top of the above:

- **Set Chains (`.chain`):** Link multiple independent `.set` files in sequence (`chain_new`, `chain_edit`, `flatten_chain`), preserving each set's tempo and `.set` file on disk while editing set-to-set boundary transitions in the Transition Editor and playing/exporting the combined chain seamlessly.
- **Portable Bundles (`.djmix.zip`):** Export and import setlists with transitions, extra clip audio, beat-grid overrides, optional separated stems (`include_stems`), and optional song FLACs (`include_songs`, off by default when the destination machine already has the original song files).
- **Multi-format Input & FLAC/MP3 Export:** Library import supports WAV, FLAC, MP3, M4A/AAC/ALAC, OGG, AIFF, CAF, and MKA/WebM (with recursive subfolder creation & auto-expand); export supports **24-bit FLAC** or **320 kbps MP3** + `.cue` and tracklists.
- **Tester Diagnostics & Feedback (`DiagnosticsModal`):** Single rolling timestamped `.log` file (`djmixscripter.log`) capturing startup, errors/panics, and performance timings, plus a separate **Feedback** tab for dictated/typed feature requests, annoyances, and bug reports (copyable to clipboard or saved as standalone `.md`).

Not built yet:

- **Live GUI (milestone 6):** the queue view, what can follow, hold and extend, and recording.
- **Hold (§5.4).** If a song is not decoded when it starts, the producer still decodes it
  inline. With a 90 s lookahead and the lock margin, that only happens after seeking straight
  to a song.
- **Memory.** Samples are still `f64`, and the engine keeps up to 8 tracks.
- **Transition editing during a set.** **Edit** is disabled while the set plays, because the
  editor loads its working mix into the same engine.
- **Effect-only changes.** A switched transition's effects take over at once. Effects of a
  started transition stay as they were, because the lock refuses that change.
