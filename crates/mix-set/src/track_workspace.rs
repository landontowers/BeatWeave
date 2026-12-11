//! The track editor's working file: one song of a setlist in full, with the song before it from
//! a few bars before the transition into it, and the song after it until a few bars after the
//! transition out, so the v1 timeline editor edits the track and both its transitions at once.
//!
//! [`track_workspace`] writes it from a compiled setlist; [`read_track_workspace`] reads it back
//! into the transitions and the songs' track edits. The songs play on decks A and B, as the set
//! plays them; anything on another deck is a clip.
//!
//! On the way back each effect and clip goes where it came from: one that was in a track edit
//! stays there, one that was in a transition stays in it. A new one goes to the transition it
//! lies in, or else to the track edit of the song it is on (or overlaps most).

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use mix_dsl::{compile_script, parse_script};
use mix_types::{CompiledMix, EffectStmt, TrackPlacement};

use crate::SetError;
use crate::compile::{
    ClipAudio, CompiledSet, JointKind, SongSource, clip_decks, clip_play, clip_source, lane_effect, song_play, track_id,
};
use crate::grids::GridOverride;
use crate::import::{FoundSong, import_with_clips};
use crate::setlist::Setlist;
use crate::text::{fmt_beats, quote};
use crate::track_edit::{SongLoop, SongPart, TrackEdit, heard_beat, loops_of_parts, usable_loops};
use crate::transition::{Clip, Side, Transition};
use crate::workspace::{CONTEXT_BEATS, ClipFiles, take_clips_by, take_stem_lanes};

/// Beats of slack when deciding whether something lies inside a span.
const SLACK: f64 = 0.25;

/// What a clip in the working file belongs to: a transition (by its place among those shown) or
/// a song's track edit (by its place among the songs shown).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Owner {
    Joint(usize),
    Song(usize),
}

#[derive(Debug, Clone)]
struct ShownClip {
    owner: Owner,
    /// Where it plays in the working file (beats), its own beat there, and how long.
    start: f64,
    cue: f64,
    duration: f64,
}

/// What the track editor was opened on, to read its working file back.
#[derive(Debug, Clone)]
pub struct TrackContext {
    /// Setlist index of the first song shown, and of the track being edited.
    pub first: usize,
    pub focus: usize,
    /// The deck the track being edited plays on in the working file (A or B): it has that deck
    /// to itself.
    pub focus_deck: String,
    /// The songs shown, in order: `(uid, hash, file)`.
    pub songs: Vec<(u64, String, String)>,
    /// The transitions between them as the set played them, and how each was chosen.
    pub transitions: Vec<(Transition, JointKind)>,
    /// Each shown song's track edit as it was.
    pub edits: Vec<TrackEdit>,
    /// Track-edit effects written into the working file, and those left out (the part of a
    /// neighbouring song the file doesn't show), per song.
    shown_effects: Vec<Vec<EffectStmt>>,
    hidden_effects: Vec<Vec<EffectStmt>>,
    hidden_clips: Vec<Vec<Clip>>,
    shown_clips: Vec<ShownClip>,
    /// Lines the file sets the transitions' effect settings with: not effects of any song.
    fx_lines: Vec<String>,
}

impl TrackContext {
    /// Setlist index of the song shown `r`-th.
    pub fn index(&self, r: usize) -> usize {
        self.first + r
    }
}

/// A track and its transitions read back from the working file.
#[derive(Debug, Clone)]
pub struct EditedTrack {
    /// The transitions shown, in order, keeping each original's id, name, revision and default flag.
    pub transitions: Vec<Transition>,
    /// The shown songs' track edits, in order.
    pub edits: Vec<TrackEdit>,
    /// The tempo each shown song's body plays at in the working file.
    pub tempos: Vec<f64>,
    /// Songs whose grid was changed in the editor.
    pub grids: Vec<(String, GridOverride)>,
    /// What could not be kept, in words.
    pub notes: Vec<String>,
    /// Each clip's fingerprint and the file the working mix plays it from.
    pub clip_files: Vec<(String, PathBuf)>,
}

