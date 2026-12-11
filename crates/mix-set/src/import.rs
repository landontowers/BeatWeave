//! Importing a v1 `.mix` as a setlist plus saved transitions.
//!
//! Songs are taken in order of start time, after joining back the parts of a song that was split
//! (the same song on the same deck, each part starting where the last one ended). Each overlap
//! between consecutive songs becomes a transition: `exit` is the outgoing song's beat where the
//! next song starts, `entry` the next song's cue, and `length` the overlap. Effects lying inside
//! an overlap move onto that transition, timed from its start; a negative overlap is a gap (the
//! outgoing song stops before the next comes in). Files made with Combine into file
//! (`combined/combined_….flac`) are not songs of the set: each becomes a clip of the transition
//! it plays in. Effects in a song's body, and its own `play` settings, become its track edit in
//! the setlist, and so do its loops: parts that jump back and play a stretch over. Whatever has
//! no v2 home (other jumps, three songs at once, effects outside every song) is listed in the
//! notes, never dropped silently.

use std::collections::HashMap;

use mix_dsl::ast::{TimelineStmt, TopItem};
use mix_dsl::song_edit::copy_songs;
use mix_dsl::{compile_script, parse_script};
use mix_types::{CompiledMix, PitchMode, SyncMode, TrackPlacement};

use crate::SetError;
use crate::compile::{SongInfo, SongSource};
use crate::grids::GridOverride;
use crate::setlist::{JointChoice, OUTPUT_KEYS, SetEntry, Setlist};
use crate::store::TransitionStore;
use crate::text::{self, one_line};
use crate::track_edit::{SongLoop, SongPart, loops_of_parts};
use crate::transition::{Clip, SongRef, TempoChange, TempoCurve, Transition, new_transition_id};

/// Stores clip media for any clip matching `should_keep_clip`, then saves `t` (as a fresh
/// non-default transition) or reuses an identical existing transition in `store`.
/// Returns `(transition_id, reused, clip_warnings)`.
pub fn save_or_reuse_transition(
    store: &mut TransitionStore,
    mut t: Transition,
    songs: &dyn SongSource,
    should_keep_clip: impl Fn(&str, &std::path::Path) -> bool,
) -> Result<(String, bool, Vec<String>), SetError> {
    let mut warnings = Vec::new();
    for c in &t.clips {
        if let Some(info) = songs.song(&c.hash)
            && should_keep_clip(&c.hash, &info.path)
            && let Err(e) = store.keep_media(&c.hash, &info.path)
        {
            warnings.push(format!("{}: not copied into the transitions' media folder: {e}", c.file));
        }
    }
    if let Some(same) = store.find_same(&t) {
        return Ok((same.id.clone(), true, warnings));
    }
    t.id = String::new();
    t.revision = 0;
    t.is_default = false;
    let id = store.save(t)?;
    Ok((id, false, warnings))
}

/// A song the caller found for a track declaration: its fingerprint and the library's facts
/// (the analysed grid, the real path and the duration).
#[derive(Debug, Clone)]
pub struct FoundSong {
    pub hash: String,
    pub info: SongInfo,
}

#[derive(Debug, Clone)]
pub struct Imported {
    /// Each joint with a transition pins it by id.
    pub setlist: Setlist,
    /// The transitions, in setlist order, with fresh ids, not yet saved.
    pub transitions: Vec<Transition>,
    /// Songs whose grid in the `.mix` differs from the library's: `(hash, the .mix's grid)`.
    pub grids: Vec<(String, GridOverride)>,
    /// What could not be carried over, in words.
    pub notes: Vec<String>,
    /// For each transition, whether the tempo moved in it. When it didn't, its `tempo` is only
    /// a default (the whole transition), not something the `.mix` said.
    pub tempo_moves: Vec<bool>,
    /// Songs (by index) whose parts jump in a way that is no loop, and what is done instead.
    /// [`import_mix`] puts them in `notes`.
    pub jump_notes: Vec<(usize, String)>,
}

/// Where effects may sit: inside a transition, give or take this many beats.
const SLACK: f64 = 0.25;
const EPS: f64 = 0.01;
/// How far apart (in beats) a part may start from where the last part of the same song ended
/// and still be joined to it: v1 split points are not always exact.
const JOIN: f64 = 0.5;

/// Settings in a v1 `set { }` block that the setlist compiler sets itself.
const COMPILER_KEYS: &[&str] = &["initial_bpm", "tempo_mode", "default_pitch_mode", "deck_count"];

/// One song of the v1 set: its parts, in order.
struct Song<'a> {
    parts: Vec<&'a TrackPlacement>,
}

/// How a song's parts play its own beats.
enum Jumps {
    /// Straight through, or over loops.
    Loops(Vec<SongLoop>),
    /// Some other way: it is taken to play straight through.
    Other(String),
}

