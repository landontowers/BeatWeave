use serde::{Deserialize, Serialize};

use crate::error::MixError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub enum TempoCurveKind {
    #[default]
    Linear,
    SCurve,
    SCurveWeighted(f64),
}

/// A single tempo segment over beat range `[start_beat, end_beat)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempoSegment {
    pub start_beat: f64,
    /// `None` denotes an open-ended constant segment extending to infinity.
    pub end_beat: Option<f64>,
    pub start_bpm: f64,
    pub end_bpm: f64,
    pub curve: TempoCurveKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SamplePoint {
    beat: f64,
    time_sec: f64,
    bpm: f64,
}

/// Integral-based tempo map supporting constant segments and smooth BPM ramps
/// without cumulative rounding drift.
///
/// Serialized as its segments only: the lookup table is rebuilt from them on load. (It is 64
/// points per beat of every ramp, megabytes for a long set, and was sent with every snapshot.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(into = "TempoMapData", try_from = "TempoMapData")]
pub struct TempoMap {
    segments: Vec<TempoSegment>,
    /// Precomputed cumulative time lookup table for S-curve and multi-segment queries.
    lut: Vec<SamplePoint>,
}

/// What a [`TempoMap`] is stored and sent as.
#[derive(Serialize, Deserialize)]
struct TempoMapData {
    segments: Vec<TempoSegment>,
}

impl From<TempoMap> for TempoMapData {
    fn from(map: TempoMap) -> Self {
        TempoMapData { segments: map.segments }
    }
}

impl TryFrom<TempoMapData> for TempoMap {
    type Error = MixError;

    fn try_from(data: TempoMapData) -> Result<Self, MixError> {
        TempoMap::from_segments(data.segments)
    }
}

const SCURVE_SUBDIVISIONS_PER_BEAT: usize = 64;

impl TempoMap {
    pub fn constant(bpm: f64) -> Self {
        let bpm = bpm.max(1.0);
        Self {
            segments: vec![TempoSegment {
                start_beat: 0.0,
                end_beat: None,
                start_bpm: bpm,
                end_bpm: bpm,
                curve: TempoCurveKind::Linear,
            }],
            lut: vec![SamplePoint { beat: 0.0, time_sec: 0.0, bpm }],
        }
    }

    pub fn from_segments(mut segments: Vec<TempoSegment>) -> Result<Self, MixError> {
        if segments.is_empty() {
            return Err(MixError::InvalidTempoMap("tempo map must contain at least one segment".into()));
        }

        segments.sort_by(|a, b| a.start_beat.total_cmp(&b.start_beat));

        for (idx, seg) in segments.iter().enumerate() {
            if !seg.start_beat.is_finite()
                || !seg.start_bpm.is_finite()
                || !seg.end_bpm.is_finite()
                || seg.end_beat.is_some_and(|e| !e.is_finite())
            {
                return Err(MixError::InvalidTempoMap(format!("segment {idx} contains non-finite value")));
            }
            if seg.start_bpm <= 0.0 || seg.end_bpm <= 0.0 {
                return Err(MixError::InvalidTempoMap(format!("segment {idx} has non-positive BPM")));
            }
            if let Some(end) = seg.end_beat {
                if end <= seg.start_beat {
                    return Err(MixError::InvalidTempoMap(format!(
                        "segment {idx} end_beat ({end}) <= start_beat ({})",
                        seg.start_beat
                    )));
                }
            } else if idx + 1 != segments.len() {
                return Err(MixError::InvalidTempoMap("only the final tempo segment may be open-ended".into()));
            }
        }

        for pair in segments.windows(2) {
            let end = pair[0].end_beat.expect("non-final segment has end_beat");
            let next_start = pair[1].start_beat;
            if end > next_start + 1e-9 {
                return Err(MixError::InvalidTempoMap(format!(
                    "tempo segments at beats {end} and {next_start} overlap"
                )));
            }
            if next_start > end + 1e-9 {
                return Err(MixError::InvalidTempoMap(format!(
                    "gap between tempo segments at beats {end} and {next_start}"
                )));
            }
        }

        let mut lut = Vec::new();
        let mut cursor_time = 0.0_f64;

        for seg in &segments {
            lut.push(SamplePoint { beat: seg.start_beat, time_sec: cursor_time, bpm: seg.start_bpm });

            if let Some(end_beat) = seg.end_beat {
                let span = end_beat - seg.start_beat;
                match seg.curve {
                    TempoCurveKind::Linear => {
                        cursor_time += integrate_linear(seg.start_bpm, seg.end_bpm, span);
                    }
                    TempoCurveKind::SCurve => {
                        let steps = ((span * SCURVE_SUBDIVISIONS_PER_BEAT as f64).ceil() as usize).max(16);
                        let db = span / steps as f64;
                        let mut prev_bpm = seg.start_bpm;
                        for step in 1..=steps {
                            let u = step as f64 / steps as f64;
                            let s = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
                            let bpm = seg.start_bpm + (seg.end_bpm - seg.start_bpm) * s;
                            cursor_time += integrate_linear(prev_bpm, bpm, db);
                            if step < steps {
                                lut.push(SamplePoint {
                                    beat: seg.start_beat + step as f64 * db,
                                    time_sec: cursor_time,
                                    bpm,
                                });
                            }
                            prev_bpm = bpm;
                        }
                    }
                    TempoCurveKind::SCurveWeighted(tension) => {
                        let steps = ((span * SCURVE_SUBDIVISIONS_PER_BEAT as f64).ceil() as usize).max(16);
                        let db = span / steps as f64;
                        let mut prev_bpm = seg.start_bpm;
                        let curve = crate::automation::CurveType::SCurveWeighted { tension };
                        for step in 1..=steps {
                            let u = step as f64 / steps as f64;
                            let s = curve.shape(u);
                            let bpm = seg.start_bpm + (seg.end_bpm - seg.start_bpm) * s;
                            cursor_time += integrate_linear(prev_bpm, bpm, db);
                            if step < steps {
                                lut.push(SamplePoint {
                                    beat: seg.start_beat + step as f64 * db,
                                    time_sec: cursor_time,
                                    bpm,
                                });
                            }
                            prev_bpm = bpm;
                        }
                    }
                }
                lut.push(SamplePoint { beat: end_beat, time_sec: cursor_time, bpm: seg.end_bpm });
            }
        }

        Ok(Self { segments, lut })
    }