/// The working file for the song at setlist index `focus`, and what it was made from.
#[allow(clippy::needless_range_loop)] // songs and joints are walked together by setlist index
pub fn track_workspace(
    set: &Setlist,
    compiled: &CompiledSet,
    focus: usize,
    songs: &dyn SongSource,
    media: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<(String, TrackContext), SetError> {
    let n = set.entries.len();
    if focus >= n || compiled.positions.len() != n {
        return Err(SetError::Invalid(format!("the setlist has no song {}", focus + 1)));
    }
    let pos = &compiled.positions;
    let first = focus.saturating_sub(1);
    let last = (focus + 1).min(n - 1);
    let end = |k: usize| pos[k].start_beat + pos[k].duration_beats;
    let zero = |k: usize| pos[k].zero();
    // Mix beat where song `k`'s own beat `b` is heard (a loop's first pass).
    let heard = |k: usize, b: f64| zero(k) + heard_beat(&pos[k].loops, b);

    // The window: the whole track, a few bars of the song before the transition into it, and
    // of the song after the transition out. Everything the transitions reach is in it.
    let mut lo = pos[focus].start_beat;
    let mut hi = end(focus);
    if focus > 0 {
        let j = &compiled.joints[focus - 1];
        lo = lo.min((j.at_beat + j.transition.reach().0 - CONTEXT_BEATS).max(pos[focus - 1].start_beat));
    }
    if focus + 1 < n {
        let j = &compiled.joints[focus];
        hi = hi.max((j.at_beat + j.transition.reach().1 + CONTEXT_BEATS).min(end(focus + 1)));
    }
    for j in &compiled.joints[first..last] {
        let (a, b) = j.transition.reach();
        lo = lo.min(j.at_beat + a);
        hi = hi.max(j.at_beat + b);
    }
    for c in &set.entries[focus].edit.clips {
        lo = lo.min(zero(focus) + c.start);
        hi = hi.max(zero(focus) + c.start + c.duration);
    }
    let lo = lo.max(0.0);

    let info = |hash: &str, file: &str| {
        songs.song(hash).ok_or_else(|| SetError::Invalid(format!("{file} is not in the library")))
    };

    // Each song's part, its track edit split into what the file shows and what it leaves out,
    // and its share of the transitions' effects.
    let mut shown_effects = Vec::new();
    let mut hidden_effects = Vec::new();
    let mut hidden_clips = Vec::new();
    let mut parts = Vec::new();
    for k in first..=last {
        let e = &set.entries[k];
        let (from, to) = (pos[k].start_beat.max(lo), end(k).min(hi));
        let (mut shown, mut hidden) = (Vec::new(), Vec::new());
        for fx in &e.edit.effects {
            match fx.time_range() {
                Some((a, b)) if heard(k, a) >= from - SLACK && heard(k, b) <= to + SLACK => shown.push(fx.clone()),
                _ => hidden.push(fx.clone()),
            }
        }
        let mut lane = shown.clone();
        for (j, side) in [(k.checked_sub(1), Side::To), (Some(k), Side::From)] {
            let Some(j) = j.filter(|&j| j >= first && j < last) else { continue };
            let t = &compiled.joints[j].transition;
            let (effects, base) = if side == Side::From { (&t.from_effects, t.exit) } else { (&t.to_effects, t.entry) };
            lane.extend(effects.iter().map(|fx| fx.shift(base)));
            for l in t.stems.iter().filter(|l| l.side == side) {
                for fx in &l.effects {
                    lane.push(lane_effect(fx, l.stem).map_err(SetError::Invalid)?.shift(base));
                }
            }
        }
        shown_effects.push(shown);
        hidden_effects.push(hidden);
        parts.push((k, from, to, TrackEdit { props: e.edit.props.clone(), effects: lane, ..TrackEdit::default() }));
    }

    // Clips: the transitions', and the track edits' that the file shows.
    let mut clips: Vec<(f64, &Clip, ClipAudio, Owner)> = Vec::new();
    for j in first..last {
        let joint = &compiled.joints[j];
        for c in &joint.transition.clips {
            let found = clip_source(c, songs, media).ok_or_else(|| {
                SetError::Invalid(format!("the clip {} is not in the library or the transitions' media folder", c.file))
            })?;
            clips.push((joint.at_beat - lo, c, found, Owner::Joint(j - first)));
        }
    }
    for k in first..=last {
        let mut hidden = Vec::new();
        for c in &set.entries[k].edit.clips {
            let (a, b) = (zero(k) + c.start, zero(k) + c.start + c.duration);
            let found = clip_source(c, songs, media);
            match found {
                Some(found) if a >= lo - SLACK && b <= hi + SLACK => {
                    clips.push((zero(k) - lo, c, found, Owner::Song(k - first)));
                }
                Some(_) => hidden.push(c.clone()),
                None => {
                    return Err(SetError::Invalid(format!(
                        "the clip {} in {}'s track edit is not in the library or the transitions' media folder",
                        c.file, set.entries[k].file
                    )));
                }
            }
        }
        hidden_clips.push(hidden);
    }
    let spans: Vec<(f64, f64)> = clips.iter().map(|(z, c, _, _)| (z + c.start, z + c.start + c.duration)).collect();
    let decks = clip_decks(&spans);
    let deck_count = (2 + decks.iter().collect::<BTreeSet<_>>().len()).min(4);

    let focus_file = &set.entries[focus].file;
    let mut out = format!(
        "# BeatWeave track workspace: {}.\n# Edit it here, then save it from the bar above the timeline.\n\nset {{\n",
        quote(focus_file.rsplit_once('.').map_or(focus_file.as_str(), |(s, _)| s))
    );
    for (k, v) in &set.output {
        out.push_str(&format!("  {k} = {v}\n"));
    }
    out.push_str(&format!(
        "  tempo_mode = manual\n  initial_bpm = {:.3}\n  deck_count = {deck_count}\n  default_pitch_mode = key_lock\n",
        compiled.mix.tempo_map.bpm_at_beat(lo)
    ));
    for (k, v) in &set.fx {
        out.push_str(&format!("  {k} = {v}\n"));
    }
    out.push_str("}\n\n");

    // Track declarations: the songs, then clips that are not songs shown.
    let mut taken = BTreeSet::new();
    let mut ids: HashMap<String, String> = HashMap::new();
    for k in first..=last {
        let e = &set.entries[k];
        if ids.contains_key(&e.hash) {
            continue;
        }
        let song = info(&e.hash, &e.file)?;
        let id = track_id(&e.file, &mut taken);
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {:.3}\n  downbeat = {:.4}s\n  hash = {}\n}}\n\n",
            quote(&song.path.to_string_lossy()),
            song.bpm,
            song.downbeat_sec,
            quote(&e.hash)
        ));
        ids.insert(e.hash.clone(), id);
    }
    for (_, c, (path, bpm, downbeat), _) in &clips {
        if ids.contains_key(&c.hash) {
            continue;
        }
        let id = track_id(&c.file, &mut taken);
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {bpm:.3}\n  downbeat = {downbeat:.4}s\n  hash = {}\n}}\n\n",
            quote(&path.to_string_lossy()),
            quote(&c.hash)
        ));
        ids.insert(c.hash.clone(), id);
    }

    out.push_str("timeline {\n");
    for (k, from, to, edit) in &parts {
        // Its parts, cut to what the file shows of it.
        let z = zero(*k);
        let shown: Vec<SongPart> = pos[*k]
            .parts()
            .into_iter()
            .filter_map(|p| {
                let (a, b) = ((z + p.start).max(*from), (z + p.end()).min(*to));
                (b - a > 1e-6).then_some(SongPart { start: a - z, cue: p.cue + (a - z - p.start), duration: b - a })
            })
            .collect();
        out.push_str(&song_play(&ids[&set.entries[*k].hash], &pos[*k].deck, z - lo, &shown, edit, None));
    }
    let mut shown_clips = Vec::new();
    for ((z, c, _, owner), deck) in clips.iter().zip(&decks) {
        out.push_str(&clip_play(&ids[&c.hash], deck, *z, c, None)?);
        shown_clips.push(ShownClip { owner: *owner, start: z + c.start, cue: c.cue, duration: c.duration });
    }
    for j in first..last {
        let (t, at) = (&compiled.joints[j].transition, compiled.joints[j].at_beat - lo);
        let (from_bpm, to_bpm) = (pos[j].bpm, pos[j + 1].bpm);
        if (from_bpm - to_bpm).abs() <= 1e-6 {
            continue;
        }
        if t.tempo.end - t.tempo.start < 0.01 {
            out.push_str(&format!("  set tempo = {to_bpm:.3} at {}\n", fmt_beats(at + t.tempo.start)));
        } else {
            let curve = if t.tempo.curve == crate::TempoCurve::Linear { "linear" } else { "s_curve" };
            out.push_str(&format!(
                "  ramp tempo from {from_bpm:.3} at {} to {to_bpm:.3} at {} curve {curve}\n",
                fmt_beats(at + t.tempo.start),
                fmt_beats(at + t.tempo.end.max(t.tempo.start))
            ));
        }
    }

    // The transitions' effect settings, at each one, on its songs' decks and its clips' (track
    // edits' clips play with the setlist's), as the set plays them.
    let mut fx_lines = Vec::new();
    let defaults = mix_types::FxDefaults::default();
    let keys: BTreeSet<&str> =
        compiled.joints[first..last].iter().flat_map(|j| j.transition.fx.iter().map(|(k, _)| k.as_str())).collect();
    for key in keys {
        let Some(s) = mix_types::find_fx_setting(key) else { continue };
        let Some(param) = s.param else { continue };
        let value_in = |t: Option<&Transition>| {
            t.into_iter()
                .flat_map(|t| t.fx.iter())
                .chain(set.fx.iter())
                .find(|(k, _)| k == key)
                .map_or_else(|| format!("{}", (s.get)(&defaults)), |(_, v)| v.clone())
        };
        for j in first..last {
            let (t, at) = (&compiled.joints[j].transition, compiled.joints[j].at_beat - lo);
            for deck in [&pos[j].deck, &pos[j + 1].deck] {
                fx_lines.push(format!("set deck[{deck}].{param} = {} at {}", value_in(Some(t)), fmt_beats(at)));
            }
        }
        for (c, deck) in shown_clips.iter().zip(&decks) {
            let t = match c.owner {
                Owner::Joint(r) => Some(&compiled.joints[first + r].transition),
                Owner::Song(_) => None,
            };
            fx_lines.push(format!("set deck[{deck}].{param} = {} at {}", value_in(t), fmt_beats(c.start)));
        }
    }
    for line in &fx_lines {
        out.push_str(&format!("  {line}\n"));
    }
    out.push_str("}\n");

    let ctx = TrackContext {
        first,
        focus,
        focus_deck: pos[focus].deck.clone(),
        songs: (first..=last)
            .map(|k| (set.entries[k].uid, set.entries[k].hash.clone(), set.entries[k].file.clone()))
            .collect(),
        transitions: compiled.joints[first..last].iter().map(|j| (j.transition.clone(), j.kind)).collect(),
        edits: (first..=last).map(|k| set.entries[k].edit.clone()).collect(),
        shown_effects,
        hidden_effects,
        hidden_clips,
        shown_clips,
        fx_lines,
    };
    Ok((out, ctx))
}

