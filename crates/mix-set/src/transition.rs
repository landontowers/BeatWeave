//! A saved transition from one song into another, and its `.trans` file format.
//!
//! ```text
//! transition "Nasty into Winny" {
//!   id = "tr_7f3a0c51d2e8"
//!   revision = 3
//!   default = true
//!   exit = 256b          # A's beat where the transition starts (t = 0)
//!   entry = -4b          # B's beat at t = 0
//!   length = 32b         # how long A and B overlap
//!   tempo_start = 24b    # the tempo moves from A's to B's between these t
//!   tempo_end = 32b
//!   tempo_curve = s_curve
//! }
//! fx {
//!   riser_style = 1
//! }
//! from "Kungs - Nasty.flac" {
//!   hash = "9f2c…"  bpm = 129.00  downbeat = 0.013s
//!   ramp eq.low from 100% at 15b to 0% at 17b
//! }
//! to "Fred again - Winny.flac" {
//!   hash = "41ab…"  bpm = 140.00  downbeat = 1.292s
//!   ramp eq.low from 0% at 0b to 0% at 15b to 100% at 17b
//! }
//! stem to vocals {
//!   set fader = 0% at 0b
//! }
//! clip "Acapella.flac" {
//!   hash = "77d0…"  bpm = 128.00  downbeat = 0.200s
//!   start = 8b  cue_in = 32b  duration = 16b
//!   ramp fader from 0% at 8b to 100% at 12b
//! }
//! ```
//!
//! A `clip` is extra audio played on a deck of its own during the transition: a stem of another
//! song, an acapella, a sample or a file rendered with Combine into file. Library songs are
//! found by `hash`; other files are kept in the transitions' `media` folder under their hash.
//!
//! Every effect time is `t`, beats from the start of the transition, so a transition sounds
//! the same wherever it is placed.

use mix_types::{EffectStmt, StemKind};

use crate::SetError;
use crate::text::{self, fmt_beats, quote};

/// A song as a transition knows it: by content fingerprint, with the beat grid it was made on.
#[derive(Debug, Clone, PartialEq)]
pub struct SongRef {
    /// Content fingerprint (`mix_analysis::fingerprint_file`).
    pub hash: String,
    /// The file name when saved, for display and as a lookup hint.
    pub file: String,
    pub bpm: f64,
    pub downbeat_sec: f64,
}

/// Which of a transition's two songs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    From,
    To,
}

impl Side {
    fn as_str(self) -> &'static str {
        match self {
            Side::From => "from",
            Side::To => "to",
        }
    }
}

/// An extra lane: a stem of one of the two songs, with its own effects.
#[derive(Debug, Clone, PartialEq)]
pub struct Lane {
    pub side: Side,
    pub stem: StemKind,
    /// Effect statements timed on `t`, written as in a `.mix` song block.
    pub effects: Vec<EffectStmt>,
}

/// Extra audio in a transition, on a deck of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// The file's name when saved: for display, and the media copy's extension.
    pub file: String,
    /// Content fingerprint: the library song, or the media file `<hash>.<ext>`.
    pub hash: String,
    /// The beat grid it plays on.
    pub bpm: f64,
    pub downbeat_sec: f64,
    /// `t` where it starts (may be before the transition or run past it).
    pub start: f64,
    /// Its own beat at `start`.
    pub cue: f64,
    pub duration: f64,
    /// `play` settings, as written (`pitch_mode`, `sync_mode`, `gain_trim`, `target_bpm`).
    pub props: Vec<(String, String)>,
    /// Its effects, timed on `t`.
    pub effects: Vec<EffectStmt>,
}

