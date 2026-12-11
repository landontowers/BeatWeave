//! The transition editor's working file: a two-song v1 `.mix` holding one transition, with a
//! few bars of each song around it, so the v1 timeline editor edits transitions unchanged.
//!
//! [`transition_workspace`] writes it from a compiled setlist; [`read_workspace`] reads it back
//! into a transition with the v1 importer. The transition's effects sit in each song's block,
//! on that song's own grid, as the v1 editor keeps them.
//!
//! The two songs play on decks A and B. Anything on another deck is one of the transition's
//! extra clips: a stem of another song, an acapella, a rendered file. Extra audio left on A or
//! B is moved to C or D when the transition is saved (see [`move_extra_audio`]).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use mix_dsl::ast::TopItem;
use mix_dsl::song_edit::{SongMove, delete_statements, move_songs};
use mix_dsl::{compile_script, parse_script};
use mix_types::TrackPlacement;

use crate::SetError;
use crate::compile::{ClipAudio, CompiledSet, SongSource, clip_decks, clip_play, clip_source, lane_effect, track_id};
use crate::grids::GridOverride;
use crate::import::{FoundSong, clip_from_placement, import_with_clips, is_rendered};
use crate::setlist::Setlist;
use crate::text::{self, fmt_beats, quote};
use crate::transition::{Clip, Keep, Lane, Side, TempoCurve, Transition};

/// How the working file's clips find their audio.
pub struct ClipFiles<'a> {
    /// Copies kept of clips that are not library songs, by fingerprint (the store's media).
    pub media: &'a dyn Fn(&str) -> Option<PathBuf>,
    /// The folder the working file is in: its relative paths start there.
    pub dir: &'a Path,
    /// The content fingerprint of a file whose track declaration has no `hash`.
    pub fingerprint: &'a dyn Fn(&Path) -> Result<String, String>,
}

/// Beats of each song shown around the transition.
pub const CONTEXT_BEATS: f64 = 32.0;

/// The working file for joint `joint` (0 = from the first song into the second).
pub fn transition_workspace(
    set: &Setlist,
    compiled: &CompiledSet,
    joint: usize,
    songs: &dyn SongSource,
    media: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<String, SetError> {
    let j = compiled
        .joints
        .get(joint)
        .ok_or_else(|| SetError::Invalid(format!("the setlist has no transition {}", joint + 1)))?;
    transition_workspace_with(set, compiled, joint, &j.transition, songs, media)
}

/// [`transition_workspace`] with transition `t` at joint `joint` in place of the one the setlist
/// plays there (a blank one, to start a new transition from).
pub fn transition_workspace_with(
    set: &Setlist,
    compiled: &CompiledSet,
    joint: usize,
    t: &Transition,
    songs: &dyn SongSource,
    media: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<String, SetError> {
    let (pa, pb) = (&compiled.positions[joint], &compiled.positions[joint + 1]);
    workspace_text(set, t, pa.bpm, pb.bpm, songs, media)
}

/// The working file for transition `t`, with A playing at `a_bpm` before it and B at `b_bpm`
/// after it. `media` finds clips that are not library songs.
fn workspace_text(
    set: &Setlist,
    t: &Transition,
    a_bpm: f64,
    b_bpm: f64,
    songs: &dyn SongSource,
    media: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<String, SetError> {
    let find = |hash: &str, file: &str| {
        songs.song(hash).ok_or_else(|| SetError::Invalid(format!("{file} is not in the library")))
    };
    let (a, b) = (find(&t.from.hash, &t.from.file)?, find(&t.to.hash, &t.to.file)?);

    // A starts a few bars before the transition (not before its audio); B runs on after it.
    // After a gap (negative length), A stops before B comes in.
    // Its clips may start earlier still: A plays from before them, so its effects there show.
    let a_end = t.exit + t.length.min(0.0);
    let a_audio_start = -a.downbeat_sec * a.bpm / 60.0;
    let a_cue = ((t.exit + t.reach().0).min(a_end) - CONTEXT_BEATS).max(a_audio_start.ceil()).min(a_end);
    let overlap = t.length.max(0.0);
    let b_after = (b.total_beats() - t.entry - overlap).clamp(0.0, CONTEXT_BEATS);
    let at = t.exit - a_cue;

    // Clips: their audio, and a deck each (C, D, …) where they overlap.
    let clips: Vec<(&Clip, ClipAudio)> = t
        .clips
        .iter()
        .map(|c| {
            clip_source(c, songs, media).map(|found| (c, found)).ok_or_else(|| {
                SetError::Invalid(format!("the clip {} is not in the library or the transitions' media folder", c.file))
            })
        })
        .collect::<Result<_, _>>()?;
    let spans: Vec<(f64, f64)> = clips.iter().map(|(c, _)| (at + c.start, at + c.start + c.duration)).collect();
    let decks = clip_decks(&spans);
    let deck_count = (2 + decks.iter().collect::<BTreeSet<_>>().len()).min(4);

    let mut out = format!(
        "# BeatWeave transition workspace: {}.\n# Edit it here, then save it from the bar above the timeline.\n\nset {{\n",
        quote(&t.name)
    );
    for (k, v) in &set.output {
        out.push_str(&format!("  {k} = {v}\n"));
    }
    out.push_str(&format!(
        "  tempo_mode = manual\n  initial_bpm = {:.3}\n  deck_count = {deck_count}\n  default_pitch_mode = key_lock\n",
        a_bpm
    ));
    // The setlist's effect settings, with the transition's own on top.
    let mut fx: Vec<(String, String)> = set.fx.clone();
    for (k, v) in &t.fx {
        match fx.iter_mut().find(|(key, _)| key == k) {
            Some(slot) => slot.1 = v.clone(),
            None => fx.push((k.clone(), v.clone())),
        }
    }
    for (k, v) in &fx {
        out.push_str(&format!("  {k} = {v}\n"));
    }
    out.push_str("}\n\n");

    let mut taken = BTreeSet::new();
    let ids = [track_id(&t.from.file, &mut taken), track_id(&t.to.file, &mut taken)];
    for (id, info, hash) in [(&ids[0], &a, &t.from.hash), (&ids[1], &b, &t.to.hash)] {
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {:.3}\n  downbeat = {:.4}s\n  hash = {}\n}}\n\n",
            quote(&info.path.to_string_lossy()),
            info.bpm,
            info.downbeat_sec,
            quote(hash)
        ));
    }
    let mut clip_ids: HashMap<&str, String> = HashMap::new();
    clip_ids.insert(&t.from.hash, ids[0].clone());
    clip_ids.insert(&t.to.hash, ids[1].clone());
    for (c, (path, bpm, downbeat)) in &clips {
        if clip_ids.contains_key(c.hash.as_str()) {
            continue;
        }
        let id = track_id(&c.file, &mut taken);
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {bpm:.3}\n  downbeat = {downbeat:.4}s\n  hash = {}\n}}\n\n",
            quote(&path.to_string_lossy()),
            quote(&c.hash)
        ));
        clip_ids.insert(&c.hash, id);
    }

    // Each song's effects, on its own grid: lane effects of its stems included.
    let effects_for = |side: Side, base: f64| -> Result<Vec<mix_types::EffectStmt>, SetError> {
        let lane = if side == Side::From { &t.from_effects } else { &t.to_effects };
        let mut lines = lane.clone();
        for l in t.stems.iter().filter(|l| l.side == side) {
            for e in &l.effects {
                lines.push(lane_effect(e, l.stem).map_err(SetError::Invalid)?);
            }
        }
        Ok(lines.into_iter().map(|e| e.shift(base)).collect())
    };
    out.push_str("timeline {\n");
    let play = |out: &mut String,
                id: &str,
                deck: &str,
                start: f64,
                cue: f64,
                duration: f64,
                effects: Vec<mix_types::EffectStmt>| {
        out.push_str(&format!(
            "  play {id} on deck {deck} at {} {{\n    cue_in = {}\n    duration = {}\n    pitch_mode = key_lock\n",
            fmt_beats(start),
            fmt_beats(cue),
            fmt_beats(duration)
        ));
        for e in effects {
            out.push_str(&format!("    {e}\n"));
        }
        out.push_str("  }\n");
    };
    play(&mut out, &ids[0], "A", 0.0, a_cue, at + t.length, effects_for(Side::From, t.exit)?);
    play(&mut out, &ids[1], "B", at, t.entry, overlap + b_after, effects_for(Side::To, t.entry)?);
    for ((c, _), deck) in clips.iter().zip(&decks) {
        out.push_str(&clip_play(&clip_ids[c.hash.as_str()], deck, at, c, None)?);
    }
    if (a_bpm - b_bpm).abs() > 1e-6 {
        if t.tempo.end - t.tempo.start < 0.01 {
            out.push_str(&format!("  set tempo = {:.3} at {}\n", b_bpm, fmt_beats(at + t.tempo.start)));
        } else {
            let curve = if t.tempo.curve == TempoCurve::Linear { "linear" } else { "s_curve" };
            out.push_str(&format!(
                "  ramp tempo from {:.3} at {} to {:.3} at {} curve {curve}\n",
                a_bpm,
                fmt_beats(at + t.tempo.start),
                b_bpm,
                fmt_beats(at + t.tempo.end)
            ));
        }
    }
    out.push_str("}\n");
    Ok(out)
}

