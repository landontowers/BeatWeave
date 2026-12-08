//! Typed representation of effect statements used in transitions and setlists.

use std::fmt;

use crate::ir::StemKind;

/// Formats a beat count cleanly (`32b`, `-4b`, `564.48b`).
pub fn format_beats(beat: f64) -> String {
    let clean = if beat.abs() < 0.00005 { 0.0 } else { beat };
    let s = format!("{clean:.4}");
    let s = if s.contains('.') {
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        if trimmed == "-0" { "0" } else { trimmed }
    } else {
        s.as_str()
    };
    format!("{s}b")
}

/// A beat-domain timestamp inside an effect statement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeatTime {
    pub beats: f64,
    /// Written with a leading `+` (relative to the enclosing `at` block, or lane zero).
    pub relative: bool,
}

impl BeatTime {
    pub fn abs(beats: f64) -> Self {
        Self { beats, relative: false }
    }

    pub fn rel(beats: f64) -> Self {
        Self { beats, relative: true }
    }
}

impl fmt::Display for BeatTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = format_beats(self.beats);
        if self.relative && !s.starts_with('-') { write!(f, "+{s}") } else { f.write_str(&s) }
    }
}

/// One destination leg of a [`EffectStmt::Ramp`].
#[derive(Debug, Clone, PartialEq)]
pub struct EffectRampLeg {
    pub to_val: String,
    pub to_at: BeatTime,
    pub curve: Option<String>,
}

/// A parsed effect statement inside a song, transition lane, or extra clip.
#[derive(Debug, Clone, PartialEq)]
pub enum EffectStmt {
    Set { param: String, value: String, at: Option<BeatTime>, isolated: bool },
    Ramp { param: String, from_val: String, from_at: BeatTime, legs: Vec<EffectRampLeg> },
    UsePreset { name: String, deck: Option<String>, at: Option<BeatTime> },
    AtBlock { at: BeatTime, body: Vec<EffectStmt> },
    Other(String),
}

impl EffectStmt {
    /// Earliest and latest beat where something happens in this statement (from lane zero).
    pub fn time_range(&self) -> Option<(f64, f64)> {
        self.time_range_with_anchor(0.0)
    }

    fn time_range_with_anchor(&self, anchor: f64) -> Option<(f64, f64)> {
        let resolve = |t: BeatTime| if t.relative { anchor + t.beats } else { t.beats };
        match self {
            EffectStmt::Set { at, .. } | EffectStmt::UsePreset { at, .. } => {
                let b = resolve((*at)?);
                Some((b, b))
            }
            EffectStmt::Ramp { from_at, legs, .. } => {
                let mut lo = resolve(*from_at);
                let mut hi = lo;
                for leg in legs {
                    let b = resolve(leg.to_at);
                    lo = lo.min(b);
                    hi = hi.max(b);
                }
                Some((lo, hi))
            }
            EffectStmt::AtBlock { at, body } => {
                let block_at = resolve(*at);
                let mut lo = f64::INFINITY;
                let mut hi = f64::NEG_INFINITY;
                let mut any = false;
                for s in body {
                    if let Some((slo, shi)) = s.time_range_with_anchor(block_at) {
                        lo = lo.min(slo);
                        hi = hi.max(shi);
                        any = true;
                    }
                }
                any.then_some((lo, hi))
            }
            EffectStmt::Other(_) => None,
        }
    }

    /// Maps every beat time `b` (from lane zero) to `f(b)`, using arithmetic instead of text spans.
    /// Relative times inside an `at` block stay relative to the block's new time.
    pub fn map_times(&self, f: &dyn Fn(f64) -> f64) -> Self {
        self.map_times_anchored(None, f)
    }