impl Clip {
    /// Reads a clip from `item`'s block (`clip "file" { ... }`, or `track clip "file" { ... }`).
    pub(crate) fn parse(src: &str, item: &text::Item, file: String) -> Result<Clip, SetError> {
        let body = item.body.ok_or_else(|| SetError::at(src, item.at, "`clip` needs a `{ }` block".into()))?;
        let (props, effects) = text::props_and_effects(src, body)?;
        let need =
            |key: &str, v: Option<f64>| v.ok_or_else(|| SetError::at(src, item.at, format!("`clip` needs `{key}`")));
        let mut kept = Vec::new();
        for a in &props {
            if CLIP_PROPS.contains(&a.key.as_str()) {
                kept.push((a.key.clone(), text::lane_value_text(src, body, a).to_string()));
            }
        }
        Ok(Clip {
            hash: text::want_string(src, &props, "hash")?
                .ok_or_else(|| SetError::at(src, item.at, "`clip` needs `hash = \"...\"`".into()))?,
            file,
            bpm: need("bpm", text::want_number(src, &props, "bpm")?)?,
            downbeat_sec: text::want_seconds(src, &props, "downbeat")?.unwrap_or(0.0),
            start: need("start", text::want_beats(src, &props, "start")?)?,
            cue: text::want_beats(src, &props, "cue_in")?.unwrap_or(0.0),
            duration: need("duration", text::want_beats(src, &props, "duration")?)?,
            props: kept,
            effects,
        })
    }

    /// `"file" { ... }`: the clip as written after `clip`.
    pub(crate) fn body_text(&self) -> String {
        let mut out = format!("{} {{\n", quote(&self.file));
        out.push_str(&format!("  hash = {}\n", quote(&self.hash)));
        out.push_str(&format!("  bpm = {:.3}\n", self.bpm));
        out.push_str(&format!("  downbeat = {:.4}s\n", self.downbeat_sec));
        out.push_str(&format!("  start = {}\n", fmt_beats(self.start)));
        out.push_str(&format!("  cue_in = {}\n", fmt_beats(self.cue)));
        out.push_str(&format!("  duration = {}\n", fmt_beats(self.duration)));
        for (k, v) in &self.props {
            out.push_str(&format!("  {k} = {v}\n"));
        }
        for e in &self.effects {
            out.push_str(&format!("  {e}\n"));
        }
        out.push_str("}\n");
        out
    }
}

/// The `play` settings a clip keeps.
pub(crate) const CLIP_PROPS: [&str; 4] = ["pitch_mode", "sync_mode", "gain_trim", "target_bpm"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TempoCurve {
    Linear,
    #[default]
    SCurve,
}

/// How the tempo moves from A's body tempo to B's across the transition.
#[derive(Debug, Clone, PartialEq)]
pub struct TempoChange {
    /// `t` where the change begins (A's tempo before it).
    pub start: f64,
    /// `t` where it ends (B's tempo from then on).
    pub end: f64,
    pub curve: TempoCurve,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    pub id: String,
    pub name: String,
    /// Raised by one on every save.
    pub revision: u32,
    /// The variant used for this pair unless a setlist picks another.
    pub is_default: bool,
    pub from: SongRef,
    pub to: SongRef,
    /// A's beat (on its own grid) at `t = 0`.
    pub exit: f64,
    /// B's beat at `t = 0`; negative starts B before its first downbeat.
    pub entry: f64,
    /// Beats A and B play together. Negative leaves a gap: A stops that many beats before B
    /// comes in (its clips may fill it).
    pub length: f64,
    pub tempo: TempoChange,
    /// Effect settings for this transition (`riser_style = 1`), as `(key, value text)`.
    pub fx: Vec<(String, String)>,
    /// Effects on A (`from`) and B (`to`), timed on `t`.
    pub from_effects: Vec<EffectStmt>,
    pub to_effects: Vec<EffectStmt>,
    pub stems: Vec<Lane>,
    /// Extra audio, in the order written.
    pub clips: Vec<Clip>,
}

/// Whether `id` is safe for use as a `.trans` filename (`[A-Za-z0-9_-]+`).
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A new, practically unique transition id (`tr_` and 12 hex digits).
pub fn new_transition_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    let mut x = nanos
        ^ (u64::from(std::process::id()) << 32)
        ^ COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    // SplitMix64 finalizer, so consecutive ids look unrelated.
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    format!("tr_{:012x}", x & 0xFFFF_FFFF_FFFF)
}

impl Transition {
    /// The transition with its timing and tempo change only: no effects, effect settings, stem
    /// lanes or clips. A new transition starts from this in the editor.
    pub fn blank(&self) -> Transition {
        Transition {
            fx: Vec::new(),
            from_effects: Vec::new(),
            to_effects: Vec::new(),
            stems: Vec::new(),
            clips: Vec::new(),
            ..self.clone()
        }
    }

