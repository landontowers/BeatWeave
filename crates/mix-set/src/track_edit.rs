//! A track edit: what a setlist does to one of its songs beyond playing it, made in the track
//! editor. It belongs to that song in that setlist only (it is written in the `.set` file, after
//! the song), and is timed on the song's own beat grid (beat 0 is its first downbeat), so it
//! stays put when the song moves in the setlist.
//!
//! ```text
//! song "Fred again - Winny.flac" { uid = 2  hash = "41ab…" }
//! track {
//!   gain_trim = -2.00
//!   ramp lpf.mix from 0% at 96b to 60% at 112b
//!   set stem.vocals = 0% at 128b
//! }
//! track clip "Acapella.flac" {
//!   hash = "77d0…"  bpm = 128.00  downbeat = 0.200s
//!   start = 64b  cue_in = 32b  duration = 16b
//! }
//! track loop { start = 64b  end = 72b  count = 4 }
//! ```
//!
//! Its effects may reach into the transitions on either side of the song: there they play
//! together with the transition's own, as the editor shows them.
//!
//! A loop plays a stretch of the song `count` times over before the song carries on, so the
//! song plays longer and everything after it in the set comes later. Loops lie in the song's
//! body, between the transition into it and the one out of it. Effects are on the song's own
//! grid: one inside a loop plays on its first pass, one after it plays later with the rest of
//! the song. Clips are on the grid the song is heard on (counting every pass), so a clip stays
//! where it was put over a loop's later passes.

use mix_types::EffectStmt;

use crate::SetError;
use crate::text::{self, Item};
use crate::transition::Clip;

/// The `play` settings a track edit keeps.
pub const TRACK_PROPS: [&str; 2] = ["gain_trim", "pitch_mode"];

/// Beats a loop must at least span.
pub const MIN_LOOP_BEATS: f64 = 0.0625;
const EPS: f64 = 1e-6;

/// A stretch of a song played `count` times over (its own beats, `start` to `end`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SongLoop {
    pub start: f64,
    pub end: f64,
    /// How many times it plays in all (at least 2).
    pub count: u32,
}

impl SongLoop {
    pub fn len(&self) -> f64 {
        self.end - self.start
    }

    /// Beats the loop adds to the song.
    pub fn extra(&self) -> f64 {
        self.len() * self.count.saturating_sub(1) as f64
    }

    fn read(src: &str, item: &Item) -> Result<SongLoop, SetError> {
        let body = item.body.ok_or_else(|| SetError::at(src, item.at, "`track loop` needs a `{ }` block".into()))?;
        let props = text::assigns(src, body)?;
        let need = |key: &str, v: Option<f64>| {
            v.ok_or_else(|| SetError::at(src, item.at, format!("`track loop` needs `{key}`")))
        };
        let start = need("start", text::want_beats(src, &props, "start")?)?;
        let end = need("end", text::want_beats(src, &props, "end")?)?;
        let count = need("count", text::want_number(src, &props, "count")?)?;
        if end - start < MIN_LOOP_BEATS {
            return Err(SetError::at(src, item.at, "a loop's `end` must come after its `start`".into()));
        }
        if count.fract() != 0.0 || !(2.0..=64.0).contains(&count) {
            return Err(SetError::at(src, item.at, "a loop's `count` is a whole number from 2 to 64".into()));
        }
        Ok(SongLoop { start, end, count: count as u32 })
    }
}

/// One stretch of a song as it plays: from `start` (beats on the grid the song is heard on,
/// counting every pass of its loops: the mix beat less the song's zero), at its own beat `cue`,
/// for `duration` beats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SongPart {
    pub start: f64,
    pub cue: f64,
    pub duration: f64,
}

impl SongPart {
    pub fn end(&self) -> f64 {
        self.start + self.duration
    }
}

/// The loops of `loops` that can play in a song heard from its own beat `from` to `to`: those
/// inside that stretch, one after another, in order. The rest come back second.
pub fn usable_loops(loops: &[SongLoop], from: f64, to: f64) -> (Vec<SongLoop>, Vec<SongLoop>) {
    let mut sorted = loops.to_vec();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    let (mut kept, mut left_out): (Vec<SongLoop>, Vec<SongLoop>) = (Vec::new(), Vec::new());
    for l in sorted {
        let fits = l.start >= from - EPS
            && l.end <= to + EPS
            && l.len() >= MIN_LOOP_BEATS - EPS
            && l.count >= 2
            && kept.last().is_none_or(|k| l.start >= k.end - EPS);
        if fits { kept.push(l) } else { left_out.push(l) }
    }
    (kept, left_out)
}