    fn map_times_anchored(&self, anchor: Option<(f64, f64)>, f: &dyn Fn(f64) -> f64) -> Self {
        let map_time = |t: BeatTime| -> BeatTime {
            match anchor {
                Some((old_a, new_a)) if t.relative => BeatTime::rel(f(old_a + t.beats) - new_a),
                _ => BeatTime::abs(f(t.beats)),
            }
        };
        match self {
            EffectStmt::Set { param, value, at, isolated } => EffectStmt::Set {
                param: param.clone(),
                value: value.clone(),
                at: at.map(map_time),
                isolated: *isolated,
            },
            EffectStmt::Ramp { param, from_val, from_at, legs } => EffectStmt::Ramp {
                param: param.clone(),
                from_val: from_val.clone(),
                from_at: map_time(*from_at),
                legs: legs
                    .iter()
                    .map(|l| EffectRampLeg {
                        to_val: l.to_val.clone(),
                        to_at: map_time(l.to_at),
                        curve: l.curve.clone(),
                    })
                    .collect(),
            },
            EffectStmt::UsePreset { name, deck, at } => {
                EffectStmt::UsePreset { name: name.clone(), deck: deck.clone(), at: at.map(map_time) }
            }
            EffectStmt::AtBlock { at, body } => {
                let old_a = match anchor {
                    Some((old_parent, _)) if at.relative => old_parent + at.beats,
                    _ => at.beats,
                };
                let new_a = f(old_a);
                let new_at = match anchor {
                    Some((_, new_parent)) if at.relative => BeatTime::rel(new_a - new_parent),
                    _ => BeatTime::abs(new_a),
                };
                EffectStmt::AtBlock {
                    at: new_at,
                    body: body.iter().map(|s| s.map_times_anchored(Some((old_a, new_a)), f)).collect(),
                }
            }
            EffectStmt::Other(raw) => EffectStmt::Other(raw.clone()),
        }
    }

    /// Shifts every beat time by `offset` beats.
    pub fn shift(&self, offset: f64) -> Self {
        self.map_times(&|b| b + offset)
    }

    /// Aims an unqualified deck parameter (`eq.low`) or preset (`use preset p`) at `deck`.
    pub fn aim_at_deck(&self, deck: &str) -> Self {
        let aim_param = |p: &str| -> String {
            if p.starts_with("deck[") || p.starts_with("bus[") || p == "crossfader" || p == "tempo" {
                p.to_string()
            } else {
                format!("deck[{deck}].{p}")
            }
        };
        match self {
            EffectStmt::Set { param, value, at, isolated } => {
                EffectStmt::Set { param: aim_param(param), value: value.clone(), at: *at, isolated: *isolated }
            }
            EffectStmt::Ramp { param, from_val, from_at, legs } => EffectStmt::Ramp {
                param: aim_param(param),
                from_val: from_val.clone(),
                from_at: *from_at,
                legs: legs.clone(),
            },
            EffectStmt::UsePreset { name, deck: existing, at } => EffectStmt::UsePreset {
                name: name.clone(),
                deck: existing.clone().or_else(|| Some(deck.to_string())),
                at: *at,
            },
            EffectStmt::AtBlock { at, body } => {
                EffectStmt::AtBlock { at: *at, body: body.iter().map(|s| s.aim_at_deck(deck)).collect() }
            }
            EffectStmt::Other(raw) => EffectStmt::Other(raw.clone()),
        }
    }

    /// Rewrites a stem lane's `fader` statement onto `stem.<kind>`.
    pub fn with_stem_fader(&self, stem: StemKind) -> Result<Self, String> {
        let stem_param = format!("stem.{}", stem.as_str());
        match self {
            EffectStmt::Set { param, value, at, isolated } if param == "fader" => {
                Ok(EffectStmt::Set { param: stem_param, value: value.clone(), at: *at, isolated: *isolated })
            }
            EffectStmt::Ramp { param, from_val, from_at, legs } if param == "fader" => Ok(EffectStmt::Ramp {
                param: stem_param,
                from_val: from_val.clone(),
                from_at: *from_at,
                legs: legs.clone(),
            }),
            EffectStmt::AtBlock { at, body } => {
                let mapped = body.iter().map(|s| s.with_stem_fader(stem)).collect::<Result<Vec<_>, _>>()?;
                Ok(EffectStmt::AtBlock { at: *at, body: mapped })
            }
            _ => Err(format!("a stem lane can only change the stem's level (`fader`), not `{self}`")),
        }
    }