/// Where a transition may reach, set by its neighbours in the setlist (beats on each song's
/// own grid).
#[derive(Debug, Clone, Copy)]
pub struct ResizeRoom {
    /// A's beat where the transition into A ends: this one may not start before it.
    pub a_from: f64,
    /// B's beat where B's saved transition out starts, if it has one: this one must end by then.
    pub b_until: Option<f64>,
}

/// The working file `src` with its transition made `length` beats long (see
/// [`Transition::resized`]). `original` and `set` are as for [`read_workspace`]; A plays at
/// `a_bpm` before the transition and B at `b_bpm` after it. Refused when a song would run out
/// of audio, when it would reach into a neighbouring transition (`room`), or when something in
/// the file would be lost on the way.
#[allow(clippy::too_many_arguments)]
pub fn resize_workspace(
    src: &str,
    original: &Transition,
    set: &Setlist,
    a_bpm: f64,
    b_bpm: f64,
    songs: &dyn SongSource,
    files: &ClipFiles,
    room: ResizeRoom,
    length: f64,
    keep: Keep,
) -> Result<String, SetError> {
    let edited = read_workspace(src, original, &set.fx, songs, files)?;
    if !edited.grids.is_empty() {
        return Err(SetError::Invalid("save the beat grid change first, then change the length".into()));
    }
    if !edited.notes.is_empty() {
        return Err(SetError::Invalid(format!(
            "changing the length rebuilds the transition, and this would be lost: {}. Move it inside the overlap or delete it first",
            edited.notes.join("; ")
        )));
    }
    let cur = &edited.transition;
    let t = cur.resized(length, keep)?;
    let song = |hash: &str, file: &str| {
        songs.song(hash).ok_or_else(|| SetError::Invalid(format!("{file} is not in the library")))
    };
    let (a, b) = (song(&t.from.hash, &t.from.file)?, song(&t.to.hash, &t.to.file)?);
    let name = |file: &str| format!("“{}”", file.rsplit_once('.').map_or(file, |(s, _)| s));
    let too_long = |what: String, max: f64| {
        let other = if keep == Keep::Start { "start moves" } else { "end moves" };
        SetError::Invalid(format!(
            "{what}: it can be at most {} long this way (or try “{other}”)",
            fmt_beats(max.max(0.0).floor())
        ))
    };
    const SLACK: f64 = 0.01;
    let grow = length - cur.length;

    // B's end: its audio, and its saved transition out.
    let b_end = b.total_beats().min(room.b_until.unwrap_or(f64::INFINITY));
    if t.entry + t.length > b_end + SLACK {
        let why = if room.b_until.is_some_and(|u| u < b.total_beats()) {
            format!("{} would still be in this transition when its next one starts", name(&t.to.file))
        } else {
            format!("{} runs out of audio", name(&t.to.file))
        };
        return Err(too_long(why, b_end - t.entry));
    }
    // The end moving: A plays on longer. Past the end of its audio it plays silence, which
    // leaves room at the end of the transition for B alone, its effects and clips (the setlist
    // takes a transition running past A's end as it is).
    if keep == Keep::End {
        // B comes in sooner: not before A has audio, nor before the transition into A ends.
        let a_first = (-a.downbeat_sec * a.bpm / 60.0).max(room.a_from);
        if grow > 0.0 && t.exit < a_first - SLACK {
            let why = if room.a_from > -a.downbeat_sec * a.bpm / 60.0 {
                format!("it would start before the transition into {} ends", name(&t.from.file))
            } else {
                format!("{} has no audio that early", name(&t.from.file))
            };
            return Err(too_long(why, cur.exit + cur.length - a_first));
        }
    }
    // Clips not saved yet are still where the working file has them.
    let media = |hash: &str| {
        edited.clip_files.iter().find(|(h, _)| h == hash).map(|(_, p)| p.clone()).or_else(|| (files.media)(hash))
    };
    workspace_text(set, &t, a_bpm, b_bpm, songs, &media)
}