/// Where the song's own beat `beat` is heard, counting the passes of `loops` before it (sorted,
/// apart): inside a loop, its first pass.
pub fn heard_beat(loops: &[SongLoop], beat: f64) -> f64 {
    beat + loops.iter().filter(|l| l.end <= beat + EPS).map(SongLoop::extra).sum::<f64>()
}

/// Beats `loops` add to a song.
pub fn loops_extra(loops: &[SongLoop]) -> f64 {
    loops.iter().map(SongLoop::extra).sum()
}

/// A song heard from its own beat `cue` (heard there too) for `heard` beats in all, as parts:
/// straight stretches, each loop's passes one by one. `loops` are sorted and apart, after `cue`.
pub fn song_parts(cue: f64, heard: f64, loops: &[SongLoop]) -> Vec<SongPart> {
    let end = cue + heard;
    let mut parts: Vec<SongPart> = Vec::new();
    let (mut at, mut own) = (cue, cue);
    let mut push = |at: &mut f64, cue: f64, len: f64| {
        let len = len.min(end - *at);
        if len > EPS {
            parts.push(SongPart { start: *at, cue, duration: len });
            *at += len;
        }
    };
    for l in loops {
        push(&mut at, own, l.start - own);
        for _ in 0..l.count {
            push(&mut at, l.start, l.len());
        }
        own = l.end;
    }
    let rest = end - at;
    push(&mut at, own, rest);
    parts
}