impl Song<'_> {
    fn first(&self) -> &TrackPlacement {
        self.parts[0]
    }
    fn start(&self) -> f64 {
        self.first().set_start_beat
    }
    fn cue(&self) -> f64 {
        self.first().track_cue_in_beat
    }
    fn end(&self) -> f64 {
        let last = self.parts[self.parts.len() - 1];
        last.set_start_beat + last.duration_beats
    }
    fn jumps(&self) -> Jumps {
        let parts: Vec<SongPart> = self
            .parts
            .iter()
            .map(|p| SongPart { start: p.set_start_beat, cue: p.track_cue_in_beat, duration: p.duration_beats })
            .collect();
        match loops_of_parts(&parts) {
            Ok(loops) => Jumps::Loops(loops),
            Err(why) => Jumps::Other(why),
        }
    }
    /// The song's beat at mix beat `m`: in the part playing there (over loops), else playing
    /// straight through from its first part.
    fn beat_at(&self, m: f64) -> f64 {
        if let Jumps::Loops(_) = self.jumps()
            && let Some(p) = self.parts.iter().rev().find(|p| p.set_start_beat <= m + EPS)
        {
            return p.track_cue_in_beat + (m - p.set_start_beat);
        }
        self.cue() + (m - self.start())
    }
}

fn file_name(info: &SongInfo) -> String {
    info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn title(file: &str) -> &str {
    file.rsplit_once('.').map_or(file, |(s, _)| s)
}

/// Whether a track's file was made with Combine into file (`combined/combined_….flac`): extra
/// audio in a transition (a clip), not a song of the set.
pub fn is_rendered(path: &str) -> bool {
    let p = std::path::Path::new(path);
    p.parent().and_then(|d| d.file_name()).is_some_and(|d| d == "combined")
        && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("combined_"))
}

/// The clip a placement plays, with `t = 0` at mix beat `zero`: its effects (those in its block
/// and deck effects lying inside it) moved onto `t`, and its `play` settings.
#[allow(clippy::too_many_arguments)]
pub(crate) fn clip_from_placement(
    src: &str,
    mix: &CompiledMix,
    p: &TrackPlacement,
    zero: f64,
    file: String,
    hash: String,
    bpm: f64,
    downbeat_sec: f64,
) -> Result<Clip, SetError> {
    let start = p.set_start_beat - zero;
    let copied = copy_songs(src, mix, &[p.id]).map_err(|e| SetError::from_dsl(src, 0, e))?;
    let effects = match copied.first() {
        Some(c) => {
            text::play_effects(&c.play_text)?.into_iter().map(|e| e.shift(start - p.track_cue_in_beat)).collect()
        }
        None => Vec::new(),
    };
    let mut props = vec![(
        "pitch_mode".to_string(),
        if p.pitch_mode == PitchMode::VinylWarp { "vinyl_warp" } else { "key_lock" }.to_string(),
    )];
    if p.sync_mode == SyncMode::FreeRun {
        props.push(("sync_mode".into(), "free_run".into()));
    }
    if p.gain_trim_db.abs() > 1e-9 {
        props.push(("gain_trim".into(), format!("{:.2}", p.gain_trim_db)));
    }
    if let Some(bpm) = p.target_bpm {
        props.push(("target_bpm".into(), format!("{bpm:.3}")));
    }
    Ok(Clip {
        file,
        hash,
        bpm,
        downbeat_sec,
        start,
        cue: p.track_cue_in_beat,
        duration: p.duration_beats,
        props,
        effects,
    })
}

/// Looks up a track by its declared path and hash: see [`import_mix`].
pub type FindSong<'a> = dyn FnMut(&str, Option<&str>) -> Result<FoundSong, String> + 'a;

/// Converts a v1 script. `find` looks up each track by the path the script declares (relative
/// paths as written) and the `hash` it declares, if any.
pub fn import_mix(src: &str, name: &str, find: &mut FindSong) -> Result<Imported, SetError> {
    let mut imported = import_with_clips(src, name, find, Vec::new(), &|_, _| false)?;
    imported.notes.extend(std::mem::take(&mut imported.jump_notes).into_iter().map(|(_, n)| n));
    Ok(imported)
}

