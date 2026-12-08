use serde::{Deserialize, Serialize};

use crate::ir::{AstOrigin, ParamTarget};
use crate::tempo::TempoMap;

/// Resolved timeline coordinate for a keyframe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TimelineTime {
    pub beat: f64,
    pub sample: u64,
}

impl TimelineTime {
    pub fn from_beat(beat: f64, tempo_map: &TempoMap, sample_rate: u32) -> Self {
        let sample = tempo_map.beat_to_sample(beat, sample_rate).max(0.0).round() as u64;
        Self { beat, sample }
    }

    pub fn from_sample(sample: u64, tempo_map: &TempoMap, sample_rate: u32) -> Self {
        let beat = tempo_map.sample_to_beat(sample as f64, sample_rate);
        Self { beat, sample }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum CurveType {
    #[default]
    Linear,
    SCurve,
    /// Symmetric S-curve whose steepness scales with `tension` (`1.0` = linear, `> 1.0` = steeper S).
    SCurveWeighted {
        tension: f64,
    },
    Exponential {
        tension: f64,
    },
    Logarithmic {
        tension: f64,
    },
    Step,
}

impl CurveType {
    /// Interpolates normalized progress `u` in `[0.0, 1.0]`.
    pub fn shape(&self, u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        match *self {
            CurveType::Linear => u,
            CurveType::SCurve => 0.5 - 0.5 * (std::f64::consts::PI * u).cos(),
            CurveType::SCurveWeighted { tension } => {
                let p = tension.clamp(0.1, 16.0);
                if (p - 1.0).abs() < 1e-6 || u <= 0.0 || u >= 1.0 {
                    u
                } else {
                    let a = u.powf(p);
                    let b = (1.0 - u).powf(p);
                    a / (a + b)
                }
            }
            CurveType::Exponential { tension } => {
                let p = tension.max(0.01);
                u.powf(p)
            }
            CurveType::Logarithmic { tension } => {
                let p = tension.max(0.01);
                1.0 - (1.0 - u).powf(p)
            }
            CurveType::Step => {
                if u >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
        }
    }
}

fn default_connected() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub time: TimelineTime,
    pub value: f64,
    pub curve: CurveType,
    pub origin: Option<AstOrigin>,
    /// Whether this keyframe connects backward from the preceding keyframe on the lane.
    #[serde(default = "default_connected")]
    pub connect_prev: bool,
    /// Whether this keyframe connects forward to the next keyframe on the lane.
    #[serde(default = "default_connected")]
    pub connect_next: bool,
}

impl Keyframe {
    pub fn connected(time: TimelineTime, value: f64, curve: CurveType, origin: Option<AstOrigin>) -> Self {
        Self { time, value, curve, origin, connect_prev: true, connect_next: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutomationTrack {
    pub target: ParamTarget,
    pub default_value: f64,
    pub keyframes: Vec<Keyframe>,
}

impl AutomationTrack {
    pub fn new(target: ParamTarget, default_value: f64) -> Self {
        Self { target, default_value, keyframes: Vec::new() }
    }

    /// Whether segment `(keyframes[idx], keyframes[idx + 1])` is connected by a curve.
    pub fn is_connected_segment(&self, idx: usize) -> bool {
        idx + 1 < self.keyframes.len() && self.keyframes[idx].connect_next && self.keyframes[idx + 1].connect_prev
    }

    /// Whether `sample` lies inside any connected effect region or equals a keyframe sample.
    /// Always false for a track with no keyframes, and false inside disconnected gaps.
    pub fn spans_sample(&self, sample: u64) -> bool {
        if self.keyframes.is_empty() {
            return false;
        }
        let p = self.keyframes.partition_point(|k| k.time.sample <= sample);
        if p == 0 {
            return false;
        }
        if self.keyframes[p - 1].time.sample == sample {
            return true;
        }
        p < self.keyframes.len() && self.is_connected_segment(p - 1)
    }

    /// Evaluates the curve at an exact sample index.
    ///
    /// Before the first keyframe the value is the default. Inside a disconnected gap or after the
    /// last keyframe it returns the default again for an effect
    /// ([`ParamTarget::is_contained_effect`]), and holds the last value for a setting.
    pub fn evaluate_at_sample(&self, sample: u64) -> f64 {
        if self.keyframes.is_empty() {
            return self.default_value;
        }
        if sample < self.keyframes[0].time.sample {
            return self.default_value;
        }
        if sample == self.keyframes[0].time.sample {
            return self.keyframes[0].value;
        }
        let last = &self.keyframes[self.keyframes.len() - 1];
        if sample > last.time.sample && self.target.is_contained_effect() {
            return self.default_value;
        }
        if sample >= last.time.sample {
            return last.value;
        }

        let idx = self.keyframes.partition_point(|k| k.time.sample <= sample).saturating_sub(1);
        let k0 = &self.keyframes[idx];
        if sample == k0.time.sample {
            return k0.value;
        }
        if !self.is_connected_segment(idx) {
            return if self.target.is_contained_effect() { self.default_value } else { k0.value };
        }
        let k1 = &self.keyframes[idx + 1];

        let span = k1.time.sample.saturating_sub(k0.time.sample);
        if span == 0 {
            return k1.value;
        }

        let u = (sample - k0.time.sample) as f64 / span as f64;
        let shaped = k0.curve.shape(u);
        k0.value + (k1.value - k0.value) * shaped
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::ParamTarget;

    #[test]
    fn evaluates_linear_and_scurve_keyframes() {
        let tm = TempoMap::constant(120.0); // 24000 samples per beat at 48kHz
        let mut track = AutomationTrack::new(ParamTarget::DeckFader { deck: "A".into() }, 1.0);
        track.keyframes = vec![
            Keyframe::connected(TimelineTime::from_beat(0.0, &tm, 48_000), 0.5, CurveType::Linear, None),
            Keyframe::connected(TimelineTime::from_beat(2.0, &tm, 48_000), 1.0, CurveType::SCurve, None),
            Keyframe::connected(TimelineTime::from_beat(4.0, &tm, 48_000), 0.0, CurveType::Linear, None),
        ];

        assert!((track.evaluate_at_sample(0) - 0.5).abs() < 1e-9);
        assert!((track.evaluate_at_sample(24_000) - 0.75).abs() < 1e-9);
        assert!((track.evaluate_at_sample(48_000) - 1.0).abs() < 1e-9);
        assert!((track.evaluate_at_sample(72_000) - 0.5).abs() < 1e-9);
        assert!((track.evaluate_at_sample(96_000) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn effects_end_at_their_last_point_and_settings_hold() {
        let tm = TempoMap::constant(120.0); // 24000 samples per beat at 48kHz
        let points = |values: &[(f64, f64)]| -> Vec<Keyframe> {
            values
                .iter()
                .map(|&(beat, value)| {
                    Keyframe::connected(TimelineTime::from_beat(beat, &tm, 48_000), value, CurveType::Linear, None)
                })
                .collect()
        };

        // A fade-out to silence: no effect before it, and none after its last point either.
        let mut fader = AutomationTrack::new(ParamTarget::DeckFader { deck: "A".into() }, 1.0);
        fader.keyframes = points(&[(4.0, 1.0), (8.0, 0.0)]);
        assert_eq!(fader.evaluate_at_sample(0), 1.0);
        assert!((fader.evaluate_at_sample(144_000) - 0.5).abs() < 1e-9);
        assert_eq!(fader.evaluate_at_sample(192_000), 0.0);
        assert_eq!(fader.evaluate_at_sample(192_001), 1.0);
        assert!(fader.spans_sample(96_000) && fader.spans_sample(192_000));
        assert!(!fader.spans_sample(95_999) && !fader.spans_sample(192_001));

        // A lone point has no extent.
        let mut send = AutomationTrack::new(ParamTarget::DeckSend { deck: "A".into(), bus: "echo".into() }, 0.0);
        send.keyframes = points(&[(2.0, 0.5)]);
        assert_eq!(send.evaluate_at_sample(48_000), 0.5);
        assert_eq!(send.evaluate_at_sample(48_001), 0.0);

        // Settings hold their last value.
        let mut mode = AutomationTrack::new(ParamTarget::DeckFilterMode { deck: "A".into() }, 0.0);
        mode.keyframes = points(&[(2.0, 2.0)]);
        assert_eq!(mode.evaluate_at_sample(1_000_000), 2.0);
        let mut rate = AutomationTrack::new(
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "gate".into(), param: "rate".into() },
            0.5,
        );
        rate.keyframes = points(&[(2.0, 0.25)]);
        assert_eq!(rate.evaluate_at_sample(1_000_000), 0.25);
        let mut gate = AutomationTrack::new(
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "gate".into(), param: "mix".into() },
            0.0,
        );
        gate.keyframes = points(&[(2.0, 1.0), (3.0, 1.0)]);
        assert_eq!(gate.evaluate_at_sample(1_000_000), 0.0);
    }

    #[test]
    fn curve_types_and_edge_cases() {
        assert!((CurveType::Linear.shape(-0.5) - 0.0).abs() < 1e-9);
        assert!((CurveType::Linear.shape(1.5) - 1.0).abs() < 1e-9);
        assert!((CurveType::Exponential { tension: 2.0 }.shape(0.5) - 0.25).abs() < 1e-9);
        assert!((CurveType::Logarithmic { tension: 2.0 }.shape(0.5) - 0.75).abs() < 1e-9);
        assert!((CurveType::SCurveWeighted { tension: 1.0 }.shape(0.25) - 0.25).abs() < 1e-9);
        assert!((CurveType::SCurveWeighted { tension: 3.0 }.shape(0.5) - 0.5).abs() < 1e-9);
        assert!(CurveType::SCurveWeighted { tension: 3.0 }.shape(0.25) < 0.05);
        assert!(CurveType::SCurveWeighted { tension: 3.0 }.shape(0.75) > 0.95);
        assert!((CurveType::Step.shape(0.99) - 0.0).abs() < 1e-9);
        assert!((CurveType::Step.shape(1.0) - 1.0).abs() < 1e-9);

        let tm = TempoMap::constant(120.0);
        let t = TimelineTime::from_sample(24_000, &tm, 48_000);
        assert!((t.beat - 1.0).abs() < 1e-9);

        let empty = AutomationTrack::new(ParamTarget::Crossfader, -0.25);
        assert!((empty.evaluate_at_sample(12345) + 0.25).abs() < 1e-9);
        assert!(!empty.spans_sample(0));
    }

    #[test]
    fn duplicate_timestamps_and_shaped_segments() {
        let tm = TempoMap::constant(120.0); // 24000 samples / beat at 48kHz
        let mut track = AutomationTrack::new(ParamTarget::DeckSend { deck: "A".into(), bus: "reverb".into() }, 0.0);
        // Step-like instant jump at beat 2 followed by exponential fade back to 0 at beat 4
        track.keyframes = vec![
            Keyframe::connected(TimelineTime::from_beat(2.0, &tm, 48_000), 0.2, CurveType::Linear, None),
            Keyframe::connected(
                TimelineTime::from_beat(2.0, &tm, 48_000),
                1.0,
                CurveType::Exponential { tension: 2.0 },
                None,
            ),
            Keyframe::connected(TimelineTime::from_beat(4.0, &tm, 48_000), 0.0, CurveType::Linear, None),
        ];

        // First keyframe value applies at exact start sample; after beat 2, second keyframe governs
        assert!((track.evaluate_at_sample(48_000) - 0.2).abs() < 1e-9);
        // Midpoint between beat 2 (48k) and beat 4 (96k) is sample 72_000 -> u = 0.5 -> shaped = 0.25 -> 1.0 + (-1.0)*0.25 = 0.75
        assert!((track.evaluate_at_sample(72_000) - 0.75).abs() < 1e-9);
        assert!((track.evaluate_at_sample(96_000) - 0.0).abs() < 1e-9);
        assert!((track.evaluate_at_sample(96_001) - 0.0).abs() < 1e-9);
    }

    #[test]
    fn disconnected_regions_and_unconnected_points_leave_gaps_neutral() {
        let tm = TempoMap::constant(120.0); // 24000 samples / beat at 48kHz
        let pt = |beat: f64, value: f64, connect_prev: bool, connect_next: bool| Keyframe {
            time: TimelineTime::from_beat(beat, &tm, 48_000),
            value,
            curve: CurveType::Linear,
            origin: None,
            connect_prev,
            connect_next,
        };
        let mut track =
            AutomationTrack::new(ParamTarget::DeckEq { deck: "A".into(), band: crate::ir::EqBand::Low }, 1.0);
        // Region 1: 2b..4b (1 -> 0), isolated point at 6b (0.3), Region 2: 8b..10b (0 -> 0.5)
        track.keyframes = vec![
            pt(2.0, 1.0, false, true),
            pt(4.0, 0.0, true, false),
            pt(6.0, 0.3, false, false),
            pt(8.0, 0.0, false, true),
            pt(10.0, 0.5, true, false),
        ];
        assert_eq!(track.evaluate_at_sample(24_000), 1.0); // before Region 1
        assert!((track.evaluate_at_sample(72_000) - 0.5).abs() < 1e-9); // inside Region 1
        assert_eq!(track.evaluate_at_sample(96_000), 0.0); // exact end of Region 1
        assert_eq!(track.evaluate_at_sample(120_000), 1.0); // gap after Region 1 -> neutral default
        assert_eq!(track.evaluate_at_sample(144_000), 0.3); // exact sample of unconnected point
        assert_eq!(track.evaluate_at_sample(168_000), 1.0); // gap before Region 2 -> neutral default
        assert!((track.evaluate_at_sample(216_000) - 0.25).abs() < 1e-9); // inside Region 2
        assert_eq!(track.evaluate_at_sample(240_001), 1.0); // after Region 2

        assert!(track.spans_sample(72_000));
        assert!(track.spans_sample(96_000));
        assert!(!track.spans_sample(120_000));
        assert!(track.spans_sample(144_000));
        assert!(!track.spans_sample(168_000));
        assert!(track.spans_sample(216_000));
    }
}