/// One song as the working file plays it on decks A and B: where it starts and ends, and its
/// parts (mix beats).
struct Placed {
    start: f64,
    end: f64,
    parts: Vec<SongPart>,
}

impl Placed {
    /// Mix beat of its own beat 0 on the grid it is heard on, with `loops` before its first
    /// part counted out (see [`crate::EntryPosition::zero`]).
    fn zero(&self, loops: &[SongLoop]) -> f64 {
        let first = &self.parts[0];
        first.start - heard_beat(loops, first.cue)
    }
}

/// The songs on decks A and B, in order, each joined back from its parts.
fn placed_songs(mix: &CompiledMix) -> Vec<Placed> {
    let mut main: Vec<&TrackPlacement> = mix.placements.iter().filter(|p| p.deck == "A" || p.deck == "B").collect();
    main.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat));
    let mut out: Vec<(Placed, &str, &str)> = Vec::new();
    for p in main {
        let end = p.set_start_beat + p.duration_beats;
        let part = SongPart { start: p.set_start_beat, cue: p.track_cue_in_beat, duration: p.duration_beats };
        if let Some((last, track, deck)) = out.last_mut()
            && *track == p.track_id
            && *deck == p.deck
            && (last.end - p.set_start_beat).abs() < 0.5
        {
            last.end = end;
            last.parts.push(part);
            continue;
        }
        out.push((Placed { start: p.set_start_beat, end, parts: vec![part] }, &p.track_id, &p.deck));
    }
    out.into_iter().map(|(p, _, _)| p).collect()
}

