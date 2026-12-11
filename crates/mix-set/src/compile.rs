//! The setlist compiler: a setlist plus the library's transitions becomes an ordinary v1 `.mix`
//! script, so the v1 compiler, renderer and DSP play it unchanged.
//!
//! Every song plays straight through from where the transition into it leaves it to where the
//! transition out of it begins. Positions follow from the transitions alone:
//!
//! ```text
//! song 0 starts at mix beat 0, at its own beat `start` (cue c₀)
//! joint i (song i into song i+1) is at  J_i = s_i + exit_i − c_i
//! song i+1 starts at s_{i+1} = J_i, at its own beat c_{i+1} = entry_i
//! song i lasts exit_i + length_i − c_i beats (the last song: to its end)
//! ```
//!
//! Songs alternate between decks A and B, so two songs never share a deck while they overlap.
//! A transition's extra clips play on decks C, D and on, a deck for each clip that overlaps
//! another.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use mix_types::FxDefaults;

use crate::SetError;
use crate::setlist::{JointChoice, Setlist};
use crate::store::TransitionStore;
use crate::text::{fmt_beats, quote};
use crate::track_edit::{SongLoop, SongPart, TrackEdit, loops_extra, song_parts, usable_loops};
use crate::transition::{Clip, Side, SongRef, TempoChange, TempoCurve, Transition};

/// What the compiler needs to know about a song in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct SongInfo {
    pub path: PathBuf,
    pub bpm: f64,
    pub downbeat_sec: f64,
    pub duration_sec: f64,
}

impl SongInfo {
    /// The song's last beat on its own grid (beat 0 is its first downbeat).
    pub fn total_beats(&self) -> f64 {
        (self.duration_sec - self.downbeat_sec) * self.bpm / 60.0
    }

    pub fn song_ref(&self, hash: &str) -> SongRef {
        SongRef {
            hash: hash.into(),
            file: self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            bpm: self.bpm,
            downbeat_sec: self.downbeat_sec,
        }
    }
}

/// Finds songs by content fingerprint.
pub trait SongSource {
    fn song(&self, hash: &str) -> Option<SongInfo>;
}

impl SongSource for HashMap<String, SongInfo> {
    fn song(&self, hash: &str) -> Option<SongInfo> {
        self.get(hash).cloned()
    }
}

/// Where a joint's transition came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JointKind {
    /// A saved transition (picked by the setlist, or the pair's default).
    Saved,
    /// The auto transition, because the pair has no saved one or the setlist asks for it.
    Auto,
    /// The auto transition, because the saved one does not fit here (see the warnings).
    Fallback,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedJoint {
    pub from_uid: u64,
    pub to_uid: u64,
    pub kind: JointKind,
    /// The transition that plays (for `Auto` and `Fallback`, the generated one).
    pub transition: Transition,
    /// Mix beat of the transition's `t = 0`.
    pub at_beat: f64,
}

/// Where a song plays in the compiled mix.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryPosition {
    pub uid: u64,
    pub deck: String,
    /// Mix beat where it starts.
    pub start_beat: f64,
    /// Its own beat at `start_beat`.
    pub cue_beat: f64,
    /// How long it plays, every pass of its loops counted.
    pub duration_beats: f64,
    /// The tempo its body plays at.
    pub bpm: f64,
    /// The loops of its track edit that play (those in its body).
    pub loops: Vec<SongLoop>,
}

impl EntryPosition {
    /// Mix beat of its own beat 0, were it to play straight through from the start: its own
    /// beats before its first loop, and its track edit's clips, are timed from here.
    pub fn zero(&self) -> f64 {
        self.start_beat - self.cue_beat
    }

