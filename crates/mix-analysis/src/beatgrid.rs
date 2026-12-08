//! Constant-tempo beatgrid refinement.
//!
//! Beat trackers are reliable where there are drums and unreliable elsewhere: they drift
//! through beatless intros and breakdowns, and can come out of a breakdown locked to the
//! off-beat. The renderer places audio on a single constant grid (`first_downbeat + n * period`),
//! so this module finds the one grid that the most detected beats agree on, ignoring the rest,
//! and then decides which beat of the bar is the downbeat from the audio itself.

/// Detected beats farther than this from the grid are treated as tracker errors.
const INLIER_TOL_SEC: f64 = 0.012;
/// Tempo search range around the median inter-beat interval (±).
const PERIOD_SEARCH_FRAC: f64 = 0.015;
/// Snap to an integer BPM only if that moves no grid beat by more than this.
const SNAP_MAX_DRIFT_SEC: f64 = 0.003;
/// Beats per bar (4/4 only, matching `BeatGrid::time_signature`).
const BEATS_PER_BAR: i64 = 4;

/// A constant-tempo grid: beat `k` is at `origin + k * period` seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridFit {
    /// Seconds per beat.
    pub period: f64,
    /// Time of grid beat 0. Any grid point; not necessarily a downbeat.
    pub origin: f64,
    /// Fraction of detected beats that lie on the grid.
    pub inlier_ratio: f64,
    /// Fraction of the detected beats' time span covered by runs of consecutive beats that
    /// agree with this tempo, on the beat or half a beat off (a tracker locked to the off-beat
    /// still confirms the tempo).
    pub covered_ratio: f64,
    /// RMS distance of on-grid beats from the grid, seconds.
    pub rms_sec: f64,
}

impl GridFit {
    pub fn bpm(&self) -> f64 {
        60.0 / self.period
    }

    pub fn beat_time(&self, k: i64) -> f64 {
        self.origin + k as f64 * self.period
    }

    /// Nearest grid index to time `t`.
    pub fn index_of(&self, t: f64) -> i64 {
        ((t - self.origin) / self.period).round() as i64
    }

    /// Whether the fit is trustworthy enough to replace the tracker's own output.
    pub fn is_reliable(&self) -> bool {
        self.inlier_ratio >= 0.3 && self.covered_ratio >= 0.5 && self.rms_sec <= 0.008
    }

    /// Earliest grid time `>= 0` whose index is `downbeat_phase` modulo 4.
    pub fn first_downbeat_sec(&self, downbeat_phase: i64) -> f64 {
        let mut k = (-self.origin / self.period).ceil() as i64;
        while self.beat_time(k) < 0.0 {
            k += 1;
        }
        k += (downbeat_phase - k).rem_euclid(BEATS_PER_BAR);
        self.beat_time(k)
    }
}

/// Finds the constant-tempo grid most detected beats agree on.
///
/// Returns `None` if there are too few beats to say anything.
pub fn fit_constant_grid(beats: &[f64]) -> Option<GridFit> {
    if beats.len() < 16 {
        return None;
    }
    let mut ibis: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0.0).collect();
    if ibis.len() < 8 {
        return None;
    }
    ibis.sort_by(f64::total_cmp);
    let p0 = ibis[ibis.len() / 2];
    let span = beats[beats.len() - 1] - beats[0];
    let span_beats = (span / p0).max(1.0);

    // Hough-style search: for each candidate period, histogram the beats' phases and take the
    // densest phase. Step the period finely enough that accumulated drift across the whole
    // track stays below half the inlier tolerance.
    let step = (0.5 * INLIER_TOL_SEC / span_beats).max(1e-7);
    let (lo, hi) = (p0 * (1.0 - PERIOD_SEARCH_FRAC), p0 * (1.0 + PERIOD_SEARCH_FRAC));
    let mut best: Option<(usize, f64, f64)> = None; // (count, period, origin)
    let mut period = lo;
    let mut hist: Vec<usize> = Vec::new();
    while period <= hi {
        let bins = ((period / INLIER_TOL_SEC).floor() as usize).max(4);
        hist.clear();
        hist.resize(bins, 0);
        for &t in beats {
            let ph = (t / period).rem_euclid(1.0);
            hist[((ph * bins as f64) as usize).min(bins - 1)] += 1;
        }
        // Two adjacent bins span one tolerance width; slide circularly.
        for b in 0..bins {
            let count = hist[b] + hist[(b + 1) % bins];
            if best.is_none_or(|(c, _, _)| count > c) {
                let origin = (b + 1) as f64 / bins as f64 * period;
                best = Some((count, period, origin));
            }
        }
        period += step;
    }
    let (_, mut period, mut origin) = best?;

    // Least-squares refinement on the on-grid beats.
    let mut inliers: Vec<(f64, f64)> = Vec::new();
    for _ in 0..6 {
        inliers = beats
            .iter()
            .filter_map(|&t| {
                let k = ((t - origin) / period).round();
                ((t - (origin + k * period)).abs() < INLIER_TOL_SEC).then_some((k, t))
            })
            .collect();
        if inliers.len() < 8 {
            return None;
        }
        let (a, b) = line_fit(&inliers)?;
        origin = a;
        period = b;
    }

    let rms_sec = residual_rms(&inliers, origin, period);
    let fits_tempo = |t: f64| {
        let off = (t - origin).rem_euclid(0.5 * period);
        off.min(0.5 * period - off) < INLIER_TOL_SEC
    };
    let covered: f64 = beats
        .windows(2)
        .filter(|w| fits_tempo(w[0]) && fits_tempo(w[1]) && w[1] - w[0] < 1.5 * period)
        .map(|w| w[1] - w[0])
        .sum();
    Some(GridFit {
        period,
        origin,
        inlier_ratio: inliers.len() as f64 / beats.len() as f64,
        covered_ratio: if span > 0.0 { covered / span } else { 0.0 },
        rms_sec,
    })
}