    /// Reads a `.trans` file.
    pub fn parse(src: &str) -> Result<Self, SetError> {
        let mut head = None;
        let mut fx = Vec::new();
        let mut from = None;
        let mut to = None;
        let mut stems = Vec::new();
        let mut clips = Vec::new();
        for item in text::items(src)? {
            match item.keyword.as_str() {
                "transition" => {
                    let name = text::string_arg(src, &item, 0).unwrap_or_default();
                    let body = item
                        .body
                        .ok_or_else(|| SetError::at(src, item.at, "`transition` needs a `{ }` block".into()))?;
                    head = Some((name, text::assigns(src, body)?, item.at));
                }
                "fx" => {
                    let body =
                        item.body.ok_or_else(|| SetError::at(src, item.at, "`fx` needs a `{ }` block".into()))?;
                    for a in text::assigns(src, body)? {
                        fx.push((a.key.clone(), text::value_text(src, body, &a, "set {".len()).to_string()));
                    }
                }
                "from" | "to" => {
                    let file = text::string_arg(src, &item, 0)?;
                    let body = item.body.ok_or_else(|| {
                        SetError::at(src, item.at, format!("`{}` needs a `{{ }}` block", item.keyword))
                    })?;
                    let (props, effects) = text::props_and_effects(src, body)?;
                    let song = SongRef {
                        hash: text::want_string(src, &props, "hash")?.ok_or_else(|| {
                            SetError::at(src, item.at, format!("`{}` needs `hash = \"...\"`", item.keyword))
                        })?,
                        file,
                        bpm: text::want_number(src, &props, "bpm")?
                            .ok_or_else(|| SetError::at(src, item.at, format!("`{}` needs `bpm`", item.keyword)))?,
                        downbeat_sec: text::want_seconds(src, &props, "downbeat")?.unwrap_or(0.0),
                    };
                    if item.keyword == "from" {
                        from = Some((song, effects));
                    } else {
                        to = Some((song, effects));
                    }
                }
                "stem" => {
                    let side = match text::ident_arg(src, &item, 0)?.as_str() {
                        "from" => Side::From,
                        "to" => Side::To,
                        _ => {
                            return Err(SetError::at(
                                src,
                                item.at,
                                "write `stem from <stem>` or `stem to <stem>`".into(),
                            ));
                        }
                    };
                    let stem_name = text::ident_arg(src, &item, 1)?;
                    let stem = StemKind::parse(&stem_name)
                        .ok_or_else(|| SetError::at(src, item.at, format!("unknown stem `{stem_name}`")))?;
                    let effects = match item.body {
                        Some(body) => text::props_and_effects(src, body)?.1,
                        None => Vec::new(),
                    };
                    stems.push(Lane { side, stem, effects });
                }
                "clip" => {
                    let file = text::string_arg(src, &item, 0)?;
                    clips.push(Clip::parse(src, &item, file)?);
                }
                other => return Err(SetError::at(src, item.at, format!("unknown item `{other}` in a transition"))),
            }
        }
        let (name, props, at) =
            head.ok_or_else(|| SetError::Invalid("not a transition: no `transition { }` block".into()))?;
        let (from, from_effects) = from.ok_or_else(|| SetError::Invalid("the transition has no `from` song".into()))?;
        let (to, to_effects) = to.ok_or_else(|| SetError::Invalid("the transition has no `to` song".into()))?;
        let need =
            |key: &str, v: Option<f64>| v.ok_or_else(|| SetError::at(src, at, format!("`transition` needs `{key}`")));
        let length = need("length", text::want_beats(src, &props, "length")?)?;
        let curve = match text::want_string(src, &props, "tempo_curve")?.as_deref() {
            None | Some("s_curve") => TempoCurve::SCurve,
            Some("linear") => TempoCurve::Linear,
            Some(other) => {
                return Err(SetError::at(
                    src,
                    at,
                    format!("unknown tempo_curve `{other}` (use `s_curve` or `linear`)"),
                ));
            }
        };
        let id = text::want_string(src, &props, "id")?
            .ok_or_else(|| SetError::at(src, at, "`transition` needs `id`".into()))?;
        if !is_valid_id(&id) {
            return Err(SetError::at(src, at, format!("invalid transition id `{id}`")));
        }
        Ok(Transition {
            id,
            name,
            revision: text::want_number(src, &props, "revision")?.unwrap_or(1.0).max(1.0) as u32,
            is_default: text::want_bool(src, &props, "default")?.unwrap_or(false),
            from,
            to,
            exit: need("exit", text::want_beats(src, &props, "exit")?)?,
            entry: text::want_beats(src, &props, "entry")?.unwrap_or(0.0),
            length,
            tempo: TempoChange {
                start: text::want_beats(src, &props, "tempo_start")?.unwrap_or(0.0),
                end: text::want_beats(src, &props, "tempo_end")?.unwrap_or(length),
                curve,
            },
            fx,
            from_effects,
            to_effects,
            stems,
            clips,
        })
    }

