# DjMixScripter v2 — Transitions, Setlists & Live Playback

> **Status:** Proposed design (not started). Decisions made and still open are in
> [§11](#11-decisions-and-open-questions).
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
- **`length` (`L`)**: how many beats the songs overlap. At `t`, A plays its beat `exit + t` and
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

A sketch of the file format, for illustration only. It reuses the v1 DSL's lexer, parser and
statement forms, so the compiler and `song_edit` keep working:

```text
transition "Nasty into Winny: bass swap" {
  id = "tr_7f3a…"  revision = 3
  from "Kungs - Nasty.flac"     hash = "9f2c…" { exit = 256b  bpm = 129.00 downbeat = 0.013s }
  to   "Fred again - Winny.flac" hash = "41ab…" { entry = -4b bpm = 140.00 downbeat = 1.292s }
  length = 32b
  tempo  = hold until 24b, s_curve to 1 at 32b
  fx { riser_style = 1  echo_time = 0.75b }

  lane from { ramp eq.low from 100% at 15b to 0% at 17b   ramp fader from 100% at 24b to 0% at 32b }
  lane to   { ramp eq.low from 0% at 15b to 100% at 17b   ramp riser.mix from 0% at 0b to 100% at 16b }
  lane to.stem[vocals] { set fader = 0% at 0b   ramp fader from 0% at 24b to 100% at 32b }
  lane sample "fx/downlifter.flac" at 30b
}
```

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

### 4.5 Offline rendering stays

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

The library index is currently under the cache directory
(`~/.cache/djmixscripter/library/index.json`). A cache can be cleared, and transitions are
authored work, so v2 stores transitions, song grid overrides and the library index in the user
data directory:

- macOS: `~/Library/Application Support/DjMixScripter`
- Linux: `~/.local/share/djmixscripter`

Analysis results, peaks and stems stay in the cache, since they can be regenerated.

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

- v1 `.mix` files keep opening in the v1 editor.
- **Import to setlist:** a v1 set is converted by taking songs in order of start time. Each
  overlap between consecutive songs becomes a transition: `exit`, `entry` and `length` come from
  the overlap, and the effects inside it are rebased onto `t`.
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