    /// If this statement sets/ramps `stem.<kind>` (or `<kind>`), returns `(kind, fader_stmt)`.
    pub fn extract_stem_fader(&self) -> Option<(StemKind, Self)> {
        let find_stem = |param: &str| -> Option<StemKind> {
            let name = param.strip_prefix("stem.").unwrap_or(param);
            StemKind::ALL.into_iter().find(|s| s.as_str() == name)
        };
        match self {
            EffectStmt::Set { param, value, at, isolated } => find_stem(param).map(|stem| {
                (stem, EffectStmt::Set { param: "fader".into(), value: value.clone(), at: *at, isolated: *isolated })
            }),
            EffectStmt::Ramp { param, from_val, from_at, legs } => find_stem(param).map(|stem| {
                (
                    stem,
                    EffectStmt::Ramp {
                        param: "fader".into(),
                        from_val: from_val.clone(),
                        from_at: *from_at,
                        legs: legs.clone(),
                    },
                )
            }),
            _ => None,
        }
    }
}

impl fmt::Display for EffectStmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EffectStmt::Set { param, value, at, isolated } => {
                let verb = if *isolated { "point" } else { "set" };
                write!(f, "{verb} {param} = {value}")?;
                if let Some(t) = at {
                    write!(f, " at {t}")?;
                }
                Ok(())
            }
            EffectStmt::Ramp { param, from_val, from_at, legs } => {
                write!(f, "ramp {param} from {from_val} at {from_at}")?;
                for leg in legs {
                    write!(f, " to {} at {}", leg.to_val, leg.to_at)?;
                    if let Some(curve) = &leg.curve {
                        write!(f, " curve {curve}")?;
                    }
                }
                Ok(())
            }
            EffectStmt::UsePreset { name, deck, at } => {
                write!(f, "use preset {name}")?;
                if let Some(d) = deck {
                    write!(f, " on deck {d}")?;
                }
                if let Some(t) = at {
                    write!(f, " at {t}")?;
                }
                Ok(())
            }
            EffectStmt::AtBlock { at, body } => {
                write!(f, "at {at} {{")?;
                for s in body {
                    write!(f, " {s}")?;
                }
                write!(f, " }}")
            }
            EffectStmt::Other(raw) => f.write_str(raw),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arithmetic_shift_and_at_block_relative_times_stay_exact() {
        let ramp = EffectStmt::Ramp {
            param: "eq.low".into(),
            from_val: "100%".into(),
            from_at: BeatTime::abs(15.0),
            legs: vec![EffectRampLeg {
                to_val: "0%".into(),
                to_at: BeatTime::abs(17.0),
                curve: Some("s_curve".into()),
            }],
        };
        assert_eq!(ramp.time_range(), Some((15.0, 17.0)));
        assert_eq!(ramp.shift(100.0).to_string(), "ramp eq.low from 100% at 115b to 0% at 117b curve s_curve");

        let at = EffectStmt::AtBlock {
            at: BeatTime::abs(4.0),
            body: vec![EffectStmt::Set {
                param: "fader".into(),
                value: "0%".into(),
                at: Some(BeatTime::rel(4.0)),
                isolated: false,
            }],
        };
        assert_eq!(at.time_range(), Some((8.0, 8.0)));
        assert_eq!(at.shift(64.0).to_string(), "at 68b { set fader = 0% at +4b }");
        assert_eq!(at.map_times(&|b| b * 2.0).to_string(), "at 8b { set fader = 0% at +8b }");
        assert_eq!(at.map_times(&|b| b - 12.0).to_string(), "at -8b { set fader = 0% at +4b }");
    }
}