    pub fn segments(&self) -> &[TempoSegment] {
        &self.segments
    }

    /// True if every tempo segment overlapping `[start_beat, end_beat]` stays at `target_bpm` within `eps`.
    pub fn is_constant_at(&self, start_beat: f64, end_beat: f64, target_bpm: f64, eps: f64) -> bool {
        if end_beat <= start_beat {
            return (self.bpm_at_beat(start_beat) - target_bpm).abs() <= eps;
        }
        if start_beat < 0.0 && (self.segments[0].start_bpm - target_bpm).abs() > eps {
            return false;
        }
        for seg in &self.segments {
            let seg_end = seg.end_beat.unwrap_or(f64::INFINITY);
            if seg_end <= start_beat {
                continue;
            }
            if seg.start_beat >= end_beat {
                break;
            }
            if (seg.start_bpm - target_bpm).abs() > eps || (seg.end_bpm - target_bpm).abs() > eps {
                return false;
            }
        }
        true
    }

    /// Instantaneous BPM at `beat`.
    pub fn bpm_at_beat(&self, beat: f64) -> f64 {
        if beat <= 0.0 {
            return self.segments[0].start_bpm;
        }
        for seg in &self.segments {
            match seg.end_beat {
                Some(end) if beat >= end => continue,
                Some(end) => {
                    let u = ((beat - seg.start_beat) / (end - seg.start_beat)).clamp(0.0, 1.0);
                    return match seg.curve {
                        TempoCurveKind::Linear => seg.start_bpm + (seg.end_bpm - seg.start_bpm) * u,
                        TempoCurveKind::SCurve => {
                            let s = 0.5 - 0.5 * (std::f64::consts::PI * u).cos();
                            seg.start_bpm + (seg.end_bpm - seg.start_bpm) * s
                        }
                        TempoCurveKind::SCurveWeighted(tension) => {
                            let s = crate::automation::CurveType::SCurveWeighted { tension }.shape(u);
                            seg.start_bpm + (seg.end_bpm - seg.start_bpm) * s
                        }
                    };
                }
                None => return seg.start_bpm,
            }
        }
        self.segments.last().map(|s| s.end_bpm).unwrap_or(120.0)
    }

