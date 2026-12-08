# Review 02: Correctness bugs in the Rust core

**Verdict.** The core is carefully built: the tempo maths is exact where it can be, and span edits are batched against one parse. The tests cover the cases they target. The real bugs sit at the seams. Template evaluation can crash the whole process. The tempo map accepts overlapping segments, which the GUI's own "add tempo point" produces. Saving from the transition editor silently loses data. Several text edits write times on the wrong grid or into the wrong token. Every finding below was reproduced with a throwaway program against the real crates (scratchpad `probe` crate), unless it is marked *likely*.

## Summary

| ID | Severity | Title | Location |
|----|----------|-------|----------|
| CORE-1 | high | Recursive or self-referencing templates overflow the stack and abort the process | `mix-dsl/src/compiler.rs:900-927, 991-1012, 1267-1277` |
| CORE-2 | high | Saving from the transition editor resets the tempo change (a cut becomes a full-length S-curve ramp) | `mix-set/src/workspace.rs:189-202`, `mix-set/src/import.rs:394-414` |
| CORE-3 | high | Overlapping tempo ramps build a corrupt tempo map (time jumps 7.6 s in 0.01 beat) | `mix-types/src/tempo.rs:61-88`, `mix-dsl/src/compiler.rs:546-591`, `mix-dsl/src/song_edit.rs:80-81` |
| CORE-4 | high | `djmix render` / `set render` truncate the input file to 0 bytes when the output path names the same file differently | `mix-cli/src/main.rs:266-270, 487-491` |
| CORE-5 | medium | Comments inside a multi-line effect corrupt the saved `.trans` (unreadable on next load) | `mix-set/src/text.rs:110, 125-127, 334` |
| CORE-6 | medium | `connect_keyframes` across two songs' blocks copies times onto the wrong grid | `mix-dsl/src/song_edit.rs:328-345, 375-397` |
| CORE-7 | medium | `set_track_bpm` on a track without `{ }` makes the script unparseable or writes into the path string | `mix-dsl/src/song_edit.rs:606-611`, `mix-dsl/src/parser.rs:124-128` |
| CORE-8 | medium | Units are ignored: `cue_in = 30s` is 30 beats, `at +10s` is 10 beats | `mix-dsl/src/compiler.rs:1231, 1241-1250, 1262-1266` |
| CORE-9 | medium | Template arguments are evaluated in the callee's scope (dynamic scoping) | `mix-dsl/src/compiler.rs:991-1012, 1267-1270` |
| CORE-10 | medium | Unroll template substitutes argument text without parentheses and changes the result | `mix-dsl/src/patcher.rs:198-209, 242-272` |
| CORE-11 | medium | Effect time helpers treat `+Nb` inside an `at` block as lane time: shifting moves it by the wrong amount | `mix-set/src/text.rs:255-302, 313-324` |
| CORE-12 | medium | A transition's `fx` setting equal to the setlist's is dropped on save | `mix-set/src/workspace.rs:536-541` |
| CORE-13 | medium | No validation of `sample_rate`, `initial_bpm` or track `bpm` (0 is accepted) | `mix-dsl/src/compiler.rs:72-83, 266-272` |
| CORE-14 | low | Stem lanes don't survive the editor round trip (they become `stem.*` effects) | `mix-set/src/workspace.rs:160-170`, `mix-set/src/import.rs` |
| CORE-15 | low | Compile errors point at bytes 0..0, and a backwards tempo ramp reports an unrelated cause | `mix-dsl/src/compiler.rs:324-328, 1357-1405` |
| CORE-16 | low | `bar X.Y` accepts beats past the bar and silently rounds extra digits | `mix-dsl/src/parser.rs:517-520, 686-690` |

---

## CORE-1: Recursive or self-referencing templates overflow the stack and abort the process