/// A transition read back from its working file.
#[derive(Debug, Clone)]
pub struct EditedTransition {
    /// Keeps the original's id, name, revision and default flag.
    pub transition: Transition,
    /// Songs whose grid was changed in the editor.
    pub grids: Vec<(String, GridOverride)>,
    /// What could not be kept (effects outside the transition, and so on).
    pub notes: Vec<String>,
    /// Extra audio moved off decks A and B to be kept as clips (see [`move_extra_audio`]).
    pub moved: Vec<String>,
    /// Each clip's fingerprint and the file the working mix plays it from: the caller keeps a
    /// copy of those that are not library songs.
    pub clip_files: Vec<(String, PathBuf)>,
    /// The tempo each song plays at in the working file, away from the transition: `[from, to]`.
    /// The setlist owns song tempos, so a change made in the editor is carried back to it.
    pub tempos: [f64; 2],
}

/// The working file without its clips, the clips, and each clip's fingerprint and file.
type TakenClips = (String, Vec<Clip>, Vec<(String, PathBuf)>);

/// The working file's clips (whatever plays on a deck other than A and B), and the file
/// without them.
fn take_clips(src: &str, files: &ClipFiles) -> Result<TakenClips, SetError> {
    // `t = 0` is where B comes in.
    let zero = |mix: &mix_types::CompiledMix, _: &TrackPlacement| {
        let zero =
            mix.placements.iter().filter(|p| p.deck == "B").map(|p| p.set_start_beat).fold(f64::INFINITY, f64::min);
        if zero.is_finite() {
            Ok(zero)
        } else {
            Err(SetError::Invalid("the song coming in must stay on deck B".into()))
        }
    };
    let (rest, clips, paths) = take_clips_by(src, files, &zero)?;
    Ok((rest, clips.into_iter().map(|(c, _)| c).collect(), paths))
}

/// The working file without its clips, each clip with the placement it was read from, and each
/// clip's fingerprint with the file it plays from.
pub(crate) type PlacedClips = (String, Vec<(Clip, TrackPlacement)>, Vec<(String, PathBuf)>);

/// The working file's clips (whatever plays on a deck other than A and B), each with the
/// placement it was, and the file without them. `zero` gives the mix beat each clip is timed
/// from (`t = 0`).
pub(crate) fn take_clips_by(
    src: &str,
    files: &ClipFiles,
    zero: &dyn Fn(&mix_types::CompiledMix, &TrackPlacement) -> Result<f64, SetError>,
) -> Result<PlacedClips, SetError> {
    let dsl = |e| SetError::from_dsl(src, 0, e);
    let ast = parse_script(src).map_err(dsl)?;
    let mix = compile_script(&ast, &HashMap::new()).map_err(dsl)?;
    let placed: Vec<&TrackPlacement> = mix.placements.iter().filter(|p| p.deck != "A" && p.deck != "B").collect();
    if placed.is_empty() {
        return Ok((src.to_string(), Vec::new(), Vec::new()));
    }
    let mut clips = Vec::new();
    let mut paths = Vec::new();
    let mut stmt_ids = Vec::new();
    for p in placed {
        let stmt = match &p.origin {
            Some(o) if o.template_call_id.is_none() => o.stmt_id,
            _ => {
                return Err(SetError::Invalid(format!(
                    "the clip on deck {} comes from a template: unroll it first",
                    p.deck
                )));
            }
        };
        stmt_ids.push(stmt);
        let decl = ast
            .items
            .iter()
            .find_map(|i| match &i.node {
                TopItem::Track(d) if d.id == p.track_id => Some(d),
                _ => None,
            })
            .ok_or_else(|| SetError::Invalid(format!("track `{}` is not declared", p.track_id)))?;
        let num = |key: &str| text::prop(&decl.props, key).and_then(|a| text::number(&a.value.node)).map(|(n, _)| n);
        let declared_hash = text::prop(&decl.props, "hash").and_then(|a| match &a.value.node {
            mix_dsl::ast::Expr::StringLit(s) => Some(s.clone()),
            _ => None,
        });
        let path =
            if Path::new(&decl.path).is_absolute() { PathBuf::from(&decl.path) } else { files.dir.join(&decl.path) };
        let file = path.file_name().map_or_else(|| decl.path.clone(), |n| n.to_string_lossy().into_owned());
        let hash = match declared_hash {
            Some(h) => h,
            None => (files.fingerprint)(&path).map_err(|e| SetError::Invalid(format!("the clip {file}: {e}")))?,
        };
        let bpm = num("bpm")
            .ok_or_else(|| SetError::Invalid(format!("the clip {file} has no `bpm` in its track declaration")))?;
        paths.push((hash.clone(), path));
        let downbeat = num("downbeat").unwrap_or(0.0);
        let zero = zero(&mix, p)?;
        clips.push((clip_from_placement(src, &mix, p, zero, file, hash, bpm, downbeat)?, p.clone()));
    }
    let rest = delete_statements(src, &stmt_ids).map_err(dsl)?;
    Ok((rest, clips, paths))
}

/// Decks the transition's extra clips can play on.
const CLIP_DECKS: [&str; 2] = ["C", "D"];