    /// Exact wall-clock time in seconds for a given beat position.
    pub fn beat_to_seconds(&self, beat: f64) -> f64 {
        if beat <= 0.0 {
            return beat * 60.0 / self.segments[0].start_bpm;
        }

        let last = self.lut.last().expect("lut non-empty");
        if beat >= last.beat {
            let tail_bpm = self.segments.last().map(|s| s.end_bpm).unwrap_or(last.bpm);
            return last.time_sec + (beat - last.beat) * 60.0 / tail_bpm;
        }

        let idx = self.lut.partition_point(|p| p.beat <= beat).saturating_sub(1);
        let p0 = &self.lut[idx];
        let p1 = &self.lut[(idx + 1).min(self.lut.len() - 1)];

        if (p1.beat - p0.beat).abs() < 1e-12 {
            return p0.time_sec;
        }

        let db = beat - p0.beat;
        let span = p1.beat - p0.beat;
        let bpm_at = p0.bpm + (p1.bpm - p0.bpm) * (db / span);
        p0.time_sec + integrate_linear(p0.bpm, bpm_at, db)
    }

    /// Exact beat position for a given wall-clock time in seconds.
    pub fn seconds_to_beat(&self, time_sec: f64) -> f64 {
        if time_sec <= 0.0 {
            return time_sec * self.segments[0].start_bpm / 60.0;
        }

        let last = self.lut.last().expect("lut non-empty");
        if time_sec >= last.time_sec {
            let tail_bpm = self.segments.last().map(|s| s.end_bpm).unwrap_or(last.bpm);
            return last.beat + (time_sec - last.time_sec) * tail_bpm / 60.0;
        }

        let idx = self.lut.partition_point(|p| p.time_sec <= time_sec).saturating_sub(1);
        let p0 = &self.lut[idx];
        let p1 = &self.lut[(idx + 1).min(self.lut.len() - 1)];

        let dt = time_sec - p0.time_sec;
        let span_b = p1.beat - p0.beat;
        if span_b.abs() < 1e-12 {
            return p0.beat;
        }

        invert_linear(p0.bpm, p1.bpm, span_b, dt) + p0.beat
    }

    pub fn beat_to_sample(&self, beat: f64, sample_rate: u32) -> f64 {
        self.beat_to_seconds(beat) * sample_rate as f64
    }

    pub fn sample_to_beat(&self, sample: f64, sample_rate: u32) -> f64 {
        self.seconds_to_beat(sample / sample_rate as f64)
    }
}

/// Exact integral of `60 / B(u)` from 0 to `db` where `B` varies linearly from `b0` to `b1`.
fn integrate_linear(b0: f64, b1: f64, db: f64) -> f64 {
    if db <= 0.0 {
        return 0.0;
    }
    let diff = b1 - b0;
    if diff.abs() < 1e-9 {
        return db * 60.0 / b0;
    }
    let slope = diff / db;
    (60.0 / slope) * (b1 / b0).ln()
}