    /// Writes the `.trans` file text.
    pub fn to_text(&self) -> String {
        let mut out = String::from("# BeatWeave transition (v2)\n");
        out.push_str(&format!("transition {} {{\n", quote(&self.name)));
        out.push_str(&format!("  id = {}\n", quote(&self.id)));
        out.push_str(&format!("  revision = {}\n", self.revision));
        out.push_str(&format!("  default = {}\n", self.is_default));
        out.push_str(&format!("  exit = {}\n", fmt_beats(self.exit)));
        out.push_str(&format!("  entry = {}\n", fmt_beats(self.entry)));
        out.push_str(&format!("  length = {}\n", fmt_beats(self.length)));
        out.push_str(&format!("  tempo_start = {}\n", fmt_beats(self.tempo.start)));
        out.push_str(&format!("  tempo_end = {}\n", fmt_beats(self.tempo.end)));
        let curve = match self.tempo.curve {
            TempoCurve::SCurve => "s_curve",
            TempoCurve::Linear => "linear",
        };
        out.push_str(&format!("  tempo_curve = {curve}\n}}\n"));
        if !self.fx.is_empty() {
            out.push_str("\nfx {\n");
            for (k, v) in &self.fx {
                out.push_str(&format!("  {k} = {v}\n"));
            }
            out.push_str("}\n");
        }
        for (side, song, effects) in
            [(Side::From, &self.from, &self.from_effects), (Side::To, &self.to, &self.to_effects)]
        {
            out.push_str(&format!("\n{} {} {{\n", side.as_str(), quote(&song.file)));
            out.push_str(&format!("  hash = {}\n", quote(&song.hash)));
            out.push_str(&format!("  bpm = {:.3}\n", song.bpm));
            out.push_str(&format!("  downbeat = {:.4}s\n", song.downbeat_sec));
            for e in effects {
                out.push_str(&format!("  {e}\n"));
            }
            out.push_str("}\n");
        }
        for lane in &self.stems {
            out.push_str(&format!("\nstem {} {} {{\n", lane.side.as_str(), lane.stem.as_str()));
            for e in &lane.effects {
                out.push_str(&format!("  {e}\n"));
            }
            out.push_str("}\n");
        }
        for c in &self.clips {
            out.push_str(&format!("\nclip {}", c.body_text()));
        }
        out
    }

