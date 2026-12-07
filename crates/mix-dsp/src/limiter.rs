use crate::buffer::StereoBlock;

/// Lookahead stereo True-Peak Limiter (4x cubic-interpolated inter-sample peak detection).
pub struct TruePeakLimiter {
    ceiling_lin: f64,
    delay_l: Vec<f64>,
    delay_r: Vec<f64>,
    write_idx: usize,
    envelope: f64,
    attack_coeff: f64,
    release_coeff: f64,
    prev_l: [f64; 3],
    prev_r: [f64; 3],
}

impl TruePeakLimiter {
    pub fn new(sample_rate: u32, ceiling_dbtp: f64) -> Self {
        let lookahead_samples = ((sample_rate as f64 * 0.005).round() as usize).max(16);
        let attack_coeff = (-1.0 / (0.001 * sample_rate as f64)).exp();
        let release_coeff = (-1.0 / (0.080 * sample_rate as f64)).exp();

        Self {
            ceiling_lin: db_to_lin(ceiling_dbtp),
            delay_l: vec![0.0; lookahead_samples],
            delay_r: vec![0.0; lookahead_samples],
            write_idx: 0,
            envelope: 0.0,
            attack_coeff,
            release_coeff,
            prev_l: [0.0; 3],
            prev_r: [0.0; 3],
        }
    }

    pub fn set_ceiling_db(&mut self, ceiling_dbtp: f64) {
        self.ceiling_lin = db_to_lin(ceiling_dbtp);
    }

    pub fn latency_samples(&self) -> usize {
        self.delay_l.len()
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        let len = self.delay_l.len();
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let in_l = *l;
            let in_r = *r;

            let tp_l = estimate_true_peak_4x(&mut self.prev_l, in_l);
            let tp_r = estimate_true_peak_4x(&mut self.prev_r, in_r);
            let peak = tp_l.max(tp_r);

            if peak > self.envelope {
                self.envelope = crate::flush_denormal(peak + self.attack_coeff * (self.envelope - peak));
            } else {
                self.envelope = crate::flush_denormal(peak + self.release_coeff * (self.envelope - peak));
            }

            let gain = if self.envelope > self.ceiling_lin && self.envelope > 1e-12 {
                (self.ceiling_lin / self.envelope).min(1.0)
            } else {
                1.0
            };

            let delayed_l = self.delay_l[self.write_idx];
            let delayed_r = self.delay_r[self.write_idx];
            self.delay_l[self.write_idx] = in_l;
            self.delay_r[self.write_idx] = in_r;
            self.write_idx = (self.write_idx + 1) % len;

            // Hard safety clamp at ceiling in case of instantaneous transient step
            *l = (delayed_l * gain).clamp(-self.ceiling_lin, self.ceiling_lin);
            *r = (delayed_r * gain).clamp(-self.ceiling_lin, self.ceiling_lin);
        }
    }

    pub fn reset(&mut self) {
        self.delay_l.fill(0.0);
        self.delay_r.fill(0.0);
        self.envelope = 0.0;
        self.prev_l = [0.0; 3];
        self.prev_r = [0.0; 3];
    }
}

#[inline]
pub fn db_to_lin(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

#[inline]
fn estimate_true_peak_4x(hist: &mut [f64; 3], x3: f64) -> f64 {
    let x0 = hist[0];
    let x1 = hist[1];
    let x2 = hist[2];
    hist[0] = x1;
    hist[1] = x2;
    hist[2] = x3;

    let mut max_abs = x3.abs().max(x2.abs());
    // Catmull-Rom 4x oversampled sub-samples between x1 and x2
    for t in [0.25, 0.5, 0.75] {
        let t2 = t * t;
        let t3 = t2 * t;
        let v = 0.5
            * ((2.0 * x1)
                + (-x0 + x2) * t
                + (2.0 * x0 - 5.0 * x1 + 4.0 * x2 - x3) * t2
                + (-x0 + 3.0 * x1 - 3.0 * x2 + x3) * t3);
        max_abs = max_abs.max(v.abs());
    }
    max_abs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_enforces_true_peak_ceiling() {
        let mut limiter = TruePeakLimiter::new(48_000, -1.0);
        let ceiling = db_to_lin(-1.0);
        let mut block = StereoBlock::new(4096);
        for i in 0..4096 {
            let s = 1.8 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        limiter.process(&mut block);

        let max_out = block.left.iter().chain(block.right.iter()).fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(max_out <= ceiling + 1e-9, "limiter exceeded ceiling: {max_out} > {ceiling}");
    }

    #[test]
    fn limiter_passes_quiet_signal_and_releases_after_transient() {
        let mut limiter = TruePeakLimiter::new(48_000, -1.0);
        let mut quiet = StereoBlock::new(512);
        quiet.left.fill(0.1);
        quiet.right.fill(0.1);
        limiter.process(&mut quiet);
        assert!((quiet.left[500] - 0.1).abs() < 1e-6, "quiet signal should pass at unity");

        // Hit with a hot transient then feed a quiet block after release time (~10k samples = 200ms)
        let mut hot = StereoBlock::new(256);
        hot.left.fill(2.0);
        hot.right.fill(2.0);
        limiter.process(&mut hot);

        let mut recovery = StereoBlock::new(12_000);
        recovery.left.fill(0.1);
        recovery.right.fill(0.1);
        limiter.process(&mut recovery);
        assert!(
            (recovery.left[11_999] - 0.1).abs() < 1e-3,
            "limiter failed to release gain back to unity: got {}",
            recovery.left[11_999]
        );
    }
}