- **Severity**: high
- **Location**: `crates/mix-dsl/src/compiler.rs:900-927` (ApplyTemplate), `533-538` (`collect_tempo_ramps`), `991-1012` (`bind_template_args`), `1267-1277` (`Expr::Ident` lookup)
- **What's wrong**: Template expansion has no depth limit and no cycle check. An argument is stored as an unevaluated `Expr` (`vars.insert(arg.name, arg.value.node.clone())`), and `eval_raw_expr` resolves an `Ident` by recursing into whatever it is bound to:
  ```rust
  Expr::Ident(name) => if let Some(bound) = vars.get(name) { eval_raw_expr(bound, span, vars) } ...
  ```
  So `x = x` recurses forever, and so does a template that applies itself. Stack overflow is not a panic. It aborts the process, so the Tauri app dies, since it recompiles on every edit.
- **Failing scenario** (both confirmed: `thread 'main' has overflowed its stack ... aborting`):
  - `template t(x) { apply t(x = 1) }  timeline { apply t(x = 1) }`
  - `template t(bars) { ramp deck[A].fader from 0% at +0b to 100% at +bars*1b }  timeline { apply t(bars = bars) }`. Naming the argument after the parameter is the natural way to write a call.
- **Fix**:
  1. Evaluate each argument in the *caller's* scope when binding (see CORE-9), and store `Expr::Number(value, Unit::None)`. A bare identifier that names a deck or curve (`to_deck = B`, `curve = s_curve`) stays an `Ident` only when it is not itself bound. That removes the self-reference loop.
  2. Track an expansion stack (`Vec<String>` of template names, or a depth counter capped at about 32) in `EvalContext`. Return `compile_error(stmt.span, "template 't' applies itself")` from both `compile_stmt` and `collect_tempo_ramps`.
  3. Tests: both scripts above must return `Err(DslError::Compile{..})`. Add a mutual-recursion case (`a` applies `b`, `b` applies `a`).
- **Effort**: S
- **Confidence**: confirmed

## CORE-2: Saving from the transition editor resets the tempo change

- **Severity**: high
- **Location**: `crates/mix-set/src/workspace.rs:189-202` (written only when the BPMs differ), `crates/mix-set/src/import.rs:394-414` (`tempo_change` default), `workspace.rs:525-535` (nothing restored from `original`)
- **What's wrong**: The working `.mix` stores the transition's `TempoChange` only as a tempo ramp. The ramp is omitted when A and B play at the same tempo in this setlist. A cut is written as `set tempo = X at …`, which compiles to constant segments only. On read-back, `tempo_change` searches the tempo map for *ramping* segments, finds none, and falls back to `(0.0, length, SCurve)`. `read_workspace` restores id, name, revision and default from `original`, but not the tempo.
- **Failing scenario** (confirmed with `transition_workspace` → `read_workspace`):
  - Transition with `tempo_start = 12b, tempo_end = 16b, tempo_curve = linear`, opened in a setlist with `master_bpm = 126`. Saving with any edit stores `TempoChange { start: 0, end: 16, curve: SCurve }`. Used later in a setlist where A and B differ, the tempo now drifts across the whole overlap instead of the last bar.
  - A cut (`tempo_start = tempo_end = 8b`), with A at 120 BPM and B at 128 BPM, comes back as `{ start: 0, end: 16, SCurve }`: the hard tempo step turns into a 16-beat ramp.
  - The existing round-trip test (`workspace.rs` `round_trip`) only passes because its sample uses the default tempo change and equal BPMs.
- **Fix**: Keep the tempo change in the working file even when it is inaudible. Two options:
  - Write it as a comment-free marker the importer reads: for example, always emit `ramp tempo from A at … to B at …`, using a ±0.001 BPM nudge if needed. Write a cut as a ramp of 0.01 beat, and have `tempo_change` treat a step between consecutive segments as a cut.
  - Simpler: in `read_workspace`, when the tempo map in the overlap has no ramp *and* the file's BPMs are equal, carry `original.tempo` over (scaled if the length changed).

  Tests: round-trip a transition with a non-default `TempoChange` through `transition_workspace` → `read_workspace`, (a) with equal BPMs and (b) as a cut with different BPMs, and assert `tempo` is unchanged.
- **Effort**: M
- **Confidence**: confirmed

## CORE-3: Overlapping tempo ramps build a corrupt tempo map