/// The working file with any extra audio on decks A and B moved to deck C or D, and a note for
/// each move. Decks A and B keep only the transition's two songs: on A the part of the outgoing
/// song (`from_hash`) that plays into the transition, on B the incoming song (`to_hash`) from
/// where it comes in. Anything else there (another song, a sample, a second piece of either
/// song) cannot be saved on those decks, so it moves to the first of C and D that is free for
/// its whole length, with its effects; it plays exactly as before, now as a clip.
///
/// When neither C nor D has room, the file is left as it is and the error says so. A song on
/// A or B that comes from a template, or a file without the incoming song on B, is left for
/// [`read_workspace`] to explain.
pub fn move_extra_audio(src: &str, from_hash: &str, to_hash: &str) -> Result<(String, Vec<String>), SetError> {
    const JOIN: f64 = 0.5;
    const EPS: f64 = 1e-6;
    let dsl = |e| SetError::from_dsl(src, 0, e);
    let ast = parse_script(src).map_err(dsl)?;
    let mix = compile_script(&ast, &HashMap::new()).map_err(dsl)?;
    let decls: HashMap<&str, (&str, Option<String>)> = ast
        .items
        .iter()
        .filter_map(|i| match &i.node {
            TopItem::Track(d) => {
                let hash = text::prop(&d.props, "hash").and_then(|a| match &a.value.node {
                    mix_dsl::ast::Expr::StringLit(h) => Some(h.clone()),
                    _ => None,
                });
                Some((d.id.as_str(), (d.path.as_str(), hash)))
            }
            _ => None,
        })
        .collect();
    let hash_of = |p: &TrackPlacement| decls.get(p.track_id.as_str()).and_then(|(_, h)| h.clone());
    let end = |p: &TrackPlacement| p.set_start_beat + p.duration_beats;

    // Each main deck's runs: pieces of one track that follow on from each other, as the
    // importer joins them into one song.
    let runs = |deck: &str| -> Vec<Vec<&TrackPlacement>> {
        let mut on: Vec<&TrackPlacement> = mix.placements.iter().filter(|p| p.deck == deck).collect();
        on.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat).then(a.id.cmp(&b.id)));
        let mut runs: Vec<Vec<&TrackPlacement>> = Vec::new();
        for p in on {
            let joins = runs
                .iter_mut()
                .rev()
                .find(|r| r[0].track_id == p.track_id && (end(r[r.len() - 1]) - p.set_start_beat).abs() < JOIN);
            match joins {
                Some(r) => r.push(p),
                None => runs.push(vec![p]),
            }
        }
        runs
    };
    let is = |r: &[&TrackPlacement], hash: &str| hash_of(r[0]).as_deref() == Some(hash);
    let (a_runs, b_runs) = (runs("A"), runs("B"));
    // B's song is where the transition starts; A's is the part of the outgoing song playing
    // into it (the last one that starts before B comes in).
    let Some(b_main) =
        b_runs.iter().filter(|r| is(r, to_hash)).min_by(|x, y| x[0].set_start_beat.total_cmp(&y[0].set_start_beat))
    else {
        return Ok((src.to_string(), Vec::new()));
    };
    let at = b_main[0].set_start_beat;
    let a_main = a_runs
        .iter()
        .filter(|r| is(r, from_hash) && r[0].set_start_beat < at + EPS)
        .max_by(|x, y| x[0].set_start_beat.total_cmp(&y[0].set_start_beat));
    let kept: BTreeSet<u64> = b_main.iter().chain(a_main.into_iter().flatten()).map(|p| p.id).collect();
    let mut extra: Vec<&TrackPlacement> = a_runs
        .iter()
        .chain(b_runs.iter())
        .flatten()
        .copied()
        .filter(|p| !kept.contains(&p.id) && p.origin.as_ref().is_some_and(|o| o.template_call_id.is_none()))
        .collect();
    if extra.is_empty() {
        return Ok((src.to_string(), Vec::new()));
    }
    extra.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat).then(a.id.cmp(&b.id)));

    // Room on C and D: what already plays there, and what has been moved there.
    let mut busy: Vec<Vec<(f64, f64)>> = CLIP_DECKS
        .iter()
        .map(|d| mix.placements.iter().filter(|p| p.deck == *d).map(|p| (p.set_start_beat, end(p))).collect())
        .collect();
    let name = |p: &TrackPlacement| {
        let path = decls.get(p.track_id.as_str()).map_or(p.track_id.as_str(), |(path, _)| path);
        Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned())
    };
    let mut moves = Vec::new();
    let mut notes = Vec::new();
    let mut stuck = Vec::new();
    for p in extra {
        let span = (p.set_start_beat, end(p));
        let free = busy.iter().position(|b| b.iter().all(|&(s, e)| e <= span.0 + EPS || s >= span.1 - EPS));
        match free {
            Some(k) => {
                busy[k].push(span);
                moves.push(SongMove {
                    placement_id: p.id,
                    new_deck: CLIP_DECKS[k].to_string(),
                    new_start: p.set_start_beat,
                });
                notes.push(format!(
                    "{} moved from deck {} to deck {}: decks A and B hold the transition's two songs, so extra audio is saved on C or D",
                    name(p),
                    p.deck,
                    CLIP_DECKS[k]
                ));
            }
            // A rendered file saves as a clip from any deck, so it may stay where it is.
            None if decls.get(p.track_id.as_str()).is_some_and(|(path, _)| is_rendered(path)) => {}
            None => stuck.push(format!("{} (deck {}, beat {})", name(p), p.deck, fmt_beats(p.set_start_beat))),
        }
    }
    if !stuck.is_empty() {
        return Err(SetError::Invalid(format!(
            "decks A and B hold the transition's two songs, and decks C and D are both busy where this extra audio plays, so it can't be moved there: {}. Make room on deck C or D, or shorten it",
            stuck.join(", ")
        )));
    }
    let moved = move_songs(src, &mix, &moves).map_err(dsl)?;
    Ok((with_deck_count(&moved, &moves), notes))
}

/// `src` with its `deck_count` raised to show every deck `moves` put songs on.
fn with_deck_count(src: &str, moves: &[SongMove]) -> String {
    let Some(need) = moves.iter().filter_map(|m| CLIP_DECKS.iter().position(|d| *d == m.new_deck)).max().map(|k| k + 3)
    else {
        return src.to_string();
    };
    let Ok(ast) = parse_script(src) else { return src.to_string() };
    for item in &ast.items {
        if let TopItem::Set(props) = &item.node
            && let Some(a) = props.iter().find(|a| a.key == "deck_count")
            && text::number(&a.value.node).is_some_and(|(n, _)| (n.round() as usize) < need)
        {
            return format!("{}{need}{}", &src[..a.value.span.start], &src[a.value.span.end..]);
        }
    }
    src.to_string()
}