/// The loops a song's parts play (each part's start, own beat and length, in order and back to
/// back): every jump back to an earlier beat, repeated until the song carries on. `Err` when a
/// part jumps some other way (forward, or back into a loop already played).
pub fn loops_of_parts(parts: &[SongPart]) -> Result<Vec<SongLoop>, String> {
    const TOL: f64 = 0.01;
    let mut loops: Vec<SongLoop> = Vec::new();
    // The furthest own beat heard so far, and the loop being repeated, if any.
    let mut reached = match parts.first() {
        Some(p) => p.cue + p.duration,
        None => return Ok(loops),
    };
    for w in parts.windows(2) {
        let (prev, next) = (&w[0], &w[1]);
        let prev_end = prev.cue + prev.duration;
        if (next.cue - prev_end).abs() <= TOL {
            // Carries on.
        } else if next.cue < prev_end - TOL {
            // A jump back: from where it was to `next.cue`. The same loop again, or a new one
            // starting after the last.
            let last = loops.last().copied();
            if let Some(l) = last.filter(|l| (l.start - next.cue).abs() <= TOL && (l.end - prev_end).abs() <= TOL) {
                loops.last_mut().expect("just seen").count = l.count + 1;
            } else if (prev_end - reached).abs() <= TOL
                && last.is_none_or(|l| next.cue >= l.end - TOL)
                && prev_end - next.cue >= MIN_LOOP_BEATS
            {
                loops.push(SongLoop { start: next.cue, end: prev_end, count: 2 });
            } else {
                return Err(format!("it jumps back from its beat {prev_end:.2} to {:.2}", next.cue));
            }
        } else {
            return Err(format!("it skips from its beat {prev_end:.2} to {:.2}", next.cue));
        }
        reached = reached.max(next.cue + next.duration);
    }
    Ok(loops)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackEdit {
    /// `play` settings, as written (`gain_trim`, `pitch_mode`).
    pub props: Vec<(String, String)>,
    /// Effects, on the song's own grid.
    pub effects: Vec<EffectStmt>,
    /// Extra audio on decks of its own; `start` is the song's beat where each comes in, on
    /// the grid the song is heard on (every pass of its loops counted).
    pub clips: Vec<Clip>,
    /// Stretches of the song played over, in order.
    pub loops: Vec<SongLoop>,
}

impl TrackEdit {
    pub fn is_empty(&self) -> bool {
        self.props.is_empty() && self.effects.is_empty() && self.clips.is_empty() && self.loops.is_empty()
    }

    /// Reads a `track { }`, `track clip "file" { }` or `track loop { }` item into this edit.
    pub(crate) fn read_item(&mut self, src: &str, item: &Item) -> Result<(), SetError> {
        if item.args.is_empty() {
            let body = item.body.ok_or_else(|| SetError::at(src, item.at, "`track` needs a `{ }` block".into()))?;
            let (props, effects) = text::props_and_effects(src, body)?;
            for a in &props {
                if !TRACK_PROPS.contains(&a.key.as_str()) {
                    return Err(SetError::at(
                        src,
                        item.at,
                        format!("a track edit can't set `{}` (only {})", a.key, TRACK_PROPS.join(", ")),
                    ));
                }
                self.props.push((a.key.clone(), text::lane_value_text(src, body, a).to_string()));
            }
            self.effects.extend(effects);
            return Ok(());
        }
        match text::ident_arg(src, item, 0)?.as_str() {
            "clip" => {
                let file = text::string_arg(src, item, 1)?;
                self.clips.push(Clip::parse(src, item, file)?);
                Ok(())
            }
            "loop" => {
                self.loops.push(SongLoop::read(src, item)?);
                Ok(())
            }
            _ => Err(SetError::at(
                src,
                item.at,
                "write `track { ... }`, `track clip \"file\" { ... }` or `track loop { ... }`".into(),
            )),
        }
    }

    /// The edit as `.set` file text (nothing when empty).
    pub(crate) fn to_text(&self) -> String {
        let mut out = String::new();
        if !self.props.is_empty() || !self.effects.is_empty() {
            out.push_str("track {\n");
            for (k, v) in &self.props {
                out.push_str(&format!("  {k} = {v}\n"));
            }
            for e in &self.effects {
                out.push_str(&format!("  {e}\n"));
            }
            out.push_str("}\n");
        }
        for c in &self.clips {
            out.push_str(&format!("track clip {}", c.body_text()));
        }
        for l in &self.loops {
            out.push_str(&format!(
                "track loop {{ start = {}  end = {}  count = {} }}\n",
                text::fmt_beats(l.start),
                text::fmt_beats(l.end),
                l.count
            ));
        }
        out
    }

    /// The edit's `play` setting `key`, if it has one.
    pub fn prop(&self, key: &str) -> Option<&str> {
        self.props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(start: f64, cue: f64, duration: f64) -> SongPart {
        SongPart { start, cue, duration }
    }

    #[test]
    fn a_loop_plays_its_stretch_over_and_the_song_carries_on_after() {
        let l = SongLoop { start: 64.0, end: 72.0, count: 3 };
        let parts = song_parts(16.0, 100.0 + l.extra(), &[l]);
        assert_eq!(
            parts,
            vec![
                part(16.0, 16.0, 48.0),
                part(64.0, 64.0, 8.0),
                part(72.0, 64.0, 8.0),
                part(80.0, 64.0, 8.0),
                part(88.0, 72.0, 44.0)
            ]
        );
        assert_eq!(heard_beat(&[l], 100.0), 116.0);
        assert_eq!(heard_beat(&[l], 66.0), 66.0);
        assert_eq!(loops_of_parts(&parts).unwrap(), vec![l]);
    }

    #[test]
    fn parts_that_carry_on_or_loop_twice_read_back_as_their_loops() {
        let (a, b) = (SongLoop { start: 32.0, end: 36.0, count: 2 }, SongLoop { start: 80.0, end: 96.0, count: 4 });
        let mut parts = song_parts(0.0, 128.0 + a.extra() + b.extra(), &[a, b]);
        // A plain split in the middle changes nothing.
        let p = parts.remove(0);
        parts.insert(0, part(p.start + 10.0, p.cue + 10.0, p.duration - 10.0));
        parts.insert(0, part(p.start, p.cue, 10.0));
        assert_eq!(loops_of_parts(&parts).unwrap(), vec![a, b]);
        // A jump forward is no loop.
        assert!(loops_of_parts(&[part(0.0, 0.0, 8.0), part(8.0, 16.0, 8.0)]).is_err());
    }

    #[test]
    fn loops_must_lie_in_the_body_one_after_another() {
        let l = |s: f64, e: f64| SongLoop { start: s, end: e, count: 2 };
        let (kept, out) = usable_loops(&[l(40.0, 48.0), l(8.0, 16.0), l(44.0, 52.0), l(90.0, 110.0)], 16.0, 100.0);
        assert_eq!(kept, vec![l(40.0, 48.0)]);
        assert_eq!(out.len(), 3);
    }
}