- **Severity**: high
- **Location**: `crates/mix-types/src/tempo.rs:61-88` (validation), `crates/mix-dsl/src/compiler.rs:546-591` (`build_tempo_map`), `crates/mix-dsl/src/song_edit.rs:80-81` (GUI "add tempo point")
- **What's wrong**: `TempoMap::from_segments` sorts segments by start and validates BPM and `end > start` per segment. It never checks that segment *i* ends where segment *i+1* starts. `build_tempo_map` only fills gaps (`if b0 > cursor_beat`). A ramp that starts inside the previous one is pushed as is, and `cursor_beat` moves *backwards*. The LUT is then not sorted by beat, so `partition_point` (`tempo.rs:203-206, 232-235`) is applied to an unpartitioned slice. Gaps are just as bad when `from_segments` is called directly: in a probe, beat 15.9 mapped to 7.95 s and beat 16 to 4.0 s.
- **Failing scenario** (confirmed): `ramp tempo from 120 at 0b to 128 at 32b` plus `set tempo = 124 at 16b`. The second line is exactly what `add_effect_keyframe(.., path = "tempo", ..)` appends when the user adds a tempo point inside an existing ramp. Result:
  ```
  beat 15.99 -> 7.8647s
  beat 16    -> 15.4892s     (7.6 s jump in 0.01 beat)
  beat 32    -> 23.2312s     (constant 124 BPM from 16 on; the ramp's 16..32 is double-counted)
  ```
  Every keyframe, placement and marker after beat 16 lands at the wrong sample.
- **Fix**:
  1. In `from_segments`, after sorting, reject `seg[i].end_beat != Some(seg[i+1].start_beat)` within 1e-9, as `MixError::InvalidTempoMap("tempo changes at beats X and Y overlap")`. Optionally require `segments[0].start_beat <= 0`.
  2. In `build_tempo_map`, resolve overlaps deliberately: either error with the statements' spans, or let a later `set tempo` split the ramp. Writing ramps as `(b0, b1, v0, v1, kind, span)` lets the error point at the statement.
  3. `add_effect_keyframe` for `tempo` should refuse, or split the ramp, when the beat falls inside an existing tempo ramp.
  4. Tests: `from_segments` with an overlap and with a gap must be `Err`. Compiling the script above must error, or produce a monotonic `beat_to_seconds` (assert monotonic over 0..64 in steps of 0.01).
- **Effort**: M
- **Confidence**: confirmed

## CORE-4: CLI render truncates the input file when the output path names the same file differently

- **Severity**: high (data loss, CLI only)
- **Location**: `crates/mix-cli/src/main.rs:266-270` (`.mix`), `487-491` (`.set`)
- **What's wrong**: The guard compares paths lexically (`if script != copied_mix`), and `std::fs::copy(a, b)` where `a` and `b` are the same file opens `b` with `O_TRUNC` first. It returns `Ok(0)` and leaves the file empty. `Path` equality does not normalise a leading `./`, absolute versus relative paths, or symlinks.
- **Failing scenario** (confirmed in a probe: `paths equal: false`, `copy: Ok(0); size after = 0`):
  - `cd exports/myset && djmix render myset.mix -o myset.flac` gives `copied_mix = ./myset.mix` and `script = myset.mix`, so `myset.mix` is emptied. The render itself succeeds, because the script was already loaded.
  - `djmix render ./exports/myset/myset.mix`, which re-renders an exported bundle, is truncated the same way.
  - `djmix set render friday.set -o friday.flac` truncates `friday.set`.
- **Fix**: Compare canonical paths (`std::fs::canonicalize` on both, when the destination exists), or check `same_file` by `(dev, ino)` from `std::os::unix::fs::MetadataExt`. Skip the copy when they match. Better still, copy via a temporary file and rename it over the destination (`write_atomic` already exists in `mix-analysis`). Test: copying to `./x` from `x` leaves the file intact.
- **Effort**: S
- **Confidence**: confirmed

## CORE-5: Comments inside a multi-line effect corrupt the saved `.trans`