/// Reads the working file back into a transition. `original` is the transition it was opened
/// from (for an auto transition, the generated one), and `setlist_fx` the setlist's effect
/// settings: settings that differ from them become the transition's own.
pub fn read_workspace(
    src: &str,
    original: &Transition,
    setlist_fx: &[(String, String)],
    songs: &dyn SongSource,
    files: &ClipFiles,
) -> Result<EditedTransition, SetError> {
    let (src, moved) = move_extra_audio(src, &original.from.hash, &original.to.hash)?;
    let (rest, clips, clip_files) = take_clips(&src, files)?;
    let mut find = |path: &str, hash: Option<&str>| -> Result<FoundSong, String> {
        let hash = hash.ok_or_else(|| {
            format!("“{path}” is not a library song: decks A and B hold the transition's two songs, so put other audio on deck C or D")
        })?;
        let info = songs.song(hash).ok_or("not in the library")?;
        Ok(FoundSong { hash: hash.to_string(), info })
    };
    let mut imported =
        import_with_clips(&rest, "", &mut find, clips.into_iter().map(|c| (0, c)).collect(), &|_, _| false)?;
    imported.notes.extend(std::mem::take(&mut imported.jump_notes).into_iter().map(|(_, n)| n));
    // A transition keeps only what lies in it: what the songs do elsewhere is a track edit, made
    // in the track editor.
    for e in &mut imported.setlist.entries {
        for fx in std::mem::take(&mut e.edit.effects) {
            imported.notes.push(format!(
                "{}: effect outside the transition not kept (edit the track to change the song's body): `{fx}`",
                e.file
            ));
        }
    }
    let n = imported.setlist.entries.len();
    if n != 2 || imported.transitions.len() != 1 {
        return Err(SetError::Invalid(format!(
            "decks A and B hold the transition's two songs, one after the other (this one has {n}); put other audio on deck C or D"
        )));
    }
    let tempo_moved = imported.tempo_moves.first().copied().unwrap_or(false);
    let mut t = imported.transitions.into_iter().next().unwrap();
    if !t.is_for(&original.from.hash, &original.to.hash) {
        return Err(SetError::Invalid(format!(
            "this transition is from {} into {}: keep those two songs, in that order",
            original.from.file, original.to.file
        )));
    }
    t.id = original.id.clone();
    t.name = original.name.clone();
    t.revision = original.revision;
    t.is_default = original.is_default;
    // A setting the transition had stays its own, even when the setlist happens to have the
    // same value: in another setlist it must still apply. One it didn't have is its own only
    // where it differs from the setlist's (it was inherited otherwise). A removed one is gone.
    t.fx = imported
        .setlist
        .fx
        .into_iter()
        .filter(|(k, v)| {
            original.fx.iter().any(|(ok, _)| ok == k)
                || setlist_fx.iter().find(|(sk, _)| sk == k).is_none_or(|(_, sv)| !same_setting(sv, v))
        })
        .collect();
    take_stem_lanes(&mut t, original);
    // A kept copy is named by its fingerprint: keep the name the clip was saved under.
    for c in &mut t.clips {
        if let Some(was) = original.clips.iter().find(|o| o.hash == c.hash) {
            c.file = was.file.clone();
        }
    }
    let body = |i: usize| imported.setlist.entries[i].bpm.or(imported.setlist.master_bpm).unwrap_or(0.0);
    let tempos = [body(0), body(1)];
    // With A and B at one tempo the working file has no tempo statement to read the change
    // back from: keep the transition's own, scaled to its (perhaps new) length.
    if !tempo_moved {
        t.tempo = original.tempo.clone();
        if original.length > 0.0 && (t.length - original.length).abs() > 1e-9 {
            let k = t.length.max(0.0) / original.length;
            t.tempo.start = (t.tempo.start * k).clamp(0.0, t.length.max(0.0));
            t.tempo.end = (t.tempo.end * k).clamp(t.tempo.start, t.length.max(0.0));
        }
    }
    Ok(EditedTransition { transition: t, grids: imported.grids, notes: imported.notes, moved, clip_files, tempos })
}

/// Moves the song effects that set a stem's level (`set stem.vocals ...`, as the working file
/// writes a stem lane's `fader`, or the `vocals` alias) back into stem lanes, so the lanes
/// survive the editor: read as plain effects, they would lose their place in the stem rows.
/// Lanes keep the order `original` had them in; new ones follow.
pub(crate) fn take_stem_lanes(t: &mut Transition, original: &Transition) {
    let mut lanes: Vec<Lane> = Vec::new();
    for side in [Side::From, Side::To] {
        let effects = if side == Side::From { &mut t.from_effects } else { &mut t.to_effects };
        effects.retain(|e| match e.extract_stem_fader() {
            Some((stem, fader)) => {
                match lanes.iter_mut().find(|l| l.side == side && l.stem == stem) {
                    Some(l) => l.effects.push(fader),
                    None => lanes.push(Lane { side, stem, effects: vec![fader] }),
                }
                false
            }
            None => true,
        });
    }
    let rank = |l: &Lane| original.stems.iter().position(|o| o.side == l.side && o.stem == l.stem);
    lanes.sort_by_key(|l| rank(l).unwrap_or(usize::MAX));
    t.stems.extend(lanes);
}