    /// Things wrong with the transition on its own, as messages. Empty means usable.
    /// Where the transition reaches, in beats from `t = 0`: its overlap (or gap) and its clips.
    /// Its effects lie within this.
    pub fn reach(&self) -> (f64, f64) {
        self.clips.iter().fold((self.length.min(0.0), self.length.max(0.0)), |(lo, hi), c| {
            (lo.min(c.start), hi.max(c.start + c.duration))
        })
    }

    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.tempo.start > self.tempo.end + 1e-9 {
            out.push("its tempo change ends before it starts".into());
        }
        for c in &self.clips {
            if c.duration <= 0.0 {
                out.push(format!("clip `{}` has no length", c.file));
            }
        }
        let lanes = [("from", &self.from_effects), ("to", &self.to_effects)]
            .into_iter()
            .chain(self.stems.iter().map(|l| (l.stem.as_str(), &l.effects)));
        let (from, to) = self.reach();
        for (lane, effects) in lanes {
            for e in effects {
                // A quarter beat of slack: v1 mixes often start an effect a hair early.
                if let Some((lo, hi)) = e.time_range()
                    && (lo < from - 0.25 || hi > to + 0.25)
                {
                    out.push(format!(
                        "`{lane}` effect `{e}` reaches outside the transition ({} to {})",
                        fmt_beats(from),
                        fmt_beats(to)
                    ));
                }
            }
        }
        out
    }

    /// Whether two transitions sound the same: equal in everything but id, name, revision and
    /// default flag, as saved (so to the file's precision).
    pub fn same_as(&self, other: &Transition) -> bool {
        let saved = |t: &Transition| {
            Transition { id: String::new(), name: String::new(), revision: 0, is_default: false, ..t.clone() }.to_text()
        };
        saved(self) == saved(other)
    }

    /// Whether this transition is for `from` into `to` (by fingerprint).
    pub fn is_for(&self, from_hash: &str, to_hash: &str) -> bool {
        self.from.hash == from_hash && self.to.hash == to_hash
    }

    /// The transition made `length` beats long, its effects and tempo change stretched (or
    /// squeezed) to fit. B always comes in at the same beat of its own. With [`Keep::Start`]
    /// the transition starts at the same beat of A and A plays on longer; with [`Keep::End`]
    /// it ends at the same beat of A and B comes in sooner (the songs after B move with it).
    pub fn resized(&self, length: f64, keep: Keep) -> Result<Transition, SetError> {
        // A gap (negative length) stays a gap or becomes an overlap; an overlap stays one.
        if !length.is_finite() || (length < 1.0 && self.length >= 1.0) {
            return Err(SetError::Invalid(format!("a transition is at least 1 beat long, not {}", fmt_beats(length))));
        }
        let mut t = self.clone();
        // Effects stretch with an overlap; from or to a gap there is nothing to stretch, and
        // everything keeps its place.
        let k = if self.length > 1e-9 && length > 1e-9 { length / self.length } else { 1.0 };
        let scale = |b: f64| ((b * k) * 1e4).round() / 1e4;
        let stretch = |lane: &mut Vec<EffectStmt>| {
            for e in lane.iter_mut() {
                *e = e.map_times(&scale);
            }
        };
        stretch(&mut t.from_effects);
        stretch(&mut t.to_effects);
        for lane in &mut t.stems {
            stretch(&mut lane.effects);
        }
        t.tempo.start = scale(t.tempo.start);
        t.tempo.end = scale(t.tempo.end);
        // Clips are audio: they move with the stretch but keep their length, effects and all.
        for c in &mut t.clips {
            let moved = scale(c.start) - c.start;
            c.start += moved;
            for e in &mut c.effects {
                *e = e.shift(moved);
            }
        }
        if keep == Keep::End {
            t.exit -= length - self.length;
        }
        t.length = length;
        Ok(t)
    }
}