/// Snaps the tempo to the nearest integer BPM when that moves no on-grid beat by more than
/// `SNAP_MAX_DRIFT_SEC`; produced dance music is almost always an integer BPM.
pub fn snap_to_integer_bpm(fit: GridFit, beats: &[f64]) -> GridFit {
    let snapped_period = 60.0 / fit.bpm().round();
    let inliers: Vec<(f64, f64)> = beats
        .iter()
        .filter_map(|&t| {
            let k = fit.index_of(t);
            ((t - fit.beat_time(k)).abs() < INLIER_TOL_SEC).then_some((k as f64, t))
        })
        .collect();
    if inliers.len() < 2 {
        return fit;
    }
    // Keep the grid pinned at the centre of the on-grid beats, where the fit is most certain.
    let k_mid = inliers.iter().map(|p| p.0).sum::<f64>() / inliers.len() as f64;
    let k_extent = inliers.iter().map(|p| (p.0 - k_mid).abs()).fold(0.0_f64, f64::max);
    if (snapped_period - fit.period).abs() * k_extent > SNAP_MAX_DRIFT_SEC {
        return fit;
    }
    let origin = inliers.iter().map(|&(k, t)| t - k * snapped_period).sum::<f64>() / inliers.len() as f64;
    let rms_sec = residual_rms(&inliers, origin, snapped_period);
    if rms_sec > fit.rms_sec + 0.001 {
        return fit;
    }
    GridFit { period: snapped_period, origin, rms_sec, ..fit }
}

/// Votes for each beat-in-bar position (grid index modulo 4) being the downbeat.
///
/// In dance music, drops, bass entries and returns from breakdowns land on beat 1, so each
/// beat-to-beat rise in low-band energy votes for its position, weighted by the rise in dB.
/// (Comparing single beats keeps each step on one position; wider windows smear it across
/// neighbouring beats.)
pub fn downbeat_phase_votes(
    left: &[f64],
    right: &[f64],
    sample_rate: u32,
    fit: &GridFit,
) -> [f64; BEATS_PER_BAR as usize] {
    let energies = low_band_beat_energies_db(left, right, sample_rate, fit);
    let mut votes = [0.0_f64; BEATS_PER_BAR as usize];
    for pair in energies.windows(2) {
        let ((_, before), (k, after)) = (pair[0], pair[1]);
        let rise = after - before;
        if rise >= MIN_RISE_DB {
            votes[k.rem_euclid(BEATS_PER_BAR) as usize] += rise;
        }
    }
    votes
}

const MIN_RISE_DB: f64 = 6.0;

/// The downbeat phase from [`downbeat_phase_votes`], or `None` if the vote is too weak or too
/// close to call.
pub fn downbeat_phase_from_audio(left: &[f64], right: &[f64], sample_rate: u32, fit: &GridFit) -> Option<i64> {
    let votes = downbeat_phase_votes(left, right, sample_rate, fit);
    let mut order: Vec<usize> = (0..votes.len()).collect();
    order.sort_by(|&a, &b| votes[b].total_cmp(&votes[a]));
    let (top, second) = (votes[order[0]], votes[order[1]]);
    (top >= 2.0 * MIN_RISE_DB && top >= 1.5 * second).then_some(order[0] as i64)
}

/// Majority beat-in-bar phase of the tracker's own downbeats, as a fallback.
pub fn downbeat_phase_from_tracker(downbeats: &[f64], fit: &GridFit) -> Option<i64> {
    let mut votes = [0usize; BEATS_PER_BAR as usize];
    for &t in downbeats {
        let k = fit.index_of(t);
        if (t - fit.beat_time(k)).abs() < INLIER_TOL_SEC {
            votes[k.rem_euclid(BEATS_PER_BAR) as usize] += 1;
        }
    }
    let (phase, &count) = votes.iter().enumerate().max_by_key(|(_, c)| **c)?;
    (count > 0).then_some(phase as i64)
}