/// [`import_mix`], with `given` clips put in the transitions before their effects are gathered,
/// so effects over them are kept: `(joint, clip)`, the clip timed from where that joint's second
/// song comes in. Song `i`'s effect `e` (on the song's grid) for which `in_body(i, e)` holds goes
/// to its track edit even when it lies inside a transition.
pub(crate) fn import_with_clips(
    src: &str,
    name: &str,
    find: &mut FindSong,
    given: Vec<(usize, Clip)>,
    in_body: &dyn Fn(usize, &mix_types::EffectStmt) -> bool,
) -> Result<Imported, SetError> {
    let ast = parse_script(src).map_err(|e| SetError::from_dsl(src, 0, e))?;
    let mix = compile_script(&ast, &HashMap::new()).map_err(|e| SetError::from_dsl(src, 0, e))?;
    let mut notes = Vec::new();

    // Track declarations: the grid the mix plays each song on.
    let mut decls = HashMap::new();
    let mut fx = Vec::new();
    let mut output = Vec::new();
    for item in &ast.items {
        match &item.node {
            TopItem::Track(d) => {
                let num =
                    |key: &str| text::prop(&d.props, key).and_then(|a| text::number(&a.value.node)).map(|(n, _)| n);
                let hash = text::prop(&d.props, "hash").and_then(|a| match &a.value.node {
                    mix_dsl::ast::Expr::StringLit(s) => Some(s.clone()),
                    _ => None,
                });
                decls.insert(d.id.clone(), (d.path.clone(), hash, num("bpm"), num("downbeat")));
            }
            TopItem::Set(props) => {
                for a in props.iter().filter(|a| !COMPILER_KEYS.contains(&a.key.as_str())) {
                    let value = src[a.value.span.start..a.value.span.end].to_string();
                    if OUTPUT_KEYS.contains(&a.key.as_str()) {
                        output.push((a.key.clone(), value));
                    } else {
                        fx.push((a.key.clone(), value));
                    }
                }
            }
            TopItem::Timeline(stmts) => {
                for s in stmts {
                    // A tempo change while two songs overlap is read from the tempo map, into
                    // that transition's tempo change.
                    let tempo = match &s.node {
                        TimelineStmt::Ramp(r) => matches!(r.target, mix_dsl::ast::TargetExpr::Tempo),
                        TimelineStmt::SetParam(p) => matches!(p.target, mix_dsl::ast::TargetExpr::Tempo),
                        _ => false,
                    } && in_an_overlap(&src[s.span.start..s.span.end], &mix.placements);
                    if !tempo
                        && !matches!(s.node, TimelineStmt::Play(_))
                        && !adopted_by_a_song(&src[s.span.start..s.span.end], &mix.placements)
                    {
                        notes.push(format!(
                            "not imported (outside every song): `{}`",
                            one_line(&src[s.span.start..s.span.end])
                        ));
                    }
                }
            }
            TopItem::Preset(_) | TopItem::Template(_) => {}
        }
    }

    // Songs: split parts joined back together. Rendered files are clips, placed later.
    let rendered = |p: &TrackPlacement| decls.get(&p.track_id).is_some_and(|(path, ..)| is_rendered(path));
    let mut placements: Vec<&TrackPlacement> = mix.placements.iter().collect();
    placements.sort_by(|a, b| a.set_start_beat.total_cmp(&b.set_start_beat).then(a.id.cmp(&b.id)));
    let (clip_parts, placements): (Vec<&TrackPlacement>, Vec<&TrackPlacement>) =
        placements.into_iter().partition(|p| rendered(p));
    let mut songs: Vec<Song> = Vec::new();
    for p in placements {
        let joins = songs.iter_mut().rev().find(|s| {
            s.first().track_id == p.track_id && s.first().deck == p.deck && (s.end() - p.set_start_beat).abs() < JOIN
        });
        match joins {
            Some(song) => song.parts.push(p),
            None => songs.push(Song { parts: vec![p] }),
        }
    }
    if songs.is_empty() {
        return Err(SetError::Invalid("the mix plays no songs".into()));
    }

    // Find every song, and the grid the mix uses for it.
    let mut found: HashMap<String, (FoundSong, f64, f64)> = HashMap::new();
    let mut grids = Vec::new();
    for s in &songs {
        let id = &s.first().track_id;
        if found.contains_key(id) {
            continue;
        }
        let (path, hash, bpm, downbeat) =
            decls.get(id).cloned().ok_or_else(|| SetError::Invalid(format!("track `{id}` is not declared")))?;
        let song =
            find(&path, hash.as_deref()).map_err(|e| SetError::Invalid(format!("track `{id}` (\"{path}\"): {e}")))?;
        let bpm = bpm.unwrap_or(song.info.bpm);
        let downbeat = downbeat.unwrap_or(song.info.downbeat_sec);
        if (bpm - song.info.bpm).abs() > 0.01 || (downbeat - song.info.downbeat_sec).abs() > 0.005 {
            let grid = GridOverride { file: file_name(&song.info), bpm, downbeat_sec: downbeat };
            grid.check().map_err(|e| SetError::Invalid(format!("track `{id}`: {e}")))?;
            grids.push((song.hash.clone(), grid));
        }
        found.insert(id.clone(), (song, bpm, downbeat));
    }
    let song_of = |s: &Song| &found[&s.first().track_id];
    let file_of = |s: &Song| file_name(&song_of(s).0.info);

    let mut jump_notes = Vec::new();
    let loops: Vec<Vec<SongLoop>> = songs
        .iter()
        .enumerate()
        .map(|(i, s)| match s.jumps() {
            Jumps::Loops(loops) => loops,
            Jumps::Other(why) => {
                jump_notes.push((i, format!("{}: {why}, which is not kept; it plays straight through", file_of(s))));
                Vec::new()
            }
        })
        .collect();

    // The joints.
    let n = songs.len();
    let mut transitions = Vec::new();
    let mut tempo_moves = Vec::new();
    for i in 0..n - 1 {
        let (a, b) = (&songs[i], &songs[i + 1]);
        let at = b.start();
        // The overlap; negative when A stops before B comes in (a gap, kept as it is).
        let length = a.end().min(b.end()) - at;
        if let Some(c) = songs.get(i + 2)
            && c.start() < a.end() - EPS
        {
            notes.push(format!("{}, {} and {} play at once: only pairs are kept", file_of(a), file_of(b), file_of(c)));
        }
        // In an overlap the tempo moves while both songs play. After a gap it may move while
        // neither does (v1's auto tempo ramps across the gap): that is kept as a tempo change
        // before B comes in, at negative beats, so B still starts when the mix had it start.
        let tempo = if length < 0.0 {
            tempo_change(&mix.tempo_map, at + length, -length).map(|t| TempoChange {
                start: t.start + length,
                end: t.end + length,
                curve: t.curve,
            })
        } else {
            tempo_change(&mix.tempo_map, at, length)
        };
        tempo_moves.push(tempo.is_some());
        let tempo = tempo.unwrap_or(TempoChange { start: 0.0, end: length.max(0.0), curve: TempoCurve::SCurve });
        let song_ref = |s: &Song| {
            let (song, bpm, downbeat) = song_of(s);
            SongRef { hash: song.hash.clone(), file: file_name(&song.info), bpm: *bpm, downbeat_sec: *downbeat }
        };
        transitions.push(Transition {
            id: new_transition_id(),
            name: format!("{} into {}", title(&file_of(a)), title(&file_of(b))),
            revision: 1,
            is_default: false,
            from: song_ref(a),
            to: song_ref(b),
            exit: a.beat_at(at),
            entry: b.cue(),
            length,
            tempo,
            fx: Vec::new(),
            from_effects: Vec::new(),
            to_effects: Vec::new(),
            stems: Vec::new(),
            clips: Vec::new(),
        });
    }

    // Clips the caller found (the editor's decks C and on) go to the joints it says.
    for (j, c) in given {
        match transitions.get_mut(j) {
            Some(t) => t.clips.push(c),
            None => notes.push(format!("{}: not imported (there is no transition {} to put it in)", c.file, j + 1)),
        }
    }
    // Each rendered file goes to the transition it plays in (or nearest to).
    for p in clip_parts {
        let (path, hash, bpm, downbeat) = decls[&p.track_id].clone();
        let file =
            std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
        let window = |j: usize| {
            let at = songs[j + 1].start();
            (at + transitions[j].length.min(0.0), at + transitions[j].length.max(0.0))
        };
        let (from, to) = (p.set_start_beat, p.set_start_beat + p.duration_beats);
        let gap = |j: usize| {
            let (lo, hi) = window(j);
            (lo - to).max(from - hi).max(0.0)
        };
        let Some(j) = (0..transitions.len()).min_by(|&x, &y| gap(x).total_cmp(&gap(y))) else {
            notes.push(format!("{file}: not imported (a set of one song has no transition to put it in)"));
            continue;
        };
        let song = match find(&path, hash.as_deref()) {
            Ok(song) => song,
            Err(e) => {
                notes.push(format!("{file}: not imported: {e}"));
                continue;
            }
        };
        let bpm = bpm.unwrap_or(song.info.bpm);
        let downbeat = downbeat.unwrap_or(song.info.downbeat_sec);
        let zero = songs[j + 1].start();
        transitions[j].clips.push(clip_from_placement(src, &mix, p, zero, file, song.hash, bpm, downbeat)?);
    }

    // Each song's effects go to the transition they lie in, or else to its track edit.
    let mut body_effects: Vec<Vec<mix_types::EffectStmt>> = vec![Vec::new(); n];
    for (i, s) in songs.iter().enumerate() {
        let ids: Vec<u64> = s.parts.iter().map(|p| p.id).collect();
        let mut effects = Vec::new();
        for copied in copy_songs(src, &mix, &ids).map_err(|e| SetError::from_dsl(src, 0, e))? {
            for e in text::play_effects(&copied.play_text)? {
                if !effects.contains(&e) {
                    effects.push(e);
                }
            }
        }
        for e in effects {
            let Some(range) = e.time_range() else {
                notes.push(format!("{}: not imported (no time): `{e}`", file_of(s)));
                continue;
            };
            if matches!(e, mix_types::EffectStmt::UsePreset { .. }) {
                notes.push(format!("{}: presets are not carried into transitions yet: `{e}`", file_of(s)));
                continue;
            }
            // A transition's window: its overlap (or gap) and its clips.
            let inside = |base: f64, t: &Transition| {
                let (lo, hi) = t.reach();
                range.0 >= base + lo - SLACK && range.1 <= base + hi + SLACK
            };
            let incoming = i.checked_sub(1).filter(|&j| inside(transitions[j].entry, &transitions[j]));
            let outgoing = (i + 1 < n).then_some(i).filter(|&j| inside(transitions[j].exit, &transitions[j]));
            if in_body(i, &e) {
                body_effects[i].push(e);
            } else if let Some(j) = incoming {
                let shifted = e.shift(-transitions[j].entry);
                transitions[j].to_effects.push(shifted);
            } else if let Some(j) = outgoing {
                let shifted = e.shift(-transitions[j].exit);
                transitions[j].from_effects.push(shifted);
            } else {
                body_effects[i].push(e);
            }
        }
    }

    // Body tempos: the tempo midway through each song's body.
    let bodies: Vec<f64> = (0..n)
        .map(|i| {
            let from = if i == 0 { songs[0].start() } else { songs[i].start() + transitions[i - 1].length.max(0.0) };
            let to = if i + 1 < n { songs[i + 1].start() } else { songs[i].end() };
            mix.tempo_map.bpm_at_beat((from + to.max(from)) / 2.0)
        })
        .collect();
    let one_tempo = bodies.iter().all(|b| (b - bodies[0]).abs() < 0.01);

    let mut setlist = Setlist::new(name);
    setlist.master_bpm = one_tempo.then_some(bodies[0]);
    setlist.start = Some(songs[0].cue()).filter(|c| c.abs() > 1e-4);
    setlist.fx = fx;
    setlist.output = output;
    for (i, ((s, effects), loops)) in songs.iter().zip(body_effects).zip(loops).enumerate() {
        // Its own `play` settings, where they differ from how a setlist plays a song.
        let mut props = Vec::new();
        if s.first().gain_trim_db.abs() > 1e-9 {
            props.push(("gain_trim".to_string(), format!("{:.2}", s.first().gain_trim_db)));
        }
        if s.first().pitch_mode == PitchMode::VinylWarp {
            props.push(("pitch_mode".to_string(), "vinyl_warp".to_string()));
        }
        setlist.entries.push(SetEntry {
            edit: crate::TrackEdit { props, effects, loops, ..crate::TrackEdit::default() },
            uid: i as u64 + 1,
            hash: song_of(s).0.hash.clone(),
            file: file_of(s),
            bpm: (!one_tempo).then_some(bodies[i]),
            out: transitions.get(i).map_or(JointChoice::Resolve, |t| JointChoice::Transition(t.id.clone())),
        });
    }
    Ok(Imported { setlist, transitions, grids, notes, tempo_moves, jump_notes })
}