/// Which end of a transition stays put when it is made longer or shorter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// It starts at the same beat of A; A plays on longer (or stops sooner).
    Start,
    /// It ends at the same beat of A; B comes in sooner (or later).
    End,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn song(hash: &str, file: &str, bpm: f64) -> SongRef {
        SongRef { hash: hash.into(), file: file.into(), bpm, downbeat_sec: 0.0 }
    }

    pub(crate) fn sample(id: &str, from: &str, to: &str) -> Transition {
        Transition {
            id: id.into(),
            name: format!("{from} into {to}"),
            revision: 1,
            is_default: false,
            from: song(from, &format!("{from}.flac"), 120.0),
            to: song(to, &format!("{to}.flac"), 120.0),
            exit: 64.0,
            entry: 0.0,
            length: 16.0,
            tempo: TempoChange { start: 0.0, end: 16.0, curve: TempoCurve::SCurve },
            fx: vec![("riser_style".into(), "1".into())],
            from_effects: vec![text::parse_effect("ramp fader from 100% at 8b to 0% at 16b curve s_curve").unwrap()],
            to_effects: vec![text::parse_effect("ramp fader from 0% at 0b to 100% at 8b").unwrap()],
            stems: vec![Lane {
                side: Side::To,
                stem: StemKind::Vocals,
                effects: vec![text::parse_effect("set fader = 0% at 0b").unwrap()],
            }],
            clips: Vec::new(),
        }
    }

    #[test]
    fn transitions_round_trip_through_their_file_format() {
        let t = Transition { entry: -4.0, ..sample("tr_1", "aaa", "bbb") };
        let text = t.to_text();
        let back = Transition::parse(&text).unwrap();
        assert_eq!(back, t, "{text}");
        let fine = Transition { exit: 64.000_000_01, id: "tr_2".into(), name: "other".into(), ..t.clone() };
        assert!(Transition::parse(&fine.to_text()).unwrap().same_as(&fine), "the same, to the file's precision");
        assert!(!Transition { length: 17.0, ..t.clone() }.same_as(&t));
        assert!(back.problems().is_empty());
    }

    #[test]
    fn a_comment_inside_a_lane_effect_survives_saving() {
        let t = sample("tr_1", "a", "b");
        let one = "ramp fader from 100% at 8b to 0% at 16b curve s_curve";
        let text = t.to_text();
        assert!(text.contains(one), "{text}");
        let text = text.replace(one, "ramp fader # fade A out\n    from 100% at 8b to 0% at 16b curve s_curve");
        let read = Transition::parse(&text).unwrap();
        assert_eq!(read.from_effects[0].to_string(), one);
        let again = Transition::parse(&read.to_text()).unwrap();
        assert_eq!(again, t);
    }

    #[test]
    fn transition_errors_name_their_line() {
        let text = sample("tr_1", "a", "b").to_text().replace("  length = 16b\n", "");
        assert!(
            matches!(Transition::parse(&text), Err(SetError::Syntax { line: 2, .. })),
            "{:?}",
            Transition::parse(&text)
        );
        let bad = sample("tr_1", "a", "b").to_text().replace("ramp fader from 0%", "ramp fader frm 0%");
        assert!(matches!(Transition::parse(&bad), Err(SetError::Syntax { .. })));
        let mut t = sample("tr_1", "a", "b");
        t.to_effects.push(text::parse_effect("set fader = 50% at 20b").unwrap());
        assert_eq!(t.problems().len(), 1, "an effect past the end of the transition");

        let evil = sample("tr_bad", "a", "b").to_text().replace("\"tr_bad\"", "\"../evil\"");
        assert!(matches!(Transition::parse(&evil), Err(SetError::Syntax { .. })));
    }

    #[test]
    fn new_ids_differ() {
        let a = new_transition_id();
        let b = new_transition_id();
        assert_ne!(a, b);
        assert_eq!(a.len(), 15);
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        fn safe_text() -> impl Strategy<Value = String> {
            "[A-Za-z0-9 _\\-#]{1,16}".prop_map(|s| s.trim().to_string()).prop_filter("nonempty", |s| !s.is_empty())
        }

        fn transition_strat() -> impl Strategy<Value = Transition> {
            (
                safe_text(),
                1_u32..=10,
                proptest::bool::ANY,
                100_u16..=150,
                100_u16..=150,
                16_u16..=128,
                -8_i16..=8,
                8_u16..=32,
                proptest::bool::ANY,
                proptest::bool::ANY,
            )
                .prop_map(|(name, rev, is_default, b_from, b_to, exit, entry, len, scurve, has_stem)| {
                    let mid = len / 2;
                    Transition {
                        id: "tr_prop01".into(),
                        name,
                        revision: rev,
                        is_default,
                        from: song("aaa", "a.flac", f64::from(b_from)),
                        to: song("bbb", "b.flac", f64::from(b_to)),
                        exit: f64::from(exit),
                        entry: f64::from(entry),
                        length: f64::from(len),
                        tempo: TempoChange {
                            start: 0.0,
                            end: f64::from(len),
                            curve: if scurve { TempoCurve::SCurve } else { TempoCurve::Linear },
                        },
                        fx: vec![("riser_style".into(), "1".into())],
                        from_effects: vec![
                            text::parse_effect(&format!("ramp fader from 100% at {mid}b to 0% at {len}b")).unwrap(),
                        ],
                        to_effects: vec![
                            text::parse_effect(&format!("ramp fader from 0% at 0b to 100% at {mid}b")).unwrap(),
                        ],
                        stems: if has_stem {
                            vec![Lane {
                                side: Side::To,
                                stem: StemKind::Vocals,
                                effects: vec![text::parse_effect("set fader = 0% at 0b").unwrap()],
                            }]
                        } else {
                            Vec::new()
                        },
                        clips: Vec::new(),
                    }
                })
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 64,
                failure_persistence: None,
                ..ProptestConfig::default()
            })]

            #[test]
            fn generated_transitions_round_trip(t in transition_strat()) {
                let text = t.to_text();
                let back = Transition::parse(&text).unwrap();
                prop_assert!(back.same_as(&t), "drift:\n{}\n---\n{}", back.to_text(), text);
            }
        }
    }
}