/// `(grid index, low-band energy in dB)` for every whole grid beat inside the audio, in one
/// streaming pass. The low band (two cascaded one-pole low-passes at 150 Hz) is kick and bass,
/// not pads or hats.
fn low_band_beat_energies_db(left: &[f64], right: &[f64], sample_rate: u32, fit: &GridFit) -> Vec<(i64, f64)> {
    let sr = sample_rate as f64;
    let n = left.len().min(right.len());
    let a = 1.0 - (-2.0 * std::f64::consts::PI * 150.0 / sr).exp();
    let sample_at = |t: f64| (t * sr).round().max(0.0) as usize;

    let mut out = Vec::new();
    let mut k = (-fit.origin / fit.period).ceil() as i64;
    let (mut start, mut end) = (sample_at(fit.beat_time(k)), sample_at(fit.beat_time(k + 1)));
    let (mut s1, mut s2, mut acc) = (0.0_f64, 0.0_f64, 0.0_f64);
    for i in 0..n {
        let x = 0.5 * (left[i] + right[i]);
        s1 += a * (x - s1);
        s2 += a * (s1 - s2);
        if i == end {
            if end > start {
                let mean_sq = acc / (end - start) as f64;
                out.push((k, 10.0 * mean_sq.max(1e-12).log10()));
            }
            k += 1;
            (start, end) = (end, sample_at(fit.beat_time(k + 1)));
            acc = 0.0;
        }
        if i >= start {
            acc += s2 * s2;
        }
    }
    out
}

fn line_fit(points: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = points.len() as f64;
    let sx: f64 = points.iter().map(|p| p.0).sum();
    let sy: f64 = points.iter().map(|p| p.1).sum();
    let sxx: f64 = points.iter().map(|p| p.0 * p.0).sum();
    let sxy: f64 = points.iter().map(|p| p.0 * p.1).sum();
    let denom = n * sxx - sx * sx;
    if denom.abs() < 1e-12 {
        return None;
    }
    let slope = (n * sxy - sx * sy) / denom;
    Some(((sy - slope * sx) / n, slope))
}