/// Whether two effect settings' values are the same: as numbers when both are (`1` and `1.0`
/// are), else as text.
fn same_setting(a: &str, b: &str) -> bool {
    match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
        (Ok(x), Ok(y)) => (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0),
        _ => a.trim() == b.trim(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile::{SongInfo, compile_setlist};
    use crate::store::TransitionStore;
    use crate::transition::tests::sample;
    use std::collections::HashMap;
    use std::path::PathBuf;

    fn library() -> HashMap<String, SongInfo> {
        ["a", "b", "c"]
            .into_iter()
            .map(|h| {
                (
                    h.to_string(),
                    SongInfo {
                        path: PathBuf::from(format!("/music/{h}.flac")),
                        bpm: 120.0,
                        downbeat_sec: 0.5,
                        duration_sec: 130.0,
                    },
                )
            })
            .collect()
    }

    /// Clip files for tests: `m1` is kept in the media folder; other files have no fingerprint.
    fn with_files<R>(f: impl FnOnce(&ClipFiles) -> R) -> R {
        let media = |h: &str| (h == "m1").then(|| PathBuf::from("/media/m1.flac"));
        let fingerprint = |p: &Path| -> Result<String, String> {
            if p.ends_with("combined/mashup.flac") { Ok("rend1".into()) } else { Err("unreadable".into()) }
        };
        f(&ClipFiles { media: &media, dir: Path::new("/ws"), fingerprint: &fingerprint })
    }

    #[test]
    fn a_transition_survives_the_editor_round_trip() {
        with_files(round_trip);
    }

    fn round_trip(files: &ClipFiles) {
        let songs = library();
        // With its stem lane: it comes back as a lane, not as a `stem.vocals` effect.
        let mut saved = sample("tr_ab", "a", "b");
        saved.entry = -2.0;
        saved.from.downbeat_sec = 0.5;
        saved.to.downbeat_sec = 0.5;
        saved.from_effects.push(text::parse_effect("set riser.mix = 50% at 4b").unwrap());
        let store = TransitionStore::in_memory(vec![saved.clone()]);
        let mut set = Setlist::new("t");
        set.insert(0, "a", "a.flac");
        set.insert(1, "b", "b.flac");
        set.fx.push(("echo_feedback".into(), "0.4".into()));
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let src = transition_workspace(&set, &compiled, 0, &songs, files.media).unwrap();
        // A starts 32 beats before the transition, at its own beat 32.
        assert!(src.contains("cue_in = 32b"), "{src}");
        assert!(src.contains("ramp fader from 100% at 72b to 0% at 80b curve s_curve"), "effects on A's grid:\n{src}");
        assert!(src.contains("riser_style = 1") && src.contains("echo_feedback = 0.4"), "{src}");

        let back = read_workspace(&src, &saved, &set.fx, &songs, files).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert!(back.grids.is_empty());
        assert!(back.transition.same_as(&saved), "{}\n---\n{}", back.transition.to_text(), saved.to_text());
        assert_eq!(back.transition.id, "tr_ab");

        // The transition's own `riser_style = 1` stays its own in a setlist that also has 1,
        // so it still applies in a setlist that doesn't.
        let mut also = set.clone();
        also.fx.push(("riser_style".into(), "1".into()));
        let compiled_also = compile_setlist(&also, &store, &songs).unwrap();
        let src_also = transition_workspace(&also, &compiled_also, 0, &songs, files.media).unwrap();
        let back_also = read_workspace(&src_also, &saved, &also.fx, &songs, files).unwrap();
        assert_eq!(back_also.transition.fx, saved.fx);
        // An inherited setting written as the same number is still inherited.
        let respelled = src.replace("echo_feedback = 0.4\n", "echo_feedback = 0.40\n");
        assert_ne!(respelled, src);
        let back_respelled = read_workspace(&respelled, &saved, &set.fx, &songs, files).unwrap();
        assert_eq!(back_respelled.transition.fx, saved.fx);

        // Moving B two beats later in the editor shortens the transition by two beats.
        let moved = src.replace("on deck B at 32b", "on deck B at 34b");
        let edited = read_workspace(&moved, &saved, &set.fx, &songs, files).unwrap().transition;
        assert_eq!((edited.exit, edited.length), (66.0, 14.0));

        // Twice as long, the end moving: effects and the tempo change stretch with it.
        let free = ResizeRoom { a_from: 0.0, b_until: None };
        let resize = |len: f64, keep: Keep, room: ResizeRoom| {
            resize_workspace(&src, &saved, &set, 120.0, 120.0, &songs, files, room, len, keep)
        };
        let t = read_workspace(&resize(32.0, Keep::Start, free).unwrap(), &saved, &set.fx, &songs, files)
            .unwrap()
            .transition;
        assert_eq!((t.exit, t.entry, t.length), (64.0, -2.0, 32.0));
        assert_eq!(t.from_effects[0].to_string(), "ramp fader from 100% at 16b to 0% at 32b curve s_curve");
        assert_eq!(t.to_effects[0].to_string(), "ramp fader from 0% at 0b to 100% at 16b");
        // The start moving: B comes in 16 beats sooner, at the same beat of its own.
        let t =
            read_workspace(&resize(32.0, Keep::End, free).unwrap(), &saved, &set.fx, &songs, files).unwrap().transition;
        assert_eq!((t.exit, t.entry, t.length), (48.0, -2.0, 32.0));
        // … but not before the transition into A ends (at A's beat 56 here).
        let err = resize(32.0, Keep::End, ResizeRoom { a_from: 56.0, b_until: None }).unwrap_err().to_string();
        assert!(err.contains("before the transition into “a” ends") && err.contains("at most 24b"), "{err}");
        // Nor past B's saved transition out (at B's beat 20).
        let err = resize(32.0, Keep::Start, ResizeRoom { a_from: 0.0, b_until: Some(20.0) }).unwrap_err().to_string();
        assert!(err.contains("next one starts") && err.contains("at most 22b"), "{err}");
        // A has 259 beats: from beat 64 it plays 195 more, and silence after that. The end
        // still moves, leaving room at the end of the transition for B alone.
        let t = read_workspace(&resize(200.0, Keep::Start, free).unwrap(), &saved, &set.fx, &songs, files)
            .unwrap()
            .transition;
        assert_eq!((t.exit, t.length), (64.0, 200.0));
        // B has 259 beats from beat -2: it is what runs out.
        let err = resize(300.0, Keep::Start, free).unwrap_err().to_string();
        assert!(err.contains("“b” runs out") && err.contains("261b"), "{err}");
        // Shorter works too.
        let t = read_workspace(&resize(8.0, Keep::Start, free).unwrap(), &saved, &set.fx, &songs, files)
            .unwrap()
            .transition;
        assert_eq!(t.from_effects[0].to_string(), "ramp fader from 100% at 4b to 0% at 8b curve s_curve");

        // Another piece of a song on deck A is moved to deck C, and saved as a clip.
        let third = src.replace(
            "timeline {\n",
            "timeline {\n  play a on deck A at 200b {\n    cue_in = 0b\n    duration = 8b\n  }\n",
        );
        let back = read_workspace(&third, &saved, &set.fx, &songs, files).unwrap();
        assert!(back.moved.iter().any(|n| n.starts_with("a.flac moved from deck A to deck C")), "{:?}", back.moved);
        assert_eq!(back.transition.clips.iter().map(|c| c.hash.as_str()).collect::<Vec<_>>(), ["a"]);
    }

    #[test]
    fn a_transitions_tempo_change_survives_the_editor() {
        use crate::transition::{TempoChange, TempoCurve};
        with_files(|files| {
            let songs = library();
            let mut saved = sample("tr_ab", "a", "b");
            saved.stems.clear();
            saved.tempo = TempoChange { start: 12.0, end: 16.0, curve: TempoCurve::Linear };
            let mut set = Setlist::new("t");
            set.insert(0, "a", "a.flac");
            set.insert(1, "b", "b.flac");
            let open = |set: &Setlist, t: &Transition| {
                let store = TransitionStore::in_memory(vec![t.clone()]);
                let compiled = compile_setlist(set, &store, &songs).unwrap();
                let src = transition_workspace(set, &compiled, 0, &songs, files.media).unwrap();
                read_workspace(&src, t, &set.fx, &songs, files).unwrap().transition
            };

            // A and B at one tempo: nothing in the file to read, so it is kept as it was.
            assert_eq!(open(&set, &saved).tempo, saved.tempo);

            // A cut, A at 120 and B at 128: still a cut, at the same beat.
            set.entries[1].bpm = Some(128.0);
            let mut cut = saved.clone();
            cut.tempo = TempoChange { start: 8.0, end: 8.0, curve: TempoCurve::SCurve };
            let back = open(&set, &cut).tempo;
            assert_eq!((back.start, back.end), (8.0, 8.0));

            // A ramp over part of the transition keeps its span and curve.
            assert_eq!(open(&set, &saved).tempo, saved.tempo);
        });
    }

    #[test]
    fn extra_clips_round_trip_through_the_editor_and_play_in_the_set() {
        with_files(clips);
    }

    fn clips(files: &ClipFiles) {
        let songs = library();
        let mut saved = sample("tr_ab", "a", "b");
        saved.stems.clear();
        saved.from.downbeat_sec = 0.5;
        saved.to.downbeat_sec = 0.5;
        // Song c's beats 32–40 over t 4–12 (fading in), and a kept sample over t 8–16.
        let clip = |file: &str, hash: &str, start: f64, cue: f64, effects: Vec<&str>| Clip {
            file: file.into(),
            hash: hash.into(),
            bpm: 120.0,
            downbeat_sec: 0.5,
            start,
            cue,
            duration: 8.0,
            props: vec![("pitch_mode".into(), "key_lock".into())],
            effects: effects.into_iter().map(|e| text::parse_effect(e).unwrap()).collect(),
        };
        saved.clips = vec![
            clip("c.flac", "c", 4.0, 32.0, vec!["ramp fader from 0% at 4b to 100% at 8b"]),
            clip("sample.flac", "m1", 8.0, 0.0, vec![]),
        ];
        let text = saved.to_text();
        assert!(text.contains("clip \"c.flac\" {") && text.contains("start = 4b"), "{text}");
        assert_eq!(Transition::parse(&text).unwrap(), saved);

        let store = TransitionStore::in_memory(vec![saved.clone()]);
        let mut set = Setlist::new("t");
        set.insert(0, "a", "a.flac");
        set.insert(1, "b", "b.flac");
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let src = transition_workspace(&set, &compiled, 0, &songs, files.media).unwrap();
        // They overlap, so they get decks C and D; c's fade sits on its own grid (cue 32 at t 4).
        assert!(src.contains("deck_count = 4"), "{src}");
        assert!(src.contains("play c on deck C at 36b"), "{src}");
        assert!(src.contains("ramp fader from 0% at 32b to 100% at 36b"), "{src}");
        assert!(src.contains("\"/media/m1.flac\"") && src.contains("on deck D at 40b"), "{src}");

        let back = read_workspace(&src, &saved, &set.fx, &songs, files).unwrap();
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert!(back.transition.same_as(&saved), "{}\n---\n{}", back.transition.to_text(), saved.to_text());
        assert_eq!(back.clip_files[1], ("m1".to_string(), PathBuf::from("/media/m1.flac")));

        // A rendered file (no hash) dropped on deck C is fingerprinted and kept as a clip.
        let rendered = src.replace(
            "timeline {\n",
            "track mashup \"combined/mashup.flac\" {\n  bpm = 120.0\n  downbeat = 0s\n}\n\ntimeline {\n  play mashup on deck C at 48b {\n    cue_in = 0b\n    duration = 4b\n    gain_trim = -3\n  }\n",
        );
        let back = read_workspace(&rendered, &saved, &set.fx, &songs, files).unwrap();
        let c = back.transition.clips.iter().find(|c| c.hash == "rend1").expect("the rendered clip");
        assert_eq!((c.file.as_str(), c.start, c.duration), ("mashup.flac", 16.0, 4.0));
        assert!(c.props.contains(&("gain_trim".to_string(), "-3.00".to_string())), "{:?}", c.props);
        assert!(back.clip_files.contains(&("rend1".to_string(), PathBuf::from("/ws/combined/mashup.flac"))));

        // In the set, c plays on deck C; the sample is not kept anywhere this store can see.
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(compiled.script.contains("play c on deck C at 68b"), "{}", compiled.script);
        assert!(
            compiled.warnings.iter().any(|w| w.contains("sample.flac") && w.contains("left out")),
            "{:?}",
            compiled.warnings
        );
        let mix = mix_dsl::compile_script(&mix_dsl::parse_script(&compiled.script).unwrap(), &HashMap::new()).unwrap();
        assert_eq!(mix.placements.iter().filter(|p| p.deck == "C").count(), 1);

        // Stretching the transition moves the clips with it, at their own length.
        let t = saved.resized(32.0, Keep::Start).unwrap();
        assert_eq!((t.clips[0].start, t.clips[0].duration), (8.0, 8.0));
        assert_eq!(t.clips[0].effects[0].to_string(), "ramp fader from 0% at 8b to 100% at 12b");
    }

    #[test]
    fn extra_audio_left_on_decks_a_and_b_is_moved_to_c_and_d_when_saved() {
        with_files(extra_audio_on_the_main_decks);
    }

    fn extra_audio_on_the_main_decks(files: &ClipFiles) {
        let songs = library();
        let mut saved = sample("tr_ab", "a", "b");
        saved.stems.clear();
        saved.from.downbeat_sec = 0.5;
        saved.to.downbeat_sec = 0.5;
        let clip = |file: &str, hash: &str, start: f64, cue: f64, effects: Vec<&str>| Clip {
            file: file.into(),
            hash: hash.into(),
            bpm: 120.0,
            downbeat_sec: 0.5,
            start,
            cue,
            duration: 8.0,
            props: vec![("pitch_mode".into(), "key_lock".into())],
            effects: effects.into_iter().map(|e| text::parse_effect(e).unwrap()).collect(),
        };
        saved.clips = vec![
            clip("c.flac", "c", 4.0, 32.0, vec!["ramp fader from 0% at 4b to 100% at 8b"]),
            clip("sample.flac", "m1", 8.0, 0.0, vec![]),
        ];
        let store = TransitionStore::in_memory(vec![saved.clone()]);
        let mut set = Setlist::new("t");
        set.insert(0, "a", "a.flac");
        set.insert(1, "b", "b.flac");
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let src = transition_workspace(&set, &compiled, 0, &songs, files.media).unwrap();
        assert!(src.contains("play c on deck C at 36b") && src.contains("on deck D at 40b"), "{src}");

        // The user put song c on deck A (over the outgoing song) and the sample on deck B
        // (after the incoming song came in), with only two decks showing.
        let misplaced = src
            .replace("deck_count = 4", "deck_count = 2")
            .replace("play c on deck C at 36b", "play c on deck A at 36b")
            .replace("on deck D at 40b", "on deck B at 40b");
        let back = read_workspace(&misplaced, &saved, &set.fx, &songs, files).unwrap();
        assert!(back.transition.same_as(&saved), "{}\n---\n{}", back.transition.to_text(), saved.to_text());
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        assert_eq!(back.moved.len(), 2, "{:?}", back.moved);
        assert!(back.moved[0].starts_with("c.flac moved from deck A to deck C"), "{:?}", back.moved);
        assert!(back.moved[1].starts_with("m1.flac moved from deck B to deck D"), "{:?}", back.moved);

        // Changing the length keeps it too: it is rebuilt with the audio as clips on C and D.
        let resized = resize_workspace(
            &misplaced,
            &saved,
            &set,
            120.0,
            120.0,
            &songs,
            files,
            ResizeRoom { a_from: 0.0, b_until: None },
            32.0,
            Keep::Start,
        )
        .unwrap();
        assert_eq!(read_workspace(&resized, &saved, &set.fx, &songs, files).unwrap().transition.clips.len(), 2);

        let (moved, _) = move_extra_audio(&misplaced, "a", "b").unwrap();
        assert!(moved.contains("play c on deck C at 36b") && moved.contains("deck_count = 4"), "{moved}");
        assert!(moved.contains("ramp fader from 0% at 32b to 100% at 36b"), "its effects come with it:\n{moved}");

        // Nothing to move: the file is left exactly as it is.
        assert_eq!(move_extra_audio(&src, "a", "b").unwrap(), (src.clone(), Vec::new()));

        // A second piece of the outgoing song is extra audio too.
        let twice = src.replace(
            "timeline {\n",
            "timeline {\n  play a on deck A at 44b {\n    cue_in = 0b\n    duration = 4b\n  }\n",
        );
        let (moved, notes) = move_extra_audio(&twice, "a", "b").unwrap();
        assert!(moved.contains("play a on deck C at 44b"), "{moved}");
        assert_eq!(notes.len(), 1, "{notes:?}");

        // With C and D both busy where it plays, it stays, and the error says what to do.
        let full = src.replace(
            "timeline {\n",
            "timeline {\n  play c on deck A at 41b {\n    cue_in = 0b\n    duration = 2b\n  }\n",
        );
        let err = read_workspace(&full, &saved, &set.fx, &songs, files).unwrap_err().to_string();
        assert!(err.contains("decks C and D are both busy") && err.contains("c.flac (deck A, beat 41b)"), "{err}");
    }

    #[test]
    fn every_kind_of_transition_survives_the_editor_matrix() {
        use crate::transition::{TempoChange, TempoCurve};

        /// What else a case's transition or setlist has.
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Extra {
            None,
            /// The sample's stem lane (CORE-14).
            Stems,
            /// The setlist's `fx` has the transition's own `riser_style = 1` (CORE-12).
            SetlistFxSame,
            /// A `#` comment inside a multi-line effect in the working file (CORE-5).
            CommentInEffect,
        }

        #[derive(Clone, Debug)]
        struct Case {
            label: &'static str,
            bpm: (f64, f64),
            downbeat: f64,
            entry: f64,
            master_bpm: Option<f64>,
            tempo: TempoChange,
            extra: Extra,
        }

        let cases = [
            Case {
                label: "baseline",
                bpm: (120.0, 120.0),
                downbeat: 0.5,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
                extra: Extra::None,
            },
            Case {
                label: "differing_bpms",
                bpm: (120.0, 128.0),
                downbeat: 0.5,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 4.0, end: 12.0, curve: TempoCurve::SCurve },
                extra: Extra::None,
            },
            Case {
                label: "tempo_cut",
                bpm: (120.0, 128.0),
                downbeat: 0.337,
                entry: -4.0,
                master_bpm: None,
                tempo: TempoChange { start: 8.0, end: 8.0, curve: TempoCurve::SCurve },
                extra: Extra::None,
            },
            Case {
                label: "linear_ramp_same_bpm",
                bpm: (124.0, 124.0),
                downbeat: 0.25,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::Linear },
                extra: Extra::None,
            },
            Case {
                label: "master_bpm_and_offset",
                bpm: (120.0, 128.0),
                downbeat: 0.337,
                entry: -6.0,
                master_bpm: Some(126.0),
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
                extra: Extra::None,
            },
            Case {
                label: "with_stems",
                bpm: (120.0, 126.0),
                downbeat: 0.5,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
                extra: Extra::Stems,
            },
            Case {
                label: "fx_same_as_setlist",
                bpm: (120.0, 124.0),
                downbeat: 0.5,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
                extra: Extra::SetlistFxSame,
            },
            Case {
                label: "comment_in_effect",
                bpm: (120.0, 120.0),
                downbeat: 0.5,
                entry: 0.0,
                master_bpm: None,
                tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
                extra: Extra::CommentInEffect,
            },
        ];

        with_files(|files| {
            for case in cases {
                let mut songs = library();
                songs.get_mut("a").unwrap().bpm = case.bpm.0;
                songs.get_mut("a").unwrap().downbeat_sec = case.downbeat;
                songs.get_mut("b").unwrap().bpm = case.bpm.1;
                songs.get_mut("b").unwrap().downbeat_sec = case.downbeat;

                let mut saved = sample("tr_ab", "a", "b");
                saved.from.bpm = case.bpm.0;
                saved.from.downbeat_sec = case.downbeat;
                saved.to.bpm = case.bpm.1;
                saved.to.downbeat_sec = case.downbeat;
                saved.entry = case.entry;
                saved.tempo = case.tempo.clone();
                if case.extra != Extra::Stems {
                    saved.stems.clear();
                }

                let mut set = Setlist::new("t");
                set.master_bpm = case.master_bpm;
                set.insert(0, "a", "a.flac");
                set.insert(1, "b", "b.flac");
                if case.extra == Extra::SetlistFxSame {
                    set.fx.push(("riser_style".into(), "1".into()));
                }

                let store = TransitionStore::in_memory(vec![saved.clone()]);
                let compiled_before = compile_setlist(&set, &store, &songs).unwrap();
                let mut src = transition_workspace(&set, &compiled_before, 0, &songs, files.media).unwrap();
                if case.extra == Extra::CommentInEffect {
                    let commented =
                        src.replace("    ramp fader from 100%", "    ramp fader # fade A out\n      from 100%");
                    assert_ne!(commented, src, "{}: no ramp to comment", case.label);
                    src = commented;
                }
                let back = read_workspace(&src, &saved, &set.fx, &songs, files).unwrap();
                assert!(
                    Transition::parse(&back.transition.to_text()).is_ok(),
                    "{}: unparseable transition",
                    case.label
                );

                // The compiled set plays the same, and the transition reads back the same.
                let store_after = TransitionStore::in_memory(vec![back.transition.clone()]);
                let compiled_after = compile_setlist(&set, &store_after, &songs).unwrap();
                let mix_before =
                    mix_dsl::compile_script(&mix_dsl::parse_script(&compiled_before.script).unwrap(), &HashMap::new())
                        .unwrap();
                let mix_after =
                    mix_dsl::compile_script(&mix_dsl::parse_script(&compiled_after.script).unwrap(), &HashMap::new())
                        .unwrap();
                assert_eq!(mix_before.placements.len(), mix_after.placements.len(), "{}", case.label);
                assert_eq!(mix_before.automations.len(), mix_after.automations.len(), "{}", case.label);
                assert!(
                    back.transition.same_as(&saved),
                    "{}: round-trip drift:\n{}\n---\n{}",
                    case.label,
                    back.transition.to_text(),
                    saved.to_text()
                );
            }
        });
    }
}