/// Inverse of `integrate_linear`: given elapsed time `dt`, solve for `db` in `[0, span_b]`.
fn invert_linear(b0: f64, b1: f64, span_b: f64, dt: f64) -> f64 {
    if dt <= 0.0 {
        return 0.0;
    }
    let diff = b1 - b0;
    if diff.abs() < 1e-9 {
        return dt * b0 / 60.0;
    }
    let slope = diff / span_b;
    (b0 / slope) * ((slope * dt / 60.0).exp() - 1.0)
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_tempo_map_is_sent_as_its_segments_and_rebuilt() {
        let map = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(64.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 64.0,
                end_beat: Some(128.0),
                start_bpm: 120.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::SCurve,
            },
            TempoSegment {
                start_beat: 128.0,
                end_beat: None,
                start_bpm: 128.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::Linear,
            },
        ])
        .unwrap();
        let json = serde_json::to_string(&map).unwrap();
        assert!(!json.contains("lut") && json.len() < 600, "{json}");
        let back: TempoMap = serde_json::from_str(&json).unwrap();
        assert_eq!(back, map);
    }

    use super::*;

    #[test]
    fn constant_tempo_round_trip() {
        let tm = TempoMap::constant(120.0);
        assert!((tm.beat_to_seconds(4.0) - 2.0).abs() < 1e-9);
        assert!((tm.seconds_to_beat(2.0) - 4.0).abs() < 1e-9);
        assert!((tm.beat_to_sample(4.0, 48_000) - 96_000.0).abs() < 1e-6);
    }

    #[test]
    fn linear_ramp_round_trip_and_continuity() {
        let tm = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(16.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 16.0,
                end_beat: Some(32.0),
                start_bpm: 120.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 32.0,
                end_beat: None,
                start_bpm: 128.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::Linear,
            },
        ])
        .unwrap();

        for b in [0.0, 8.0, 16.0, 20.5, 24.0, 31.9, 32.0, 64.0] {
            let t = tm.beat_to_seconds(b);
            let b_back = tm.seconds_to_beat(t);
            assert!((b - b_back).abs() < 1e-6, "beat {b} -> {t}s -> {b_back}");
        }
        assert!((tm.bpm_at_beat(24.0) - 124.0).abs() < 1e-9);
    }

    #[test]
    fn scurve_ramp_round_trip() {
        let tm = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(32.0),
                start_bpm: 124.0,
                end_bpm: 130.0,
                curve: TempoCurveKind::SCurve,
            },
            TempoSegment {
                start_beat: 32.0,
                end_beat: None,
                start_bpm: 130.0,
                end_bpm: 130.0,
                curve: TempoCurveKind::Linear,
            },
        ])
        .unwrap();

        assert!((tm.bpm_at_beat(16.0) - 127.0).abs() < 1e-9);
        for i in 0..100 {
            let b = i as f64 * 0.5;
            let t = tm.beat_to_seconds(b);
            let b_back = tm.seconds_to_beat(t);
            assert!((b - b_back).abs() < 1e-4, "s-curve round-trip failed at beat {b}: got {b_back}");
        }
    }

    #[test]
    fn from_segments_validates_errors_and_handles_negative_and_tail() {
        assert!(TempoMap::from_segments(vec![]).is_err());
        assert!(
            TempoMap::from_segments(vec![TempoSegment {
                start_beat: 0.0,
                end_beat: None,
                start_bpm: 0.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            }])
            .is_err()
        );
        assert!(
            TempoMap::from_segments(vec![TempoSegment {
                start_beat: 8.0,
                end_beat: Some(4.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            }])
            .is_err()
        );
        assert!(
            TempoMap::from_segments(vec![
                TempoSegment {
                    start_beat: 0.0,
                    end_beat: None,
                    start_bpm: 120.0,
                    end_bpm: 120.0,
                    curve: TempoCurveKind::Linear,
                },
                TempoSegment {
                    start_beat: 8.0,
                    end_beat: None,
                    start_bpm: 125.0,
                    end_bpm: 125.0,
                    curve: TempoCurveKind::Linear,
                },
            ])
            .is_err()
        );

        let tm = TempoMap::constant(120.0);
        assert_eq!(tm.segments().len(), 1);
        assert!((tm.bpm_at_beat(-4.0) - 120.0).abs() < 1e-9);
        assert!((tm.beat_to_seconds(-2.0) + 1.0).abs() < 1e-9);
        assert!((tm.seconds_to_beat(-1.0) + 2.0).abs() < 1e-9);
        assert!((tm.sample_to_beat(96_000.0, 48_000) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn sample_round_trips_and_monotonic_multi_ramp_chain() {
        let tm = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(8.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 8.0,
                end_beat: Some(16.0),
                start_bpm: 120.0,
                end_bpm: 136.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 16.0,
                end_beat: Some(24.0),
                start_bpm: 136.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::SCurve,
            },
            TempoSegment {
                start_beat: 24.0,
                end_beat: None,
                start_bpm: 128.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::Linear,
            },
        ])
        .unwrap();

        let mut prev_sec = -1.0;
        for step in 0..=120 {
            let beat = step as f64 * 0.25;
            let sec = tm.beat_to_seconds(beat);
            assert!(sec > prev_sec, "non-monotonic time at beat {beat}");
            prev_sec = sec;

            let sample = tm.beat_to_sample(beat, 48_000);
            let round_beat = tm.sample_to_beat(sample, 48_000);
            assert!((beat - round_beat).abs() < 1e-4);
        }
        assert!((tm.bpm_at_beat(12.0) - 128.0).abs() < 1e-9);
        assert!((tm.bpm_at_beat(20.0) - 132.0).abs() < 1e-9);
        assert!((tm.bpm_at_beat(40.0) - 128.0).abs() < 1e-9);
    }

    #[test]
    fn from_segments_rejects_overlaps_and_gaps() {
        let overlap = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(32.0),
                start_bpm: 120.0,
                end_bpm: 128.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 16.0,
                end_beat: None,
                start_bpm: 124.0,
                end_bpm: 124.0,
                curve: TempoCurveKind::Linear,
            },
        ]);
        assert!(overlap.is_err());

        let gap = TempoMap::from_segments(vec![
            TempoSegment {
                start_beat: 0.0,
                end_beat: Some(8.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: TempoCurveKind::Linear,
            },
            TempoSegment {
                start_beat: 16.0,
                end_beat: None,
                start_bpm: 124.0,
                end_bpm: 124.0,
                curve: TempoCurveKind::Linear,
            },
        ]);
        assert!(gap.is_err());
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        fn curve_strategy() -> impl Strategy<Value = TempoCurveKind> {
            prop_oneof![
                Just(TempoCurveKind::Linear),
                Just(TempoCurveKind::SCurve),
                (1.0_f64..=4.0_f64).prop_map(TempoCurveKind::SCurveWeighted),
            ]
        }

        fn contiguous_chain() -> impl Strategy<Value = Vec<TempoSegment>> {
            proptest::collection::vec((8_u16..=48, 60.0_f64..=180.0_f64, 60.0_f64..=180.0_f64, curve_strategy()), 1..=4)
                .prop_map(|specs| {
                    let mut segs = Vec::with_capacity(specs.len() + 1);
                    let mut cursor = 0.0;
                    for (quarters, b0, b1, curve) in specs {
                        let len = quarters as f64 * 0.25;
                        let end = cursor + len;
                        segs.push(TempoSegment {
                            start_beat: cursor,
                            end_beat: Some(end),
                            start_bpm: b0,
                            end_bpm: b1,
                            curve,
                        });
                        cursor = end;
                    }
                    let tail_bpm = segs.last().map_or(120.0, |s| s.end_bpm);
                    segs.push(TempoSegment {
                        start_beat: cursor,
                        end_beat: None,
                        start_bpm: tail_bpm,
                        end_bpm: tail_bpm,
                        curve: TempoCurveKind::Linear,
                    });
                    segs
                })
        }

        fn broken_chain() -> impl Strategy<Value = Vec<TempoSegment>> {
            (2.0_f64..=24.0_f64, 40.0_f64..=200.0_f64, 40.0_f64..=200.0_f64, proptest::bool::ANY, 0.01_f64..=4.0_f64)
                .prop_map(|(len, b0, b1, is_gap, delta)| {
                    let second_start = if is_gap { len + delta } else { (len - delta.min(len * 0.5)).max(0.1) };
                    vec![
                        TempoSegment {
                            start_beat: 0.0,
                            end_beat: Some(len),
                            start_bpm: b0,
                            end_bpm: b1,
                            curve: TempoCurveKind::Linear,
                        },
                        TempoSegment {
                            start_beat: second_start,
                            end_beat: None,
                            start_bpm: b1,
                            end_bpm: b1,
                            curve: TempoCurveKind::Linear,
                        },
                    ]
                })
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 64,
                failure_persistence: None,
                ..ProptestConfig::default()
            })]

            #[test]
            fn time_is_the_integral_of_sixty_over_bpm(segs in contiguous_chain()) {
                let tm = TempoMap::from_segments(segs.clone()).unwrap();
                let end = segs.last().unwrap().start_beat + 8.0;
                let h = 1.0 / 256.0;
                let f = |b: f64| 60.0 / tm.bpm_at_beat(b);
                let mut t = 0.0;
                let mut b = 0.0;
                let mut prev_t = -1.0;
                while b + h <= end {
                    let f_end = 60.0 / tm.bpm_at_beat((b + h - 1e-12).max(b));
                    t += h / 6.0 * (f(b) + 4.0 * f(b + h * 0.5) + f_end);
                    b += h;
                    let mapped = tm.beat_to_seconds(b);
                    prop_assert!(mapped > prev_t, "non-monotonic time at beat {b}: {mapped} <= {prev_t}");
                    prev_t = mapped;
                    prop_assert!((mapped - t).abs() < 1e-4, "integral mismatch at {b}: {mapped} vs {t}");
                    prop_assert!((tm.seconds_to_beat(mapped) - b).abs() < 1e-6);
                }
            }

            #[test]
            fn overlapping_or_gapped_segments_are_rejected(segs in broken_chain()) {
                prop_assert!(TempoMap::from_segments(segs).is_err());
            }
        }
    }
}