fn residual_rms(points: &[(f64, f64)], origin: f64, period: f64) -> f64 {
    if points.is_empty() {
        return 0.0;
    }
    let ss: f64 = points.iter().map(|&(k, t)| (t - (origin + k * period)).powi(2)).sum();
    (ss / points.len() as f64).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    const P140: f64 = 60.0 / 140.0;

    /// Deterministic ±1 ms tracker jitter.
    fn jitter(i: usize) -> f64 {
        0.001 * (((i * 7919) % 13) as f64 - 6.0) / 6.0
    }

    /// Beats the way a tracker reports a 140 BPM track whose grid starts at 0.007 s:
    /// a fast-drifting beatless intro, a drum section, a slow-drifting breakdown, a section
    /// locked half a beat off, and a final drum section on the grid.
    fn tracker_beats_140() -> Vec<f64> {
        let mut beats = Vec::new();
        let mut t = 0.75;
        while t < 20.0 {
            beats.push(t);
            t += 0.420; // ~143 BPM
        }
        let on_grid = |k: usize| 0.007 + k as f64 * P140 + jitter(k);
        beats.extend((47..140).map(on_grid)); // 20 s .. 60 s
        let mut t = on_grid(140);
        while t < 75.0 {
            t += 0.441; // ~136 BPM
            beats.push(t);
        }
        beats.extend((176..257).map(|k| on_grid(k) + 0.5 * P140)); // 75 s .. 110 s, off-beat
        beats.extend((257..350).map(on_grid)); // 110 s .. 150 s
        beats
    }

    #[test]
    fn recovers_grid_despite_drift_and_offbeat_section() {
        let beats = tracker_beats_140();
        let fit = fit_constant_grid(&beats).expect("fit");
        assert!(fit.is_reliable(), "{fit:?}");
        assert!((fit.bpm() - 140.0).abs() < 0.01, "bpm {}", fit.bpm());
        assert!(fit.rms_sec < 0.002, "rms {}", fit.rms_sec);

        let snapped = snap_to_integer_bpm(fit, &beats);
        assert_eq!(snapped.bpm(), 140.0);
        let phase_err = (snapped.origin - 0.007).rem_euclid(P140);
        assert!(phase_err.min(P140 - phase_err) < 0.001, "origin {}", snapped.origin);
    }

    #[test]
    fn snaps_only_when_no_beat_moves() {
        let grid = |bpm: f64| -> Vec<f64> { (0..400).map(|k| 0.1 + k as f64 * 60.0 / bpm + jitter(k)).collect() };
        let near = grid(139.999);
        let snapped = snap_to_integer_bpm(fit_constant_grid(&near).unwrap(), &near);
        assert_eq!(snapped.bpm(), 140.0);

        let half = grid(127.5);
        let fit = fit_constant_grid(&half).unwrap();
        let kept = snap_to_integer_bpm(fit, &half);
        assert!((kept.bpm() - 127.5).abs() < 0.01, "bpm {}", kept.bpm());
    }

    #[test]
    fn rejects_material_without_a_steady_tempo() {
        // Tempo ramps from 120 to 132 BPM over the track.
        let mut beats = Vec::new();
        let mut t = 0.0;
        for i in 0..400 {
            let bpm = 120.0 + 12.0 * i as f64 / 400.0;
            t += 60.0 / bpm;
            beats.push(t);
        }
        assert!(fit_constant_grid(&beats).is_none_or(|fit| !fit.is_reliable()));
    }

    #[test]
    fn first_downbeat_is_earliest_matching_grid_point_at_or_after_zero() {
        let fit = GridFit {
            period: P140,
            origin: 0.007 + P140, // grid index 0 is the second beat
            inlier_ratio: 1.0,
            covered_ratio: 1.0,
            rms_sec: 0.0,
        };
        // Index -1 (phase 3) is at 0.007 s.
        assert!((fit.first_downbeat_sec(3) - 0.007).abs() < 1e-12);
        // Phase 0 is index 0, one beat later.
        assert!((fit.first_downbeat_sec(0) - (0.007 + P140)).abs() < 1e-12);
        // A grid point just before zero is skipped.
        let early = GridFit { origin: -0.002, ..fit };
        assert!((early.first_downbeat_sec(0) - (-0.002 + 4.0 * P140)).abs() < 1e-12);
    }

    /// Bass that enters on grid phase 1, with 2-beat stops before each return, over kicks.
    fn bass_sections_audio(sr: u32, fit: &GridFit) -> (Vec<f64>, Vec<f64>) {
        let n_beats = 96;
        let len = (fit.beat_time(n_beats) * sr as f64) as usize;
        let mut mono = vec![0.0_f64; len];
        for (i, s) in mono.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let k = ((t - fit.origin) / fit.period).floor() as i64;
            let in_beat = t - fit.beat_time(k);
            let kick = 0.4 * (-in_beat / 0.03).exp() * (2.0 * std::f64::consts::PI * 55.0 * in_beat).sin();
            // Bass on for beats 17..47 and 49..95, i.e. entries at phase 1; 47..48 is a stop.
            let bass_on = (17..47).contains(&k) || (49..95).contains(&k);
            let bass = if bass_on { 0.5 * (2.0 * std::f64::consts::PI * 45.0 * t).sin() } else { 0.0 };
            // Kicks only once the drums start, so the intro has no low end at all.
            *s = if k >= 17 { kick + bass } else { 0.0 } + 0.05 * (2.0 * std::f64::consts::PI * 440.0 * t).sin();
        }
        (mono.clone(), mono)
    }

    #[test]
    fn downbeat_vote_follows_bass_entries() {
        let sr = 8_000;
        let fit = GridFit { period: P140, origin: 0.2, inlier_ratio: 1.0, covered_ratio: 1.0, rms_sec: 0.0 };
        let (l, r) = bass_sections_audio(sr, &fit);
        assert_eq!(downbeat_phase_from_audio(&l, &r, sr, &fit), Some(1));
        assert!((fit.first_downbeat_sec(1) - (0.2 + P140)).abs() < 1e-12);
    }

    #[test]
    fn downbeat_vote_abstains_on_flat_material() {
        let sr = 8_000;
        let fit = GridFit { period: P140, origin: 0.0, inlier_ratio: 1.0, covered_ratio: 1.0, rms_sec: 0.0 };
        let tone: Vec<f64> = (0..sr as usize * 20)
            .map(|i| 0.3 * (2.0 * std::f64::consts::PI * 60.0 * i as f64 / sr as f64).sin())
            .collect();
        assert_eq!(downbeat_phase_from_audio(&tone, &tone, sr, &fit), None);
    }

    #[test]
    fn tracker_fallback_uses_majority_downbeat_phase() {
        let fit = GridFit { period: P140, origin: 0.0, inlier_ratio: 1.0, covered_ratio: 1.0, rms_sec: 0.0 };
        let downbeats: Vec<f64> = (0..30).map(|b| (2 + 4 * b) as f64 * P140).collect();
        assert_eq!(downbeat_phase_from_tracker(&downbeats, &fit), Some(2));
    }
}