/// When, within `[at, at + length]`, the tempo moves: the span of the tempo map's ramps there,
/// or the beat of a step from one steady tempo to another (a cut). `None` when the tempo doesn't
/// move there at all.
fn tempo_change(map: &mix_types::TempoMap, at: f64, length: f64) -> Option<TempoChange> {
    let mut span: Option<(f64, f64, TempoCurve)> = None;
    for pair in map.segments().windows(2) {
        let (prev, next) = (&pair[0], &pair[1]);
        let step = (prev.end_bpm - next.start_bpm).abs() > 1e-6;
        if step && next.start_beat > at - 1e-6 && next.start_beat < at + length + 1e-6 {
            let t = (next.start_beat - at).clamp(0.0, length);
            span = Some(match span {
                None => (t, t, TempoCurve::SCurve),
                Some((l, h, c)) => (l.min(t), h.max(t), c),
            });
        }
    }
    for seg in map.segments() {
        let seg_end = seg.end_beat.unwrap_or(f64::INFINITY);
        let ramps = (seg.start_bpm - seg.end_bpm).abs() > 1e-6;
        if !ramps || seg_end <= at + 1e-6 || seg.start_beat >= at + length - 1e-6 {
            continue;
        }
        let curve = match seg.curve {
            mix_types::TempoCurveKind::Linear => TempoCurve::Linear,
            _ => TempoCurve::SCurve,
        };
        let (lo, hi) = ((seg.start_beat - at).max(0.0), (seg_end - at).min(length));
        span = Some(match span {
            None => (lo, hi, curve),
            Some((l, h, c)) => (l.min(lo), h.max(hi), c),
        });
    }
    span.map(|(start, end, curve)| TempoChange { start, end, curve })
}