- **Severity**: medium
- **Location**: `crates/mix-set/src/text.rs:125-127` (`one_line`), used at `text.rs:110` (`props_and_effects`) and `text.rs:334` (`play_effects`, the editor's read-back path through `import`)
- **What's wrong**: An effect statement's source span is flattened with `split_whitespace().join(" ")`. A `#` comment inside the span then swallows the rest of the statement once it is on one line.
- **Failing scenario** (confirmed): a lane, or a song block in the working `.mix`, containing
  ```
  ramp fader # fade A out
    from 100% at 8b to 0% at 16b
  ```
  is read as `"ramp fader # fade A out from 100% at 8b to 0% at 16b"`. `to_text()` writes it. Parsing that file fails (`line 19: expected keyword 'from', got RBrace`). `TransitionStore::open` then lists the file under `problems` and skips it, so the transition disappears from the library on the next launch.
- **Fix**: Re-emit the statement from tokens instead of raw text. `tokenize` drops comments, so join token texts (`src[t.span]`) with single spaces, keeping string literals intact. Alternatively, strip `#…\n` comments outside string literals before collapsing. Test: parse a transition whose lane holds the two-line ramp above, then `to_text`, then parse; assert equality and that the effect has no `#`.
- **Effort**: S
- **Confidence**: confirmed

## CORE-6: `connect_keyframes` across two songs' blocks copies times onto the wrong grid

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/song_edit.rs:328-345` (the only cross-scope guard), `375-397` (moves the other statement's `value at time` text)
- **What's wrong**: Inside a `play` block, `Nb` and `bar X.Y` count from *that song's* zero (`set_start - cue_in`). When the two keyframes sit in different parents, the guard only rejects `RelativeBeats`. It then copies the right statement's raw `"{value} at {time}"` text into the left statement. That reinterprets the time on the left song's grid, or on the mix grid when one side is at timeline level.
- **Failing scenario** (confirmed): song `a` on deck A at 0b (cue 0) has `point eq.low = 0% at 60b`. Song `b` on deck A at 64b (cue 32) has `point eq.low = 100% at 36b`, which is mix beat 68. Connecting the two points writes `ramp eq.low from 0% at 60b to 100% at 36b` into `a`'s block. The second point is now at mix beat **36**, before the first, so the ramp runs backwards in time.
- **Fix**: Refuse when the two statements have different owning `play` ancestors (`index.in_song` plus the parent chain), or when exactly one of them is in a song. Alternatively, rewrite the moved time with `fmt_signed_beats(mix_beat - zero_beat(left_song))` from the compiled keyframe beat, as `adoptable_deck_effects` already does. `set_segment_curve` (`song_edit.rs:279`) has a stricter same-parent check and is fine. Test: the scenario above must return `Err`, or yield keyframes at mix beats 60 and 68.
- **Effort**: S
- **Confidence**: confirmed

## CORE-7: `set_track_bpm` on a track without `{ }` corrupts the script

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/song_edit.rs:606-611`, `crates/mix-dsl/src/parser.rs:124-128`
- **What's wrong**: For a track with no `bpm` property, the edit inserts `"  bpm = …\n"` at `item.span.end - 1`, which assumes the declaration ends with `}`. A brace-less `track a "a.flac"` is valid DSL. Its span end is *the start of the next token* (`(Vec::new(), self.peek().span.start)`), so `end - 1` is whitespace before the next item, or the last byte of the file.
- **Failing scenario** (confirmed):
  - `track a "a.flac"\ntimeline {…}` becomes `track a "a.flac"  bpm = 128.00\n…`, which gives `unexpected top-level item 'bpm'`. The GUI's BPM edit leaves an unparseable script.
  - With the brace-less track as the last item, the text is inserted *inside the string literal*: `track a "a.flac  bpm = 128.00\n"`. This parses, but the track's path is now wrong and its BPM was never set.
- **Fix**: Insert ` { bpm = X }` after the path token when the declaration has no block. Keep the block span in `TrackDecl` (as `PlayStmt::block` does), and make the parser end the span at the path token, not the next token. Test: `set_track_bpm` on a brace-less track, both mid-file and at EOF, must re-parse with `bpm = 128` and an unchanged path.
- **Effort**: S
- **Confidence**: confirmed

## CORE-8: Units are ignored, so seconds silently become beats

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/compiler.rs:1241-1250` (`eval_expr_as_beats`, `eval_seconds`), `1231` (`RelativeBeats`), `1262-1266` (`eval_raw_expr` drops every unit except `%` and kHz)
- **What's wrong**: `TimeExpr::Seconds` is only produced for a *top-level* absolute time. Every other place evaluates the number and discards its unit.
- **Failing scenario** (confirmed):
  - `play a … { cue_in = 30s  duration = 1:30 }` gives cue 30 **beats** and duration 90 **beats**.
  - `at 64b { set deck[A].fader = 0% at +10s }` gives beat 74.
  - `downbeat = 400` (no unit) is 400 s, and `downbeat = 1b` is 1 s.
  - `set deck[A].fader = -6dB` stores −6 as a 0..1 fader level.
- **Fix**: Make `eval_number` return `(f64, Unit)`, or add `eval_beats(expr, ctx, tempo_map)` and `eval_seconds(expr)`. Each rejects incompatible units with a spanned error ("`cue_in` is in beats: write `32b`"), or converts seconds to beats through the tempo map where that is meaningful (`at +10s`). In a binary expression, require compatible units. Tests: each line above must either error or convert correctly.
- **Effort**: M
- **Confidence**: confirmed

## CORE-9: Template arguments are evaluated in the callee's scope

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/compiler.rs:991-1012` (`bind_template_args`), `1267-1270`
- **What's wrong**: The new scope is built as parent vars, then the callee's parameter defaults, then the raw argument expressions. The argument expressions are evaluated lazily, so identifiers in them resolve against the *callee's* bindings, including its defaults.
- **Failing scenario** (confirmed):
  ```
  template inner(len, bars = 4) { ramp deck[A].fader from 0% at +0b to 100% at +len*1b }
  template outer(bars) { apply inner(len = bars * 2) }
  timeline { apply outer(bars = 8) }
  ```
  The ramp ends at beat **8** (inner's default `bars = 4`), not 16.
- **Fix**: In `bind_template_args`, evaluate each argument with `parent_ctx.vars` to a number (or keep it as an `Ident` when it is a bare deck or curve name not bound in the parent), and only then insert it. Defaults are evaluated in the template's own scope after the arguments are bound. This also fixes the self-reference loop in CORE-1. Test: the script above must end at beat 16.
- **Effort**: S
- **Confidence**: confirmed

## CORE-10: Unroll template substitutes argument text without parentheses

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/patcher.rs:198-209` (subs are raw source text), `242-272` (`substitute_identifiers`)
- **What's wrong**: Unrolling pastes each argument's source text in place of the identifier. Operator precedence then changes the meaning. The substitution also replaces any matching word, including unit suffixes: a parameter named `b` or `s` rewrites the `b` in `0.5b`.
- **Failing scenario** (confirmed): `apply t(bars = 4 + 4)` with body `… to 100% at +bars*2b` compiles to beat 16. After *Unroll* it reads `at +4 + 4*2b`, which is beat **12**.
- **Fix**: Wrap every substituted value that is not a single token in parentheses (`(4 + 4)`), or substitute the evaluated number formatted with `fmt_signed_beats` or plain `{}`. Skip identifiers that directly follow a number token, since they are units. Test: unroll the call above, recompile, and assert the same keyframe beats as before the unroll.
- **Effort**: S
- **Confidence**: confirmed

## CORE-11: `+Nb` inside an `at` block in a lane is treated as lane time

- **Severity**: medium
- **Location**: `crates/mix-set/src/text.rs:255-302` (`collect_times`), `313-324` (`map_effect_times`); used by `effect_range`, `shift_effect`, `Transition::problems`, `resized`, `compile.rs:268, 576` and `workspace.rs:169`
- **What's wrong**: The module doc says "+Nb/-Nb count from the lane's zero". That is true at the top of a song block, but inside an `at X { … }` block a relative time counts from `X` (compiler.rs `At` sets `anchor_beat`). `collect_times` recurses into `At` bodies and shifts both the anchor *and* the relative body times. The relative span also excludes the leading `+` (`parse_unary` returns the inner number's span), so the rewrite produces `+68b`, still relative, now to the shifted anchor.
- **Failing scenario** (confirmed): a `from` lane with `at 4b { set fader = 0% at +4b }` (t = 8). `problems()` reports nothing. The editor's working file contains `at 68b { set fader = 0% at +68b }`, and the point plays at **t = 72**. `effect_range` reports `(4, 4)`, so the reach check would also miss an `at 12b { … at +8b }` at t = 20, outside a 16-beat transition.
- **Fix**: Inside an `At` body, collect only the block's own time and leave relative body times untouched, because they move with the anchor. Make `effect_range` add the anchor to the body's relative times. Or reject `at` blocks in lanes with a clear message, since nothing in v2 writes them. Test: shift `at 4b { set fader = 0% at +4b }` by 64 and assert the compiled point is at 72 on the lane grid; assert `effect_range` returns `(8, 8)`.
- **Effort**: S
- **Confidence**: confirmed

## CORE-12: A transition's `fx` setting equal to the setlist's is dropped on save

- **Severity**: medium
- **Location**: `crates/mix-set/src/workspace.rs:536-541`
- **What's wrong**: After the editor round trip, the transition keeps only the `fx` entries that *differ from the current setlist's* (by text). A transition that set `riser_style = 1`, opened in a setlist whose `fx` also has `riser_style = 1`, is saved without it.
- **Failing scenario** (confirmed): `fx before: [("riser_style","1")] after: []`. The same transition in another setlist (with no `riser_style`, or with `2`) now plays riser style 0 or 2. The comparison is also textual, so `1` and `1.0` count as different.
- **Fix**: Keep a key if `original.fx` had it, or if its value differs from the setlist's. Drop it only when the user removed it, or when it was inherited and unchanged. Compare numerically when both sides parse as numbers. Test: the scenario above keeps `riser_style = 1`.
- **Effort**: S
- **Confidence**: confirmed

## CORE-13: No validation of `sample_rate`, `initial_bpm` or track `bpm`

- **Severity**: medium
- **Location**: `crates/mix-dsl/src/compiler.rs:72-83` (`set` block), `266-272` (track `bpm`); also `mix-set/src/grids.rs:50` (grid override `bpm`)
- **What's wrong**: `sample_rate = eval_number(..)? as u32` accepts 0, and negative values saturate to 0. `initial_bpm = 0` is only caught later, and then without a span (CORE-15). A track `bpm = 0` or negative is stored as is.
- **Failing scenario** (confirmed): `set { sample_rate = 0 }`, `track a "a.flac" { bpm = 0 }` compiles. Every keyframe resolves to sample 0 (`beat_to_sample` multiplies by 0) and `sample_to_beat` divides by 0. The engine then divides by these values (engine lane: renderer converts with `sample_rate` and the grid's BPM).
- **Fix**: Validate at compile time with spanned errors: `sample_rate` an integer in 8 000..=384 000, `initial_bpm` and track `bpm` finite and in 20..=400 (or `> 0`), `target_lufs` and `true_peak_ceiling` finite. Apply the same bounds in `GridOverrides::open`. Tests: each bad value yields a `Compile` error whose span is the value.
- **Effort**: S
- **Confidence**: confirmed

## CORE-14: Stem lanes don't survive the editor round trip

- **Severity**: low
- **Location**: `crates/mix-set/src/workspace.rs:160-170` (lanes written as `set stem.vocals …`), `crates/mix-set/src/import.rs` (never produces `Lane`s)
- **What's wrong**: The working file turns each `stem to vocals { set fader … }` lane into `set stem.vocals …` inside B's block. On read-back these become ordinary `to_effects`, and `stems` is empty. The sound is the same, but the saved file no longer has the lane. Anything that lists or edits lanes per stem (the UI's stem rows, `lane_effect`'s "only `fader`" rule) loses them after the first save. The existing round-trip test calls `saved.stems.clear()` before the round trip, which hides this.
- **Failing scenario** (confirmed): `stems before: 1 after: 0`; `to_effects after: [..., "set stem.vocals = 0% at 0b"]`.
- **Fix**: In `read_workspace` (or the importer), move effects whose target is `stem.<kind>` (and the `vocals`/`drums`/… aliases) out of `from_effects`/`to_effects` into a `Lane { side, stem }`, rewriting the target back to `fader`. Test: round-trip `sample()` without clearing stems and assert `same_as`.
- **Effort**: S
- **Confidence**: confirmed

## CORE-15: Compile errors point at bytes 0..0, and a backwards tempo ramp reports an unrelated cause

- **Severity**: low
- **Location**: `crates/mix-dsl/src/compiler.rs:324-328` (tempo map errors), `1357-1405` (`parse_curve_type`, every error at `0..0`)
- **What's wrong**: The GUI and `SetError::from_dsl` map these errors to line 1. The tempo-map errors also expose internal segment indices. A ramp whose end comes before its start is not detected directly: `build_tempo_map` emits segments that `from_segments` re-sorts, so the user sees a different error.
- **Failing scenario** (confirmed):
  - `… curve bogus` on line 5 reports `compile error at bytes 0..0: unknown curve type 'bogus'`.
  - `ramp tempo from 120 at 16b to 124 at 8b` reports `compile error at bytes 0..0: invalid tempo map: only the final tempo segment may be open-ended`.
- **Fix**: Pass the curve's `Spanned<String>` span into `parse_curve_type`. In `collect_tempo_ramps`, reject `b1 <= b0` and non-positive BPM with the leg's span ("this tempo ramp ends before it starts"), before `build_tempo_map` runs. Keep the spans in the ramp tuples so overlaps (CORE-3) can be reported precisely. Tests: assert the error span covers the offending token.
- **Effort**: S
- **Confidence**: confirmed

## CORE-16: `bar X.Y` accepts beats past the bar and rounds extra digits

- **Severity**: low
- **Location**: `crates/mix-dsl/src/parser.rs:517-520` and `686-690` (duplicated logic)
- **What's wrong**: The beat is `round((n - trunc(n)) * 10)`. `bar 2.12` silently becomes bar 2 beat 1, and `bar 3.5`/`bar 3.9` (beat 5 or 9 in 4/4) silently become positions in later bars. Nothing is rejected. Because the bar number is parsed as an `f64`, `bar 2.10` cannot be told apart from `bar 2.1`.
- **Failing scenario** (confirmed): `set deck[A].fader = 0% at bar 2.12` compiles to beat 4.
- **Fix**: Read the raw token text (`src[tok.span]`) and split it on `.`. Require an integer bar ≥ 1 and an integer beat in 1..=4 (beats per bar), and error with the token's span otherwise. Share one helper between `parse_time_expr` and `parse_primary`. Tests: `bar 2.12` and `bar 3.5` are errors; `bar 17.3` is beat 66.
- **Effort**: S
- **Confidence**: confirmed

---

## Strengths to keep

- `TempoMap` integrates linear ramps exactly (`integrate_linear` / `invert_linear`), so long sets don't accumulate rounding drift. Constant and linear round trips are exact to 1e-9.
- `song_edit` parses once and applies all edits against that text in one pass (`apply_edits`), with an overlap check. This avoids stale-span bugs, and every span comes from the parser, so edits never split a UTF-8 character.
- Song effects live on the song's own grid, so moving, trimming or splitting a song only rewrites the `play` header. The design is sound and the cross-scope disconnect in `disconnect_across_scopes` follows through on it.
- The v2 file formats reuse the v1 lexer and parser and map error positions back to the source line (`SetError::from_dsl`). String quoting (`quote`) matches the lexer's escape rules both ways.
- The importer reports what it cannot carry over (`notes`) instead of dropping it silently. The live-edit checks (`check_live_edit`) compare whole serialized transitions instead of guessing at differences.