    /// Its parts as it plays, timed from [`Self::zero`].
    pub fn parts(&self) -> Vec<SongPart> {
        song_parts(self.cue_beat, self.duration_beats, &self.loops)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompiledSet {
    /// A complete v1 `.mix` script.
    pub script: String,
    /// Structured mix compiled once from `script`, carrying the tempo map without re-parsing.
    pub mix: mix_types::CompiledMix,
    pub joints: Vec<ResolvedJoint>,
    pub positions: Vec<EntryPosition>,
    pub warnings: Vec<String>,
    pub total_beats: f64,
}

fn floor4(beats: f64) -> f64 {
    (beats / 4.0 + 1e-9).floor() * 4.0
}

const AUTO_MAX_LENGTH: f64 = 64.0;

/// The generated transition from `from` into `to`, starting no earlier than `in_end` (`from`'s
/// beat where the transition into it ends): up to 16 bars ending on `from`'s last whole bar,
/// with `to` entering on its first downbeat, an S-curve fader blend and a bass swap halfway.
pub fn auto_transition(from_hash: &str, from: &SongInfo, to_hash: &str, to: &SongInfo, in_end: f64) -> Transition {
    let from_end = floor4(from.total_beats());
    let room = (from_end - in_end).min(to.total_beats() / 2.0);
    let length = floor4(room.max(0.0)).min(AUTO_MAX_LENGTH);
    let exit = (from_end - length).max(in_end);
    let half = length / 2.0;
    let (from_effects, to_effects) = if length >= 4.0 {
        (
            vec![
                mix_types::EffectStmt::Ramp {
                    param: "fader".into(),
                    from_val: "100%".into(),
                    from_at: mix_types::BeatTime::abs(half),
                    legs: vec![mix_types::EffectRampLeg {
                        to_val: "0%".into(),
                        to_at: mix_types::BeatTime::abs(length),
                        curve: Some("s_curve".into()),
                    }],
                },
                mix_types::EffectStmt::Ramp {
                    param: "eq.low".into(),
                    from_val: "100%".into(),
                    from_at: mix_types::BeatTime::abs(half - 1.0),
                    legs: vec![mix_types::EffectRampLeg {
                        to_val: "0%".into(),
                        to_at: mix_types::BeatTime::abs(half + 1.0),
                        curve: None,
                    }],
                },
            ],
            vec![
                mix_types::EffectStmt::Ramp {
                    param: "fader".into(),
                    from_val: "0%".into(),
                    from_at: mix_types::BeatTime::abs(0.0),
                    legs: vec![mix_types::EffectRampLeg {
                        to_val: "100%".into(),
                        to_at: mix_types::BeatTime::abs(half),
                        curve: Some("s_curve".into()),
                    }],
                },
                mix_types::EffectStmt::Ramp {
                    param: "eq.low".into(),
                    from_val: "0%".into(),
                    from_at: mix_types::BeatTime::abs(0.0),
                    legs: vec![
                        mix_types::EffectRampLeg {
                            to_val: "0%".into(),
                            to_at: mix_types::BeatTime::abs(half - 1.0),
                            curve: None,
                        },
                        mix_types::EffectRampLeg {
                            to_val: "100%".into(),
                            to_at: mix_types::BeatTime::abs(half + 1.0),
                            curve: None,
                        },
                    ],
                },
            ],
        )
    } else {
        (Vec::new(), Vec::new())
    };
    let from_ref = from.song_ref(from_hash);
    let to_ref = to.song_ref(to_hash);
    Transition {
        id: String::new(),
        name: format!("Auto: {} into {}", from_ref.file, to_ref.file),
        revision: 0,
        is_default: false,
        from: from_ref,
        to: to_ref,
        exit,
        entry: 0.0,
        length,
        tempo: TempoChange { start: 0.0, end: length, curve: TempoCurve::SCurve },
        fx: Vec::new(),
        from_effects,
        to_effects,
        stems: Vec::new(),
        clips: Vec::new(),
    }
}

/// Effect settings a transition may set: its `fx` key, the deck parameter it drives, and the
/// value it returns to when nothing sets it.
fn fx_param(key: &str, d: &FxDefaults) -> Option<(&'static str, f64)> {
    let s = mix_types::find_fx_setting(key)?;
    s.param.map(|p| (p, (s.get)(d)))
}

/// A stem lane's effect as a deck effect: its `fader` drives the stem's level on the song's
/// deck. Other parameters cannot be set per stem.
pub(crate) fn lane_effect(
    stmt: &mix_types::EffectStmt,
    stem: mix_types::StemKind,
) -> Result<mix_types::EffectStmt, String> {
    stmt.with_stem_fader(stem)
}

/// Finds the kept copy of a clip that is not a library song, by fingerprint.
pub(crate) type MediaLookup<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

/// A clip's audio file, bpm and first downbeat (seconds).
pub(crate) type ClipAudio = (PathBuf, f64, f64);

/// Where a clip's audio is and the beat grid it plays on: the copy kept in the media folder
/// (`media`), on the grid saved with it, else the library song with its fingerprint. A copy is
/// kept only of clips that are not library songs, so it comes first: the library's lookup can
/// also find files that were merely analysed once, such as the editor's scratch renders.
pub(crate) fn clip_source(c: &Clip, songs: &dyn SongSource, media: MediaLookup) -> Option<ClipAudio> {
    match media(&c.hash) {
        Some(path) => Some((path, c.bpm, c.downbeat_sec)),
        None => songs.song(&c.hash).map(|info| (info.path, info.bpm, info.downbeat_sec)),
    }
}

/// Decks for clips playing over `spans` (mix beats, start to end): C, D and on, reusing a
/// deck once the clip on it has ended.
pub(crate) fn clip_decks(spans: &[(f64, f64)]) -> Vec<String> {
    let mut order: Vec<usize> = (0..spans.len()).collect();
    order.sort_by(|&a, &b| spans[a].0.total_cmp(&spans[b].0));
    let mut free_at: Vec<f64> = Vec::new();
    let mut decks = vec![String::new(); spans.len()];
    for i in order {
        let (start, end) = spans[i];
        let k = match free_at.iter().position(|&f| f <= start + 1e-6) {
            Some(k) => k,
            None => {
                free_at.push(0.0);
                free_at.len() - 1
            }
        };
        free_at[k] = end;
        decks[i] = clip_deck_name(k);
    }
    decks
}

/// The `k`-th clip deck: C, D, … Z, then C2, D2, ….
fn clip_deck_name(k: usize) -> String {
    let letter = (b'C' + (k % 24) as u8) as char;
    if k < 24 { letter.to_string() } else { format!("{letter}{}", k / 24 + 1) }
}

/// A clip's `play` statement: on `deck` at mix beat `at` (where `t = 0` is mix beat `zero`),
/// its effects moved onto its own grid as v1 song blocks keep them.
pub(crate) fn clip_play(id: &str, deck: &str, zero: f64, c: &Clip, key: Option<&str>) -> Result<String, SetError> {
    let mut out = format!(
        "  play {id} on deck {deck} at {} {{\n    cue_in = {}\n    duration = {}\n",
        fmt_beats(zero + c.start),
        fmt_beats(c.cue),
        fmt_beats(c.duration)
    );
    if let Some(key) = key {
        out.push_str(&format!("    key = {}\n", quote(key)));
    }
    if !c.props.iter().any(|(k, _)| k == "pitch_mode") {
        out.push_str("    pitch_mode = key_lock\n");
    }
    for (k, v) in &c.props {
        out.push_str(&format!("    {k} = {v}\n"));
    }
    for e in &c.effects {
        out.push_str(&format!("    {}\n", e.shift(c.cue - c.start)));
    }
    out.push_str("  }\n");
    Ok(out)
}

/// A song's `play` statements, one per part (`parts` timed from mix beat `zero`, see
/// [`EntryPosition::parts`]), with its track edit's settings in each, and its effects (already on
/// the song's own grid, as a `play` block keeps them) each in the part that plays its start: on
/// a loop's first pass. `uid` keys each part to the setlist entry, for playback to follow it.
pub(crate) fn song_play(
    id: &str,
    deck: &str,
    zero: f64,
    parts: &[SongPart],
    edit: &TrackEdit,
    uid: Option<u64>,
) -> String {
    let mut effects: Vec<Vec<&mix_types::EffectStmt>> = vec![Vec::new(); parts.len()];
    for e in &edit.effects {
        let k = match e.time_range() {
            Some((t, _)) => part_playing(parts, t),
            None => 0,
        };
        if let Some(list) = effects.get_mut(k) {
            list.push(e);
        }
    }
    let mut out = String::new();
    for (k, (part, effects)) in parts.iter().zip(effects).enumerate() {
        out.push_str(&format!("  play {id} on deck {deck} at {} {{\n", fmt_beats(zero + part.start)));
        if let Some(uid) = uid {
            let key = if k == 0 { format!("song:{uid}") } else { format!("song:{uid}#{}", k + 1) };
            out.push_str(&format!("    key = {}\n", quote(&key)));
        }
        out.push_str(&format!("    cue_in = {}\n    duration = {}\n", fmt_beats(part.cue), fmt_beats(part.duration)));
        out.push_str(&format!("    pitch_mode = {}\n", edit.prop("pitch_mode").unwrap_or("key_lock")));
        for (k, v) in edit.props.iter().filter(|(k, _)| k != "pitch_mode") {
            out.push_str(&format!("    {k} = {v}\n"));
        }
        for e in effects {
            out.push_str(&format!("    {e}\n"));
        }
        out.push_str("  }\n");
    }
    out
}

/// The part that plays the song's own beat `beat` (the first to, so a loop's first pass), else
/// the last part starting before it, else the first part.
fn part_playing(parts: &[SongPart], beat: f64) -> usize {
    const EPS: f64 = 1e-6;
    parts
        .iter()
        .position(|p| beat >= p.cue - EPS && beat < p.cue + p.duration - EPS)
        .or_else(|| parts.iter().rposition(|p| p.cue <= beat + EPS))
        .unwrap_or(0)
}

/// A v1 identifier for a song's track declaration.
pub(crate) fn track_id(file: &str, taken: &mut BTreeSet<String>) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut base: String =
        stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    base = base.split('_').filter(|s| !s.is_empty()).collect::<Vec<_>>().join("_");
    if base.is_empty() || !base.starts_with(|c: char| c.is_ascii_alphabetic()) {
        base = format!("song_{base}");
    }
    let id = if taken.contains(&base) {
        (2..).map(|n| format!("{base}_{n}")).find(|id| !taken.contains(id)).unwrap()
    } else {
        base
    };
    taken.insert(id.clone());
    id
}

/// Why a transition cannot play between these songs here, if it cannot.
fn misfit(t: &Transition, in_end: f64, to_total: f64) -> Option<String> {
    const EPS: f64 = 1e-6;
    // B running a little past its last beat only plays silence; v1 mixes often do, since a
    // song's audio seldom ends on a whole beat.
    const PAST_END: f64 = 4.0;
    if t.exit + EPS < in_end {
        return Some(format!(
            "it starts at {}'s beat {}, before the transition into it ends (beat {})",
            t.from.file,
            fmt_beats(t.exit),
            fmt_beats(in_end)
        ));
    }
    // Running past the end of A is fine: past its audio A plays silence, which the
    // transition's clips may fill (a transition is made for this very file, so that is meant).
    if t.entry + t.length.max(0.0) > to_total + PAST_END {
        return Some(format!("it runs past the end of {}", t.to.file));
    }
    None
}

/// Compiles a setlist into a v1 script, resolving each joint: the transition the setlist picked,
/// else the pair's default saved transition, else the auto transition. A saved transition that
/// does not fit (it would start before the previous one ends, or run past the end of the song
/// coming in) is
/// replaced by the auto transition, with a warning.
pub fn compile_setlist(
    set: &Setlist,
    store: &TransitionStore,
    songs: &dyn SongSource,
) -> Result<CompiledSet, SetError> {
    if set.entries.is_empty() {
        return Err(SetError::Invalid("the setlist has no songs".into()));
    }
    let infos: Vec<SongInfo> = set
        .entries
        .iter()
        .map(|e| {
            songs
                .song(&e.hash)
                .ok_or_else(|| SetError::Invalid(format!("{} is not in the library (fingerprint {})", e.file, e.hash)))
        })
        .collect::<Result<_, _>>()?;
    let mut warnings = Vec::new();
    for (e, info) in set.entries.iter().zip(&infos) {
        if info.bpm <= 0.0 {
            return Err(SetError::Invalid(format!("{} has no BPM in the library", e.file)));
        }
    }
    let body_bpm = |i: usize| set.entries[i].bpm.or(set.master_bpm).unwrap_or(infos[i].bpm);

    // Resolve the joints and lay the songs out.
    let mut joints = Vec::new();
    let mut positions = Vec::new();
    let mut start = 0.0;
    let mut cue = set.start.unwrap_or(0.0);
    let mut in_end = cue;
    for i in 0..set.entries.len() {
        let entry = &set.entries[i];
        let deck = if i % 2 == 0 { "A" } else { "B" };
        let total = infos[i].total_beats();
        // Its loops that lie in its body: after the transition into it, before the one out.
        let body_loops = |until: f64, warnings: &mut Vec<String>| {
            let (kept, left_out) = usable_loops(&entry.edit.loops, in_end, until);
            for l in left_out {
                warnings.push(format!(
                    "{}: its loop from beat {} to {} is left out: a loop must lie between the transitions either side, apart from the song's other loops",
                    entry.file,
                    fmt_beats(l.start),
                    fmt_beats(l.end)
                ));
            }
            kept
        };
        let Some(next) = set.entries.get(i + 1) else {
            let loops = body_loops(total, &mut warnings);
            positions.push(EntryPosition {
                uid: entry.uid,
                deck: deck.into(),
                start_beat: start,
                cue_beat: cue,
                duration_beats: (total - cue).max(0.0) + loops_extra(&loops),
                bpm: body_bpm(i),
                loops,
            });
            break;
        };
        let next_total = infos[i + 1].total_beats();
        let saved = match &entry.out {
            JointChoice::Auto => None,
            JointChoice::Transition(id) => match store.get(id) {
                Some(t) if t.is_for(&entry.hash, &next.hash) => Some(t),
                Some(_) => {
                    warnings.push(format!(
                        "transition {id} is not for {} into {}: using the default",
                        entry.file, next.file
                    ));
                    store.default_for(&entry.hash, &next.hash)
                }
                None => {
                    warnings.push(format!(
                        "transition {id} ({} into {}) is not in the library: using the default",
                        entry.file, next.file
                    ));
                    store.default_for(&entry.hash, &next.hash)
                }
            },
            JointChoice::Resolve => store.default_for(&entry.hash, &next.hash),
        };
        let (kind, transition) = match saved {
            Some(t) => match misfit(t, in_end, next_total) {
                None => (JointKind::Saved, t.clone()),
                Some(why) => {
                    warnings.push(format!("\"{}\" does not fit here ({why}): using the auto transition", t.name));
                    (JointKind::Fallback, auto_transition(&entry.hash, &infos[i], &next.hash, &infos[i + 1], in_end))
                }
            },
            None => (JointKind::Auto, auto_transition(&entry.hash, &infos[i], &next.hash, &infos[i + 1], in_end)),
        };
        if kind == JointKind::Saved {
            for (song, info) in [(&transition.from, &infos[i]), (&transition.to, &infos[i + 1])] {
                if (song.bpm - info.bpm).abs() > 0.01 || (song.downbeat_sec - info.downbeat_sec).abs() > 0.005 {
                    warnings.push(format!(
                        "\"{}\" was made on a different beat grid for {} ({:.2} BPM, downbeat {:.3}s; the library now has {:.2} BPM, {:.3}s)",
                        transition.name, song.file, song.bpm, song.downbeat_sec, info.bpm, info.downbeat_sec
                    ));
                }
            }
        }
        if kind != JointKind::Saved && transition.length < 4.0 {
            warnings.push(format!(
                "no room for a transition from {} into {}: it cuts straight over",
                entry.file, next.file
            ));
        }
        let loops = body_loops(transition.exit, &mut warnings);
        let extra = loops_extra(&loops);
        let at_beat = start + transition.exit + extra - cue;
        positions.push(EntryPosition {
            uid: entry.uid,
            deck: deck.into(),
            start_beat: start,
            cue_beat: cue,
            duration_beats: transition.exit + transition.length + extra - cue,
            bpm: body_bpm(i),
            loops,
        });
        start = at_beat;
        cue = transition.entry;
        // B's beat where the transition is over (B comes in at `entry` even after a gap).
        in_end = transition.entry + transition.length.max(0.0);
        joints.push(ResolvedJoint { from_uid: entry.uid, to_uid: next.uid, kind, transition, at_beat });
    }
    let total_beats = positions.last().map_or(0.0, |p| p.start_beat + p.duration_beats);

    let media = |hash: &str| store.media_file(hash);
    let script = write_script(set, &infos, &positions, &joints, body_bpm, (songs, &media), &mut warnings)?;
    let ast = mix_dsl::parse_script(&script).map_err(|e| SetError::from_dsl(&script, 0, e))?;
    let mix = mix_dsl::compile_script(&ast, &HashMap::new()).map_err(|e| SetError::from_dsl(&script, 0, e))?;
    Ok(CompiledSet { script, mix, joints, positions, warnings, total_beats })
}

fn write_script(
    set: &Setlist,
    infos: &[SongInfo],
    positions: &[EntryPosition],
    joints: &[ResolvedJoint],
    body_bpm: impl Fn(usize) -> f64,
    (songs, media): (&dyn SongSource, MediaLookup),
    warnings: &mut Vec<String>,
) -> Result<String, SetError> {
    let fx_defaults = FxDefaults::default();

    // The transitions' and track edits' extra clips whose audio is found, each with its source
    // and deck.
    let mut clips: Vec<(f64, &Clip, ClipAudio, String)> = Vec::new();
    // The joint each clip belongs to, by index into `clips`: `None` for a track edit's.
    let mut clip_joint: Vec<Option<usize>> = Vec::new();
    for (j, joint) in joints.iter().enumerate() {
        for (idx, c) in joint.transition.clips.iter().enumerate() {
            match clip_source(c, songs, media) {
                Some(found) => {
                    clips.push((joint.at_beat, c, found, format!("clip:{}:{}:{idx}", joint.from_uid, joint.to_uid)));
                    clip_joint.push(Some(j));
                }
                None => warnings.push(format!(
                    "\"{}\": the clip {} is not in the library or the transitions' media folder: it is left out",
                    joint.transition.name, c.file
                )),
            }
        }
    }
    // A track edit's clips are timed on its song's grid: `t = 0` is the song's beat 0.
    for (e, p) in set.entries.iter().zip(positions) {
        for (idx, c) in e.edit.clips.iter().enumerate() {
            match clip_source(c, songs, media) {
                Some(found) => {
                    clips.push((p.zero(), c, found, format!("track:{}:{idx}", e.uid)));
                    clip_joint.push(None);
                }
                None => warnings.push(format!(
                    "{}: the clip {} in its track edit is not in the library or the transitions' media folder: it is left out",
                    e.file, c.file
                )),
            }
        }
    }
    let spans: Vec<(f64, f64)> =
        clips.iter().map(|(zero, c, _, _)| (zero + c.start, zero + c.start + c.duration)).collect();
    let clip_decks = clip_decks(&spans);
    let deck_count = 2 + clip_decks.iter().collect::<BTreeSet<_>>().len();
    let mut out = format!(
        "# Generated by BeatWeave from the setlist {}.\n# Edit the setlist and its transitions, not this file.\n\nset {{\n",
        quote(&set.name)
    );
    out.push_str("  tempo_mode = manual\n");
    out.push_str(&format!("  initial_bpm = {:.3}\n", body_bpm(0)));
    out.push_str(&format!("  deck_count = {}\n", deck_count.min(4)));
    out.push_str("  default_pitch_mode = key_lock\n");
    for (k, v) in set.output.iter().chain(&set.fx) {
        out.push_str(&format!("  {k} = {v}\n"));
    }
    out.push_str("}\n\n");

    // One track declaration per distinct song.
    let mut taken = BTreeSet::new();
    let mut ids: HashMap<&str, String> = HashMap::new();
    for (e, info) in set.entries.iter().zip(infos) {
        if ids.contains_key(e.hash.as_str()) {
            continue;
        }
        let file = info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| e.file.clone());
        let id = track_id(&file, &mut taken);
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {:.3}\n  downbeat = {:.4}s\n  hash = {}\n}}\n\n",
            quote(&info.path.to_string_lossy()),
            info.bpm,
            info.downbeat_sec,
            quote(&e.hash)
        ));
        ids.insert(&e.hash, id);
    }
    for (_, c, (path, bpm, downbeat), _) in &clips {
        if ids.contains_key(c.hash.as_str()) {
            continue;
        }
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| c.file.clone());
        let id = track_id(&file, &mut taken);
        out.push_str(&format!(
            "track {id} {} {{\n  bpm = {bpm:.3}\n  downbeat = {downbeat:.4}s\n  hash = {}\n}}\n\n",
            quote(&path.to_string_lossy()),
            quote(&c.hash)
        ));
        ids.insert(&c.hash, id);
    }

    out.push_str("timeline {\n");
    for (e, p) in set.entries.iter().zip(positions) {
        out.push_str(&song_play(&ids[e.hash.as_str()], &p.deck, p.zero(), &p.parts(), &e.edit, Some(e.uid)));
    }
    for ((zero, c, _, key), deck) in clips.iter().zip(&clip_decks) {
        out.push_str(&clip_play(&ids[c.hash.as_str()], deck, *zero, c, Some(key))?);
    }

    // Effect settings any transition changes are set at every joint, on both of its decks, to
    // that transition's value or else the set-wide one, so each transition sounds as saved. Its
    // clips' decks get them too, from where each clip starts: a clip deck is shared between
    // joints, and a clip may start before its joint.
    let fx_keys: BTreeSet<&str> = joints.iter().flat_map(|j| j.transition.fx.iter().map(|(k, _)| k.as_str())).collect();
    for key in &fx_keys {
        if fx_param(key, &fx_defaults).is_none() {
            warnings.push(format!(
                "the effect setting `{key}` applies to the whole set: put it in the setlist's `fx`, not a transition's"
            ));
        }
    }

    for (j, joint) in joints.iter().enumerate() {
        let t = &joint.transition;
        let decks = [&positions[j].deck, &positions[j + 1].deck];
        let label = match joint.kind {
            JointKind::Saved => format!("{} ({})", t.name, t.id),
            JointKind::Auto => t.name.clone(),
            JointKind::Fallback => format!("{} (in place of a saved transition that does not fit)", t.name),
        };
        out.push_str(&format!("\n  # {}\n  at {} {{\n", mix_dsl::lexer::one_line(&label), fmt_beats(joint.at_beat)));
        let mut emit = |stmt: String| out.push_str(&format!("    {stmt}\n"));

        let (bpm_from, bpm_to) = (body_bpm(j), body_bpm(j + 1));
        if (bpm_from - bpm_to).abs() > 1e-6 && t.tempo.end - t.tempo.start < 0.01 {
            // A cut: the tempo steps.
            emit(format!("set tempo = {bpm_to:.3} at {}", fmt_beats(joint.at_beat + t.tempo.start)));
        } else if (bpm_from - bpm_to).abs() > 1e-6 {
            let curve = match t.tempo.curve {
                TempoCurve::SCurve => "s_curve",
                TempoCurve::Linear => "linear",
            };
            emit(format!(
                "ramp tempo from {bpm_from:.3} at {} to {bpm_to:.3} at {} curve {curve}",
                fmt_beats(joint.at_beat + t.tempo.start),
                fmt_beats(joint.at_beat + t.tempo.end.max(t.tempo.start))
            ));
        }

        for key in &fx_keys {
            let Some((param, default)) = fx_param(key, &fx_defaults) else { continue };
            let value =
                t.fx.iter()
                    .chain(set.fx.iter())
                    .find(|(k, _)| k == key)
                    .map_or_else(|| format!("{default}"), |(_, v)| v.clone());
            for deck in decks {
                emit(format!("set deck[{deck}].{param} = {value} at {}", fmt_beats(joint.at_beat)));
            }
            for (k, (zero, c, _, _)) in clips.iter().enumerate().filter(|(k, _)| clip_joint[*k] == Some(j)) {
                emit(format!("set deck[{}].{param} = {value} at {}", clip_decks[k], fmt_beats(zero + c.start)));
            }
        }

        let lanes = [(Side::From, None, &t.from_effects), (Side::To, None, &t.to_effects)]
            .into_iter()
            .chain(t.stems.iter().map(|l| (l.side, Some(l.stem), &l.effects)));
        for (side, stem, effects) in lanes {
            let deck = if side == Side::From { decks[0] } else { decks[1] };
            for stmt in effects {
                let stmt = match stem {
                    None => stmt.clone(),
                    Some(stem) => match lane_effect(stmt, stem) {
                        Ok(s) => s,
                        Err(why) => {
                            warnings.push(format!("\"{}\": {why}", t.name));
                            continue;
                        }
                    },
                };
                let placed = stmt.shift(joint.at_beat).aim_at_deck(deck);
                emit(placed.to_string());
            }
        }
        out.push_str("  }\n");
    }
    // A track edit's clips play with the set-wide effect settings, from where each starts: a
    // transition may have left its deck with its own.
    for (k, (zero, c, _, _)) in clips.iter().enumerate().filter(|(k, _)| clip_joint[*k].is_none()) {
        for key in &fx_keys {
            let Some((param, default)) = fx_param(key, &fx_defaults) else { continue };
            let value =
                set.fx.iter().find(|(sk, _)| sk == key).map_or_else(|| format!("{default}"), |(_, v)| v.clone());
            out.push_str(&format!(
                "  set deck[{}].{param} = {value} at {}\n",
                clip_decks[k],
                fmt_beats(zero + c.start)
            ));
        }
    }
    out.push_str("}\n");
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::transition::tests::sample;
    use mix_dsl::{compile_script, parse_script};
    use mix_types::{ParamTarget, StemKind};

    /// Songs `a`..`e`, each 120 BPM, downbeat 0, `beats` long.
    pub(crate) fn library(beats: f64) -> HashMap<String, SongInfo> {
        ["a", "b", "c", "d", "e"]
            .into_iter()
            .map(|h| {
                (
                    h.to_string(),
                    SongInfo {
                        path: PathBuf::from(format!("/music/{h}.flac")),
                        bpm: 120.0,
                        downbeat_sec: 0.0,
                        duration_sec: beats / 2.0,
                    },
                )
            })
            .collect()
    }

    pub(crate) fn setlist(hashes: &str) -> Setlist {
        let mut set = Setlist::new("test");
        for h in hashes.chars() {
            set.insert(usize::MAX, &h.to_string(), &format!("{h}.flac"));
        }
        set
    }

    fn compiles_in_v1(script: &str) -> mix_types::CompiledMix {
        let ast = parse_script(script).unwrap_or_else(|e| panic!("{e}\n{script}"));
        compile_script(&ast, &HashMap::new()).unwrap_or_else(|e| panic!("{e}\n{script}"))
    }

    #[test]
    fn names_cannot_break_out_of_comments_into_the_script() {
        let songs = library(256.0);
        let evil = "x\ntemplate boom() { apply boom() }\ntimeline { apply boom() }\n#";
        let mut t = sample("tr_ab", "a", "b");
        t.name = evil.to_string();
        let store = TransitionStore::in_memory(vec![t]);
        let mut set = setlist("ab");
        set.name = evil.to_string();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(!compiled.script.lines().any(|l| l.trim_start().starts_with("template")), "{}", compiled.script);
        compiles_in_v1(&compiled.script);
        // And the setlist file keeps the name, on one line.
        let text = set.to_text();
        assert_eq!(Setlist::parse(&text).unwrap().name, evil);
        assert!(!text.lines().any(|l| l.starts_with("template")), "{text}");
    }

    #[test]
    fn saved_transitions_place_the_songs() {
        let songs = library(256.0);
        // a→b saved: exit 64, entry 0, 16 beats. b→c: none saved, auto.
        let store = TransitionStore::in_memory(vec![sample("tr_ab", "a", "b")]);
        let set = setlist("abc");
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
        let kinds: Vec<JointKind> = compiled.joints.iter().map(|j| j.kind).collect();
        assert_eq!(kinds, vec![JointKind::Saved, JointKind::Auto]);

        let p = &compiled.positions;
        assert_eq!((p[0].start_beat, p[0].cue_beat, p[0].duration_beats), (0.0, 0.0, 80.0));
        assert_eq!((p[1].start_beat, p[1].cue_beat, p[1].deck.as_str()), (64.0, 0.0, "B"));
        // The auto transition ends on b's last bar: 64 beats, from b's beat 192.
        let auto = &compiled.joints[1].transition;
        assert_eq!((auto.exit, auto.length), (192.0, 64.0));
        assert_eq!(compiled.joints[1].at_beat, 64.0 + 192.0);
        assert_eq!(p[2].deck, "A");
        assert_eq!(compiled.total_beats, 256.0 + 256.0);

        let mix = compiles_in_v1(&compiled.script);
        assert_eq!(mix.placements.len(), 3);
        // The saved transition's effects landed on the right decks at the right beats.
        assert!(
            compiled.script.contains("ramp deck[A].fader from 100% at 72b to 0% at 80b curve s_curve"),
            "{}",
            compiled.script
        );
        assert!(compiled.script.contains("ramp deck[B].fader from 0% at 64b to 100% at 72b"));
        assert!(compiled.script.contains("set deck[B].stem.vocals = 0% at 64b"));
        assert!(
            mix.automations
                .iter()
                .any(|a| a.target == ParamTarget::DeckStem { deck: "B".into(), stem: StemKind::Vocals })
        );
        // riser_style is set at every joint: 1 for a→b, the default for the auto transition.
        assert!(compiled.script.contains("set deck[A].riser.style = 1 at 64b"));
        assert!(compiled.script.contains("set deck[B].riser.style = 0 at 256b"));
    }

    #[test]
    fn relative_lane_times_land_where_the_lane_says() {
        // The lane is placed inside `at 64b { }`, where `+Nb` counts from 64: a lane's `+3b`
        // is beat 67, and `+4b` inside the lane's own `at 2b { }` is beat 70.
        let songs = library(256.0);
        let mut t = sample("tr_ab", "a", "b");
        t.from_effects.push(crate::text::parse_effect("set fader = 50% at +3b").unwrap());
        t.from_effects.push(crate::text::parse_effect("at 2b { set fader = 30% at +4b }").unwrap());
        assert!(t.problems().is_empty(), "{:?}", t.problems());
        let compiled = compile_setlist(&setlist("ab"), &TransitionStore::in_memory(vec![t]), &songs).unwrap();
        assert_eq!(compiled.joints[0].at_beat, 64.0);
        let mix = compiles_in_v1(&compiled.script);
        let fader = mix.automations.iter().find(|a| a.target == ParamTarget::DeckFader { deck: "A".into() }).unwrap();
        let at = |value: f64| {
            fader.keyframes.iter().filter(|k| (k.value - value).abs() < 1e-9).map(|k| k.time.beat).collect::<Vec<_>>()
        };
        assert_eq!(at(0.5), [67.0], "{}", compiled.script);
        assert_eq!(at(0.3), [70.0], "{}", compiled.script);
    }

    #[test]
    fn a_transitions_effect_settings_reach_its_clips_decks() {
        let songs = library(256.0);
        // a→b at mix beat 64, with song c as a clip starting 4 beats before the joint, rolling.
        let mut t = sample("tr_ab", "a", "b");
        t.fx.push(("roll_beats".into(), "0.5".into()));
        t.clips = vec![Clip {
            file: "c.flac".into(),
            hash: "c".into(),
            bpm: 120.0,
            downbeat_sec: 0.0,
            start: -4.0,
            cue: 0.0,
            duration: 16.0,
            props: Vec::new(),
            effects: vec![crate::text::parse_effect("ramp roll.active from 1 at 4b to 1 at 6b").unwrap()],
        }];
        let store = TransitionStore::in_memory(vec![t]);
        let mut set = setlist("ab");
        set.fx.push(("roll_beats".into(), "2".into()));
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        let s = &compiled.script;
        // The clip's deck rolls as the transition says, from where the clip starts, as in the editor.
        assert!(s.contains("set deck[C].roll.beats = 0.5 at 60b"), "{s}");
        assert!(s.contains("set deck[C].riser.style = 1 at 60b"), "{s}");
        assert!(s.contains("set deck[A].roll.beats = 0.5 at 64b"), "{s}");
        let mix = compiles_in_v1(s);
        let roll_beats = ParamTarget::DeckInsertFx { deck: "C".into(), fx_id: "roll".into(), param: "beats".into() };
        let track = mix.automations.iter().find(|a| a.target == roll_beats).expect("deck C's roll length");
        assert_eq!(track.keyframes.iter().map(|k| k.value).collect::<Vec<_>>(), vec![0.5]);
    }

    #[test]
    fn a_track_edit_plays_on_its_song_even_inside_its_transitions() {
        let songs = library(256.0);
        let store = TransitionStore::in_memory(vec![sample("tr_ab", "a", "b")]);
        let mut set = setlist("ab");
        let e = &mut set.entries[1].edit;
        e.props.push(("gain_trim".into(), "-3.00".into()));
        // b comes in at mix beat 64 at its own beat 0: this filter starts inside the transition.
        e.effects.push(crate::text::parse_effect("ramp lpf.mix from 0% at 8b to 50% at 40b").unwrap());
        e.clips.push(Clip {
            file: "c.flac".into(),
            hash: "c".into(),
            bpm: 120.0,
            downbeat_sec: 0.0,
            start: 100.0,
            cue: 0.0,
            duration: 8.0,
            props: Vec::new(),
            effects: vec![crate::text::parse_effect("ramp fader from 0% at 100b to 100% at 104b").unwrap()],
        });
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(compiled.warnings.is_empty(), "{:?}", compiled.warnings);
        let s = &compiled.script;
        assert!(s.contains("    gain_trim = -3.00\n    ramp lpf.mix from 0% at 8b to 50% at 40b\n"), "{s}");
        let mix = compiles_in_v1(s);
        let b = mix.placements.iter().find(|p| p.deck == "B").unwrap();
        assert_eq!(b.gain_trim_db, -3.0);
        let lpf = ParamTarget::DeckInsertFx { deck: "B".into(), fx_id: "lpf".into(), param: "mix".into() };
        let track = mix.automations.iter().find(|a| a.target == lpf).expect("b's filter");
        assert_eq!(
            track.keyframes.iter().map(|k| (k.time.beat, k.value)).collect::<Vec<_>>(),
            [(72.0, 0.0), (104.0, 0.5)]
        );
        // The clip comes in at b's beat 100 (mix beat 164), on a deck of its own.
        let clip = mix.placements.iter().find(|p| p.deck == "C").expect("the clip");
        assert_eq!(clip.set_start_beat, 164.0);
        assert!(s.contains("key = \"track:2:0\""), "{s}");
    }

    #[test]
    fn transitions_that_do_not_fit_fall_back_to_auto() {
        let songs = library(256.0);
        // b→c starts at b's beat 8, inside the a→b transition (which ends at b's beat 16).
        let early = Transition { exit: 8.0, ..sample("tr_bc", "b", "c") };
        let store = TransitionStore::in_memory(vec![sample("tr_ab", "a", "b"), early]);
        let mut set = setlist("abc");
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert_eq!(compiled.joints[1].kind, JointKind::Fallback);
        assert_eq!(compiled.warnings.len(), 1, "{:?}", compiled.warnings);

        // Asking for auto, or for a transition that is not in the library.
        set.entries[0].out = JointChoice::Auto;
        set.entries[1].out = JointChoice::Transition("tr_gone".into());
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert_eq!(compiled.joints[0].kind, JointKind::Auto);
        // The gone pick falls back to the pair's default, which still starts too early.
        assert_eq!(compiled.joints[1].kind, JointKind::Fallback);
        assert!(compiled.warnings[0].contains("tr_gone"), "{:?}", compiled.warnings);
        assert_eq!(compiled.warnings.len(), 2);
        compiles_in_v1(&compiled.script);

        let missing = setlist("az");
        assert!(compile_setlist(&missing, &store, &songs).is_err());
    }

    #[test]
    fn body_tempos_ramp_across_each_transition() {
        let mut songs = library(256.0);
        songs.get_mut("b").unwrap().bpm = 128.0;
        songs.get_mut("b").unwrap().duration_sec = 256.0 * 60.0 / 128.0;
        let mut set = setlist("ab");
        let store = TransitionStore::default();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(compiled.script.contains("initial_bpm = 120.000"));
        assert!(
            compiled.script.contains("ramp tempo from 120.000 at 192b to 128.000 at 256b curve s_curve"),
            "{}",
            compiled.script
        );
        let mix = compiles_in_v1(&compiled.script);
        assert!((mix.tempo_map.bpm_at_beat(300.0) - 128.0).abs() < 1e-6);

        set.master_bpm = Some(124.0);
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert!(!compiled.script.contains("ramp tempo"), "one master tempo: no ramps");
    }

    #[test]
    fn short_songs_get_short_or_cut_auto_transitions() {
        let songs = library(20.0);
        let compiled = compile_setlist(&setlist("abc"), &TransitionStore::default(), &songs).unwrap();
        assert_eq!(compiled.joints[0].transition.length, 8.0);
        // b enters at 0 and the a→b transition holds it to beat 8; b→c ends on b's last bar.
        assert_eq!((compiled.joints[1].transition.exit, compiled.joints[1].transition.length), (12.0, 8.0));
        compiles_in_v1(&compiled.script);
        let mut tiny = library(2.0);
        tiny.get_mut("b").unwrap().bpm = 126.0;
        let compiled = compile_setlist(&setlist("ab"), &TransitionStore::default(), &tiny).unwrap();
        assert_eq!(compiled.joints[0].transition.length, 0.0);
        assert!(compiled.warnings.iter().any(|w| w.contains("cuts straight over")));
        // A cut between two tempos steps the tempo instead of ramping over no time.
        assert!(compiled.script.contains("set tempo = 126.000 at"), "{}", compiled.script);
        compiles_in_v1(&compiled.script);
    }

    #[test]
    fn a_transition_may_leave_a_gap_after_the_first_song_ends() {
        // a is 256 beats long; b comes in 6 beats after it ends (a clip may fill the gap).
        let songs = library(256.0);
        let mut gap = sample("tr_gap", "a", "b");
        (gap.exit, gap.length, gap.tempo.end) = (262.0, 0.0, 0.0);
        gap.from_effects.clear();
        gap.to_effects.clear();
        let store = TransitionStore::in_memory(vec![gap]);
        let mut set = setlist("ab");
        set.set_joint(set.entries[0].uid, JointChoice::Transition("tr_gap".into())).unwrap();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert_eq!(compiled.joints[0].kind, JointKind::Saved, "{:?}", compiled.warnings);
        assert_eq!(compiled.positions[1].start_beat, 262.0);

        // B running out during its transition still does not fit.
        let mut long = sample("tr_long", "a", "b");
        (long.entry, long.length) = (250.0, 16.0);
        let store = TransitionStore::in_memory(vec![long]);
        set.set_joint(set.entries[0].uid, JointChoice::Transition("tr_long".into())).unwrap();
        let compiled = compile_setlist(&set, &store, &songs).unwrap();
        assert_eq!(compiled.joints[0].kind, JointKind::Fallback);
    }

    #[test]
    fn track_ids_are_valid_and_distinct() {
        let mut taken = BTreeSet::new();
        assert_eq!(track_id("Kungs - Nasty.flac", &mut taken), "kungs_nasty");
        assert_eq!(track_id("Kungs - Nasty!.flac", &mut taken), "kungs_nasty_2");
        assert_eq!(track_id("125.flac", &mut taken), "song_125");
    }
}