/// Whether `copy_songs` takes this top-level statement into a song: a deck effect lying wholly
/// inside a song on that deck.
fn adopted_by_a_song(stmt: &str, placements: &[TrackPlacement]) -> bool {
    let Some(deck) = stmt.split("deck[").nth(1).and_then(|r| r.split(']').next()) else { return false };
    let Ok(parsed) = mix_dsl::parse_effect_stmt(stmt) else { return false };
    let Some((lo, hi)) = parsed.time_range() else { return false };
    placements
        .iter()
        .any(|p| p.deck == deck && lo >= p.set_start_beat - 1e-6 && hi <= p.set_start_beat + p.duration_beats + 1e-6)
}

/// Whether all of statement `stmt`'s times fall where two songs on decks A and B overlap.
fn in_an_overlap(stmt: &str, placements: &[TrackPlacement]) -> bool {
    let Ok(parsed) = mix_dsl::parse_effect_stmt(stmt) else { return false };
    let Some((lo, hi)) = parsed.time_range() else { return false };
    let songs = || placements.iter().filter(|p| p.deck == "A" || p.deck == "B");
    songs().any(|a| {
        songs().any(|b| {
            a.deck != b.deck
                && b.set_start_beat >= a.set_start_beat
                && lo >= b.set_start_beat - 1e-6
                && hi <= a.set_start_beat + a.duration_beats + 1e-6
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const MIX: &str = r#"
set {
  sample_rate = 44100
  initial_bpm = 124
  tempo_mode = auto_crossfade
  riser_style = 2
}
track a "music/a.flac" { bpm = 124 downbeat = 0.5s }
track b "music/b.flac" { bpm = 126 downbeat = 0.2s }
track c "music/c.flac" { bpm = 128 }
timeline {
  play a on deck A at 0b {
    cue_in = 0b
    duration = 96b
    set eq.high = 50% at 8b
    ramp fader from 100% at 80b to 0% at 96b curve s_curve
  }
  play b on deck B at 64b {
    cue_in = -4b
    duration = 60b
    target_bpm = 126
    ramp fader from 0% at -4b to 100% at 12b
  }
  play b on deck B at 124b {
    cue_in = 56b
    duration = 100b
    target_bpm = 126
  }
  play c on deck A at 240b {
    cue_in = 0b
    duration = 64b
  }
  set crossfader = 50% at 10b
}
"#;

    fn find(path: &str, _hash: Option<&str>) -> Result<FoundSong, String> {
        let h = path.trim_start_matches("music/").trim_end_matches(".flac").to_string();
        Ok(FoundSong {
            hash: h.clone(),
            info: SongInfo {
                path: PathBuf::from(format!("/lib/{h}.flac")),
                bpm: 124.0,
                downbeat_sec: 0.5,
                duration_sec: 120.0,
            },
        })
    }

    #[test]
    fn a_combined_file_becomes_a_clip_of_the_transition_it_plays_in() {
        let src = r#"
track a "music/a.flac" { bpm = 124 downbeat = 0.5s }
track r "combined/combined_a_b.flac" { bpm = 124 downbeat = 0s lufs = -14.00 }
track b "music/b.flac" { bpm = 124 downbeat = 0.5s }
timeline {
  play a on deck A at 0b {
    cue_in = 0b
    duration = 96b
    ramp fader from 100% at 80b to 0% at 96b
  }
  play r on deck B at 80b {
    cue_in = 0b
    duration = 24b
    set eq.low = 0% at 4b
  }
  play b on deck A at 104b { cue_in = 0b duration = 64b }
}
"#;
        let imported = import_mix(src, "imported", &mut find).unwrap();
        let order: Vec<&str> = imported.setlist.entries.iter().map(|e| e.hash.as_str()).collect();
        assert_eq!(order, vec!["a", "b"], "the rendered file is not a song of the set");
        let t = &imported.transitions[0];
        assert_eq!(t.length, -8.0, "a stops 8 beats before b comes in");
        assert_eq!(t.clips.len(), 1);
        let c = &t.clips[0];
        assert_eq!((c.file.as_str(), c.start, c.cue, c.duration), ("combined_a_b.flac", -24.0, 0.0, 24.0));
        assert_eq!(c.effects.iter().map(ToString::to_string).collect::<Vec<_>>(), vec!["set eq.low = 0% at -20b"]);
        // a's fade lies over the clip, before the gap: it is part of the transition.
        assert_eq!(
            t.from_effects.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec!["ramp fader from 100% at -24b to 0% at -8b"]
        );
        assert!(imported.notes.is_empty(), "{:?}", imported.notes);
        assert!(t.problems().is_empty(), "{:?}", t.problems());
    }

    #[test]
    fn overlaps_become_transitions_and_the_rest_is_reported() {
        let imported = import_mix(MIX, "imported", &mut find).unwrap();
        let set = &imported.setlist;
        let order: Vec<&str> = set.entries.iter().map(|e| e.hash.as_str()).collect();
        assert_eq!(order, vec!["a", "b", "c"], "b's two parts are one song");
        assert_eq!(set.fx, vec![("riser_style".to_string(), "2".to_string())]);
        assert_eq!(set.output, vec![("sample_rate".to_string(), "44100".to_string())]);
        // The tempo ramps across the whole overlap, as v1's automatic ramp did.
        let tempo = &imported.transitions[0].tempo;
        assert_eq!((tempo.start, tempo.end), (0.0, 32.0));

        let ab = &imported.transitions[0];
        assert_eq!((ab.exit, ab.entry, ab.length), (64.0, -4.0, 32.0));
        assert_eq!(
            ab.from_effects.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec!["ramp fader from 100% at 16b to 0% at 32b curve s_curve"]
        );
        assert_eq!(
            ab.to_effects.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec!["ramp fader from 0% at 0b to 100% at 16b"]
        );
        // b stops at mix beat 224, c comes in at 240: a 16-beat gap, kept.
        let bc = &imported.transitions[1];
        assert_eq!((bc.exit, bc.length), (172.0, -16.0));
        assert_eq!(set.entries[0].out, JointChoice::Transition(ab.id.clone()));

        let notes = imported.notes.join("\n");
        // a's effect in its body is kept as its track edit, on its own grid.
        assert!(!notes.contains("eq.high"), "{notes}");
        assert_eq!(
            set.entries[0].edit.effects.iter().map(ToString::to_string).collect::<Vec<_>>(),
            vec!["set eq.high = 50% at 8b"]
        );
        assert!(set.entries[1].edit.is_empty() && set.entries[2].edit.is_empty());
        assert!(notes.contains("set crossfader = 50% at 10b"), "{notes}");
        // b's grid differs from the library's; c declared only its bpm.
        let fixed: Vec<(&str, f64, f64)> =
            imported.grids.iter().map(|(h, g)| (h.as_str(), g.bpm, g.downbeat_sec)).collect();
        assert_eq!(fixed, vec![("b", 126.0, 0.2), ("c", 128.0, 0.5)]);
        // Tempo: 124 for a, 126 for b (target_bpm), 124 for c (initial).
        let bpms: Vec<Option<f64>> = set.entries.iter().map(|e| e.bpm.map(|b| (b * 100.0).round() / 100.0)).collect();
        assert_eq!(bpms, vec![Some(124.0), Some(126.0), Some(124.0)]);
        for t in &imported.transitions {
            assert!(t.problems().is_empty(), "{:?}", t.problems());
        }
    }

    #[test]
    fn an_imported_mix_places_its_songs_and_tempo_where_the_mix_did() {
        let combined = r#"
track a "music/a.flac" { bpm = 124 downbeat = 0.5s }
track r "combined/combined_a_b.flac" { bpm = 124 downbeat = 0s lufs = -14.00 }
track b "music/b.flac" { bpm = 124 downbeat = 0.5s }
timeline {
  play a on deck A at 0b {
    cue_in = 0b
    duration = 96b
    ramp fader from 100% at 80b to 0% at 96b
  }
  play r on deck B at 80b {
    cue_in = 0b
    duration = 24b
    set eq.low = 0% at 4b
  }
  play b on deck A at 104b { cue_in = 0b duration = 64b }
}
"#;

        let mut cases = vec![("MIX", MIX.to_string()), ("COMBINED", combined.to_string())];
        // Real sets, where this machine has them: `examples/` is the user's own music and mixes,
        // so it is not in the repository (and not in CI).
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
        for (label, file) in [("first.mix", "first.mix"), ("TechHouse", "TechHouseSpotifyMix.mix")] {
            match std::fs::read_to_string(examples.join(file)) {
                Ok(src) => cases.push((label, src)),
                Err(_) => eprintln!("skipping {file}: not in examples/ on this machine"),
            }
        }
        for (label, src) in &cases {
            let (label, src) = (*label, src.as_str());
            let v1 = mix_dsl::compile_script(&mix_dsl::parse_script(src).unwrap(), &HashMap::new()).unwrap();
            let mut finder = |path: &str, _hash: Option<&str>| -> Result<FoundSong, String> {
                let name = std::path::Path::new(path).file_name().and_then(|s| s.to_str()).unwrap_or(path);
                let hash = name.trim_end_matches(".flac").to_string();
                let track = v1.tracks.values().find(|t| t.path.to_string_lossy() == path);
                Ok(FoundSong {
                    hash,
                    info: SongInfo {
                        path: PathBuf::from(path),
                        bpm: track.map_or(124.0, |t| t.beatgrid.bpm),
                        downbeat_sec: track.map_or(0.0, |t| t.beatgrid.first_downbeat_sec),
                        duration_sec: 600.0,
                    },
                })
            };
            let imported = import_mix(src, label, &mut finder).unwrap();
            let mut songs = HashMap::new();
            for entry in &imported.setlist.entries {
                let grid = imported.grids.iter().find(|(h, _)| h == &entry.hash).map(|(_, g)| g);
                let matching_track = v1
                    .tracks
                    .values()
                    .find(|t| t.path.file_name().and_then(|s| s.to_str()).is_some_and(|n| n == entry.file));
                songs.insert(
                    entry.hash.clone(),
                    SongInfo {
                        path: PathBuf::from(&entry.file),
                        bpm: grid.map(|g| g.bpm).or_else(|| matching_track.map(|t| t.beatgrid.bpm)).unwrap_or(124.0),
                        downbeat_sec: grid
                            .map(|g| g.downbeat_sec)
                            .or_else(|| matching_track.map(|t| t.beatgrid.first_downbeat_sec))
                            .unwrap_or(0.0),
                        duration_sec: 600.0,
                    },
                );
            }
            let store = crate::store::TransitionStore::in_memory(imported.transitions.clone());
            let compiled = crate::compile::compile_setlist(&imported.setlist, &store, &songs).unwrap();
            let v2 =
                mix_dsl::compile_script(&mix_dsl::parse_script(&compiled.script).unwrap(), &HashMap::new()).unwrap();

            let strict_timings = label != "TechHouse";
            // The in-repo mixes are exact: each song starts within 5 ms of where the v1 mix
            // put it. The user's own sets (`examples/`) are only checked for containment.
            let exact = label == "MIX" || label == "COMBINED";
            const EXACT_SEC: f64 = 0.005;
            let v1_t0 = v1
                .placements
                .iter()
                .map(|p| v1.tempo_map.beat_to_seconds(p.set_start_beat))
                .fold(f64::INFINITY, f64::min);
            for p in v1.placements.iter().filter(|p| {
                v1.tracks.get(&p.track_id).is_some_and(|t| {
                    let s = t.path.to_string_lossy();
                    !s.contains("combined/combined_") && !s.contains("bounce_")
                })
            }) {
                let p_file =
                    v1.tracks.get(&p.track_id).and_then(|t| t.path.file_name()).and_then(|s| s.to_str()).unwrap_or("");
                let p_start_sec = v1.tempo_map.beat_to_seconds(p.set_start_beat);
                let p_end_sec = v1.tempo_map.beat_to_seconds(p.set_start_beat + p.duration_beats);
                let rel_start = p_start_sec - v1_t0;
                let rel_end = p_end_sec - v1_t0;
                // A later part of a split song (it carries on where an earlier part of the same
                // track ends) is joined to that part on import: it starts inside it.
                let continues = v1.placements.iter().any(|o| {
                    o.id != p.id
                        && o.track_id == p.track_id
                        && (o.set_start_beat + o.duration_beats - p.set_start_beat).abs() < 1e-6
                });
                let match_v2 = v2.placements.iter().find(|q| {
                    let q_file = v2
                        .tracks
                        .get(&q.track_id)
                        .and_then(|t| t.path.file_name())
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    let q_start_sec = v2.tempo_map.beat_to_seconds(q.set_start_beat);
                    let q_end_sec = v2.tempo_map.beat_to_seconds(q.set_start_beat + q.duration_beats);
                    if q_file != p_file {
                        return false;
                    }
                    if exact {
                        let starts = if continues {
                            q_start_sec <= rel_start + EXACT_SEC
                        } else {
                            (q_start_sec - rel_start).abs() <= EXACT_SEC
                        };
                        starts && q_end_sec >= rel_end - EXACT_SEC
                    } else if strict_timings {
                        q_start_sec <= rel_start + 0.05 && q_end_sec >= rel_end - 0.05
                    } else {
                        q_start_sec < rel_end && rel_start < q_end_sec
                    }
                });
                let Some(q) = match_v2 else {
                    // Repeated loop slices dropped on import must be surfaced in `imported.notes`.
                    assert!(
                        !exact && !strict_timings && !imported.notes.is_empty(),
                        "{label}: placement '{}' [{rel_start:.3}s..{rel_end:.3}s] missing from imported setlist",
                        p.track_id,
                    );
                    continue;
                };
                if strict_timings {
                    let mid_v1_beat = p.set_start_beat + p.duration_beats * 0.5;
                    let overlapped = v1.placements.iter().any(|o| {
                        o.id != p.id
                            && mid_v1_beat >= o.set_start_beat
                            && mid_v1_beat <= o.set_start_beat + o.duration_beats
                    });
                    if !overlapped {
                        let bpm_v1 = v1.tempo_map.bpm_at_beat(mid_v1_beat);
                        let mid_v2_beat = q.set_start_beat + q.duration_beats * 0.5;
                        let bpm_v2 = v2.tempo_map.bpm_at_beat(mid_v2_beat);
                        assert!(
                            (bpm_v1 - bpm_v2).abs() < 0.2,
                            "{label}: body tempo mismatch for '{}': v1={bpm_v1} vs v2={bpm_v2}",
                            p.track_id
                        );
                    }
                }
            }
        }
    }
}