/// The line without its time (` at …`), to know a line of the file's own however far it moved.
fn untimed(line: &str) -> &str {
    line.rsplit_once(" at ").map_or(line, |(head, _)| head)
}

/// Reads the track editor's working file back. `ctx` is what [`track_workspace`] returned.
pub fn read_track_workspace(
    src: &str,
    ctx: &TrackContext,
    songs: &dyn SongSource,
    files: &ClipFiles,
) -> Result<EditedTrack, SetError> {
    let count = ctx.songs.len();
    let wrong_songs = || {
        let names: Vec<&str> = ctx.songs.iter().map(|(_, _, f)| f.as_str()).collect();
        SetError::Invalid(format!(
            "decks A and B hold {}, one after the other, in that order: put other audio on deck C or D",
            names.join(", then ")
        ))
    };
    // The transitions' effect settings are not effects of any song (a loop may have moved them).
    let src: String = src
        .lines()
        .filter(|l| !ctx.fx_lines.iter().any(|f| untimed(f) == untimed(l.trim())))
        .map(|l| format!("{l}\n"))
        .collect();
    let dsl = |e| SetError::from_dsl(&src, 0, e);
    let mix = compile_script(&parse_script(&src).map_err(dsl)?, &HashMap::new()).map_err(dsl)?;
    let placed = placed_songs(&mix);
    if placed.len() != count {
        return Err(wrong_songs());
    }
    // The track's loops, from how its parts jump. Those of the songs either side stay as they
    // were: the file shows only part of them.
    let focus = ctx.focus - ctx.first;
    let focus_loops = loops_of_parts(&placed[focus].parts).map_err(|why| {
        SetError::Invalid(format!(
            "{}: {why}. Only loops (a stretch played over, then the song carrying on) can be kept",
            ctx.songs[focus].2
        ))
    })?;
    let loops_of = |r: usize| if r == focus { focus_loops.clone() } else { ctx.edits[r].loops.clone() };

    // Who each clip belongs to: where it came from if it is still where it was, else the
    // transition it lies in, else the song it overlaps most (the track being edited on a tie).
    let owner = |p: &TrackPlacement| -> Owner {
        let (s, e) = (p.set_start_beat, p.set_start_beat + p.duration_beats);
        let same = |c: &ShownClip| {
            (c.start - s).abs() < 0.01
                && (c.cue - p.track_cue_in_beat).abs() < 0.01
                && (c.duration - p.duration_beats).abs() < 0.01
        };
        if let Some(c) = ctx.shown_clips.iter().find(|c| same(c)) {
            return c.owner;
        }
        for r in 0..count - 1 {
            let (a, b) = (placed[r + 1].start, placed[r].end);
            if s >= a.min(b) - SLACK && e <= a.max(b) + SLACK {
                return Owner::Joint(r);
            }
        }
        let overlap = |r: usize| (e.min(placed[r].end) - s.max(placed[r].start)).max(0.0);
        let best = (0..count).max_by(|&x, &y| overlap(x).total_cmp(&overlap(y)).then((y == focus).cmp(&(x == focus))));
        Owner::Song(best.unwrap_or(focus))
    };
    let zero_of = |o: Owner| match o {
        Owner::Joint(r) => placed[r + 1].start,
        Owner::Song(r) => placed[r].zero(&loops_of(r)),
    };
    let (rest, taken, clip_files) = take_clips_by(&src, files, &|_, p| Ok(zero_of(owner(p))))?;
    let mut joint_clips = Vec::new();
    let mut song_clips: Vec<Vec<Clip>> = vec![Vec::new(); count];
    for (c, p) in taken {
        match owner(&p) {
            Owner::Joint(r) => joint_clips.push((r, c)),
            Owner::Song(r) => song_clips[r].push(c),
        }
    }

    let mut find = |path: &str, hash: Option<&str>| -> Result<FoundSong, String> {
        let hash = hash.ok_or_else(|| format!("“{path}” is not a library song: put other audio on deck C or D"))?;
        let info = songs.song(hash).ok_or("not in the library")?;
        Ok(FoundSong { hash: hash.to_string(), info })
    };
    let in_body = |r: usize, e: &EffectStmt| ctx.shown_effects.get(r).is_some_and(|shown| shown.contains(e));
    let imported = import_with_clips(&rest, "", &mut find, joint_clips, &in_body)?;
    let mut notes = imported.notes;
    // Why a song's jumps were not read as loops: the track's own were (or it failed above).
    notes.extend(imported.jump_notes.into_iter().filter(|(r, _)| *r == focus).map(|(_, n)| n));
    let entries = &imported.setlist.entries;
    if entries.len() != count || entries.iter().zip(&ctx.songs).any(|(e, (_, hash, _))| &e.hash != hash) {
        return Err(wrong_songs());
    }

    // A loop must lie in the track's body, between its transitions.
    let body_from = match focus.checked_sub(1) {
        Some(j) => imported.transitions[j].entry + imported.transitions[j].length.max(0.0),
        None => placed[focus].parts[0].cue,
    };
    let body_to = match imported.transitions.get(focus) {
        Some(t) => t.exit,
        None => f64::INFINITY,
    };
    let (_, left_out) = usable_loops(&focus_loops, body_from, body_to);
    for l in left_out {
        notes.push(format!(
            "{}: its loop from beat {} to {} won't play: a loop must lie between the transitions either side",
            ctx.songs[focus].2,
            fmt_beats(l.start),
            fmt_beats(l.end)
        ));
    }

    let mut transitions = Vec::new();
    for (r, mut t) in imported.transitions.into_iter().enumerate() {
        let original = &ctx.transitions[r].0;
        t.id = original.id.clone();
        t.name = original.name.clone();
        t.revision = original.revision;
        t.is_default = original.is_default;
        // The editor doesn't change a transition's effect settings.
        t.fx = original.fx.clone();
        take_stem_lanes(&mut t, original);
        for c in &mut t.clips {
            if let Some(was) = original.clips.iter().find(|o| o.hash == c.hash) {
                c.file = was.file.clone();
            }
        }
        if !imported.tempo_moves.get(r).copied().unwrap_or(false) {
            t.tempo = original.tempo.clone();
            if original.length > 0.0 && (t.length - original.length).abs() > 1e-9 {
                let k = t.length.max(0.0) / original.length;
                t.tempo.start = (t.tempo.start * k).clamp(0.0, t.length.max(0.0));
                t.tempo.end = (t.tempo.end * k).clamp(t.tempo.start, t.length.max(0.0));
            }
        }
        transitions.push(t);
    }

    let edits = entries
        .iter()
        .zip(song_clips)
        .enumerate()
        .map(|(r, (e, clips))| TrackEdit {
            props: e.edit.props.clone(),
            effects: ctx.hidden_effects[r].iter().cloned().chain(e.edit.effects.iter().cloned()).collect(),
            clips: ctx.hidden_clips[r].iter().cloned().chain(clips).collect(),
            loops: loops_of(r),
        })
        .collect();
    let tempos = entries.iter().map(|e| e.bpm.or(imported.setlist.master_bpm).unwrap_or(0.0)).collect();
    Ok(EditedTrack { transitions, edits, tempos, grids: imported.grids, notes, clip_files })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{SongInfo, compile_setlist};
    use crate::store::TransitionStore;
    use crate::text;
    use crate::transition::tests::sample;
    use std::path::Path;

    fn library() -> HashMap<String, SongInfo> {
        ["a", "b", "c", "m1"]
            .into_iter()
            .map(|h| {
                let info = SongInfo {
                    path: PathBuf::from(format!("/music/{h}.flac")),
                    bpm: 120.0,
                    downbeat_sec: 0.5,
                    duration_sec: 130.0,
                };
                (h.to_string(), info)
            })
            .collect()
    }

    fn files<R>(f: impl FnOnce(&ClipFiles) -> R) -> R {
        let media = |_: &str| None;
        let fingerprint = |_: &Path| -> Result<String, String> { Err("unreadable".into()) };
        f(&ClipFiles { media: &media, dir: Path::new("/ws"), fingerprint: &fingerprint })
    }

    fn fixture() -> (Setlist, TransitionStore, Transition, Transition) {
        let mut ab = sample("tr_ab", "a", "b");
        ab.from.downbeat_sec = 0.5;
        ab.to.downbeat_sec = 0.5;
        let mut bc = sample("tr_bc", "b", "c");
        bc.exit = 160.0;
        bc.from.downbeat_sec = 0.5;
        bc.to.downbeat_sec = 0.5;
        let store = TransitionStore::in_memory(vec![ab.clone(), bc.clone()]);
        let mut set = Setlist::new("t");
        set.insert(0, "a", "a.flac");
        set.insert(1, "b", "b.flac");
        set.insert(2, "c", "c.flac");
        (set, store, ab, bc)
    }

    fn fx(s: &str) -> EffectStmt {
        text::parse_effect(s).unwrap()
    }

    #[test]
    fn a_track_and_both_its_transitions_survive_the_editor_round_trip() {
        let songs = library();
        let (mut set, store, ab, bc) = fixture();
        set.entries[1].edit.effects.push(fx("set eq.low = 30% at 96b"));
        set.entries[1].edit.props.push(("gain_trim".into(), "-2.00".into()));
        // Far into C, past what the editor shows of it.
        set.entries[2].edit.effects.push(fx("set eq.high = 20% at 200b"));
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let (src, ctx) = track_workspace(&set, &compiled, 1, &songs, &|_| None).unwrap();
        assert!(src.contains("set eq.low = 30% at 96b"), "{src}");
        assert!(!src.contains("eq.high = 20%"), "C's far effect is not shown:\n{src}");

        let back = files(|f| read_track_workspace(&src, &ctx, &songs, f)).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert!(back.transitions[0].same_as(&ab), "{}\n---\n{}", back.transitions[0].to_text(), ab.to_text());
        assert!(back.transitions[1].same_as(&bc), "{}\n---\n{}", back.transitions[1].to_text(), bc.to_text());
        assert_eq!(back.transitions[0].id, "tr_ab");
        assert_eq!(back.edits[1], set.entries[1].edit);
        assert_eq!(back.edits[2], set.entries[2].edit, "the hidden effect is kept");
        assert!(back.edits[0].is_empty(), "{:?}", back.edits[0]);
    }

    #[test]
    fn new_effects_and_clips_go_to_the_transition_or_the_track_they_are_in() {
        let songs = library();
        let (set, store, ab, _) = fixture();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let (src, ctx) = track_workspace(&set, &compiled, 1, &songs, &|_| None).unwrap();
        let at = compiled.joints[0].at_beat - (compiled.joints[0].at_beat - CONTEXT_BEATS);
        // An effect in B's body, and a clip in its body (not in either transition).
        let edited = src
            .replace(
                "    duration = 176b\n    pitch_mode = key_lock\n",
                "    duration = 176b\n    pitch_mode = key_lock\n    set eq.mid = 40% at 100b\n",
            )
            .replace(
                "timeline {\n",
                &format!(
                    "track m1 \"/music/m1.flac\" {{\n  bpm = 120\n  downbeat = 0.5s\n  hash = \"m1\"\n}}\n\ntimeline {{\n  play m1 on deck C at {}b {{\n    cue_in = 0b\n    duration = 8b\n  }}\n",
                    at + 80.0
                ),
            );
        assert!(edited.contains("eq.mid"), "{src}");
        let back = files(|f| read_track_workspace(&edited, &ctx, &songs, f)).unwrap();
        assert!(back.transitions[0].same_as(&ab), "{}", back.transitions[0].to_text());
        assert!(back.edits[1].effects.contains(&fx("set eq.mid = 40% at 100b")), "{:?}", back.edits[1]);
        assert_eq!(back.edits[1].clips.len(), 1, "{:?}", back.edits);
        assert!(back.transitions.iter().all(|t| t.clips.is_empty()));
    }

    #[test]
    fn the_first_song_shows_no_song_before_it() {
        let songs = library();
        let (set, store, ab, _) = fixture();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let (src, ctx) = track_workspace(&set, &compiled, 0, &songs, &|_| None).unwrap();
        assert_eq!(ctx.songs.len(), 2);
        let back = files(|f| read_track_workspace(&src, &ctx, &songs, f)).unwrap();
        assert_eq!(back.transitions.len(), 1);
        assert!(back.transitions[0].same_as(&ab), "{}", back.transitions[0].to_text());
    }

    #[test]
    fn a_looped_track_plays_longer_and_its_loop_survives_the_editor() {
        let songs = library();
        let (mut set, store, ab, bc) = fixture();
        let plain = compile_setlist(&set, &store, &songs).unwrap();
        let l = SongLoop { start: 64.0, end: 72.0, count: 4 };
        set.entries[1].edit.loops.push(l);
        set.entries[1].edit.effects.push(fx("set eq.low = 30% at 66b"));
        set.entries[1].edit.effects.push(fx("set eq.mid = 50% at 100b"));
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
        // B plays 24 beats longer, so C and the transition into it come 24 beats later.
        assert_eq!(compiled.joints[1].at_beat, plain.joints[1].at_beat + 24.0);
        assert_eq!(compiled.positions[2].start_beat, plain.positions[2].start_beat + 24.0);
        assert_eq!(compiled.positions[1].duration_beats, plain.positions[1].duration_beats + 24.0);
        // B's parts: up to the loop, four passes, then the rest; each keyed to its song.
        let b: Vec<_> = compiled.mix.placements.iter().filter(|p| p.deck == "B").collect();
        assert_eq!(b.len(), 6, "{}", compiled.script);
        assert!(compiled.script.contains("key = \"song:2#6\""), "{}", compiled.script);
        // The effect in the loop plays on its first pass; the one after it, later with the song.
        let eq = |band: mix_types::EqBand| {
            let target = mix_types::ParamTarget::DeckEq { deck: "B".into(), band };
            compiled.mix.automations.iter().find(|a| a.target == target).unwrap().keyframes[0].time.beat
        };
        assert_eq!(eq(mix_types::EqBand::Low), 64.0 + 66.0);
        assert_eq!(eq(mix_types::EqBand::Mid), 64.0 + 100.0 + 24.0);

        let (src, ctx) = track_workspace(&set, &compiled, 1, &songs, &|_| None).unwrap();
        let back = files(|f| read_track_workspace(&src, &ctx, &songs, f)).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert_eq!(back.edits[1].loops, vec![l]);
        assert_eq!(back.edits[1], set.entries[1].edit);
        assert!(back.transitions[0].same_as(&ab), "{}", back.transitions[0].to_text());
        assert!(back.transitions[1].same_as(&bc), "{}", back.transitions[1].to_text());
    }

    #[test]
    fn looping_in_the_editor_moves_what_follows_and_saves_as_a_loop() {
        let songs = library();
        let (set, store, ab, bc) = fixture();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let (src, ctx) = track_workspace(&set, &compiled, 1, &songs, &|_| None).unwrap();
        assert_eq!(ctx.focus_deck, "B");
        let mix = compile_script(&parse_script(&src).unwrap(), &HashMap::new()).unwrap();
        let track = mix.placements.iter().find(|p| p.deck == "B").unwrap();
        let zero = track.set_start_beat - track.track_cue_in_beat;
        let looped =
            mix_dsl::song_edit::loop_region(&src, &mix, track.id, zero + 96.0, zero + 104.0, 3, Some("B")).unwrap();

        let back = files(|f| read_track_workspace(&looped, &ctx, &songs, f)).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert_eq!(back.edits[1].loops, vec![SongLoop { start: 96.0, end: 104.0, count: 3 }]);
        assert!(back.transitions[0].same_as(&ab), "{}", back.transitions[0].to_text());
        assert!(back.transitions[1].same_as(&bc), "{}\n---\n{}", back.transitions[1].to_text(), bc.to_text());

        // Not inside a transition, and only the track being edited.
        let c = mix.placements.iter().find(|p| p.deck == "A" && p.set_start_beat > track.set_start_beat).unwrap();
        assert!(
            mix_dsl::song_edit::loop_region(
                &src,
                &mix,
                track.id,
                c.set_start_beat,
                c.set_start_beat + 4.0,
                2,
                Some("B")
            )
            .is_err()
        );
        assert!(
            mix_dsl::song_edit::loop_region(
                &src,
                &mix,
                c.id,
                c.set_start_beat + 20.0,
                c.set_start_beat + 24.0,
                2,
                Some("B")
            )
            .is_err()
        );
    }
}
