use crate::buffer::StereoBlock;
use crate::smoother::OnePoleSmoother;

/// Second-order biquad section in Direct Form II Transposed (`f64` state).
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn lowpass_butterworth(freq_hz: f64, sample_rate: u32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * freq_hz / sample_rate as f64;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let alpha = sin_w0 / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w0) * 0.5) / a0,
            b1: (1.0 - cos_w0) / a0,
            b2: ((1.0 - cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn highpass_butterworth(freq_hz: f64, sample_rate: u32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * freq_hz / sample_rate as f64;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let alpha = sin_w0 / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_w0) * 0.5) / a0,
            b1: -(1.0 + cos_w0) / a0,
            b2: ((1.0 + cos_w0) * 0.5) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn allpass_lr2(freq_hz: f64, sample_rate: u32) -> Self {
        let w0 = 2.0 * std::f64::consts::PI * freq_hz / sample_rate as f64;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let alpha = sin_w0 / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - alpha) / a0,
            b1: (-2.0 * cos_w0) / a0,
            b2: (1.0 + alpha) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = crate::flush_denormal(self.b1 * x - self.a1 * y + self.z2);
        self.z2 = crate::flush_denormal(self.b2 * x - self.a2 * y);
        y
    }

    fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// 4th-order Linkwitz-Riley (24 dB/oct) crossover filter pair for one channel.
#[derive(Debug, Clone)]
struct Lr4Channel {
    low_lp1: Biquad,
    low_lp2: Biquad,
    low_ap_hi: Biquad,
    mid_hp1: Biquad,
    mid_hp2: Biquad,
    high_lp1: Biquad,
    high_lp2: Biquad,
    high_hp1: Biquad,
    high_hp2: Biquad,
}

impl Lr4Channel {
    fn new(low_mid_hz: f64, mid_high_hz: f64, sample_rate: u32) -> Self {
        Self {
            low_lp1: Biquad::lowpass_butterworth(low_mid_hz, sample_rate),
            low_lp2: Biquad::lowpass_butterworth(low_mid_hz, sample_rate),
            low_ap_hi: Biquad::allpass_lr2(mid_high_hz, sample_rate),
            mid_hp1: Biquad::highpass_butterworth(low_mid_hz, sample_rate),
            mid_hp2: Biquad::highpass_butterworth(low_mid_hz, sample_rate),
            high_lp1: Biquad::lowpass_butterworth(mid_high_hz, sample_rate),
            high_lp2: Biquad::lowpass_butterworth(mid_high_hz, sample_rate),
            high_hp1: Biquad::highpass_butterworth(mid_high_hz, sample_rate),
            high_hp2: Biquad::highpass_butterworth(mid_high_hz, sample_rate),
        }
    }

    #[inline]
    fn split_and_sum(&mut self, x: f64, g_low: f64, g_mid: f64, g_high: f64) -> f64 {
        let low_raw = self.low_lp2.process(self.low_lp1.process(x));
        // Phase-align low band with the mid/high crossover using an LR2 allpass.
        let low = self.low_ap_hi.process(low_raw);

        let mid_high = self.mid_hp2.process(self.mid_hp1.process(x));
        let mid = self.high_lp2.process(self.high_lp1.process(mid_high));
        let high = self.high_hp2.process(self.high_hp1.process(mid_high));

        low * g_low + mid * g_mid + high * g_high
    }

    fn reset(&mut self) {
        self.low_lp1.reset();
        self.low_lp2.reset();
        self.low_ap_hi.reset();
        self.mid_hp1.reset();
        self.mid_hp2.reset();
        self.high_lp1.reset();
        self.high_lp2.reset();
        self.high_hp1.reset();
        self.high_hp2.reset();
    }
}

/// 3-Band DJ True-Kill Isolator EQ (24 dB/oct Linkwitz-Riley).
/// Band gains are linear: `0.0` = full kill (-inf dB), `1.0` = unity (0 dB), `>1.0` = boost.
pub struct IsolatorEq3 {
    left: Lr4Channel,
    right: Lr4Channel,
    low_gain: OnePoleSmoother,
    mid_gain: OnePoleSmoother,
    high_gain: OnePoleSmoother,
}

impl IsolatorEq3 {
    pub fn new(sample_rate: u32) -> Self {
        Self::with_crossovers(250.0, 2_500.0, sample_rate)
    }

    pub fn with_crossovers(low_mid_hz: f64, mid_high_hz: f64, sample_rate: u32) -> Self {
        Self {
            left: Lr4Channel::new(low_mid_hz, mid_high_hz, sample_rate),
            right: Lr4Channel::new(low_mid_hz, mid_high_hz, sample_rate),
            low_gain: OnePoleSmoother::new(1.0, 8.0, sample_rate),
            mid_gain: OnePoleSmoother::new(1.0, 8.0, sample_rate),
            high_gain: OnePoleSmoother::new(1.0, 8.0, sample_rate),
        }
    }

    pub fn set_gains(&mut self, low: f64, mid: f64, high: f64) {
        self.low_gain.set_target(low.clamp(0.0, 4.0));
        self.mid_gain.set_target(mid.clamp(0.0, 4.0));
        self.high_gain.set_target(high.clamp(0.0, 4.0));
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let gl = self.low_gain.next();
            let gm = self.mid_gain.next();
            let gh = self.high_gain.next();
            *l = self.left.split_and_sum(*l, gl, gm, gh);
            *r = self.right.split_and_sum(*r, gl, gm, gh);
        }
    }

    pub fn reset(&mut self) {
        self.left.reset();
        self.right.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lr4_isolator_sums_flat_at_unity() {
        let sr = 48_000;
        let mut eq = IsolatorEq3::new(sr);
        let mut block = StereoBlock::new(4096);
        for i in 0..4096 {
            let t = i as f64 / sr as f64;
            // Multi-tone across low, mid, and high bands
            let s = 0.3 * (2.0 * std::f64::consts::PI * 80.0 * t).sin()
                + 0.3 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()
                + 0.3 * (2.0 * std::f64::consts::PI * 6000.0 * t).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        let orig = block.left.clone();
        eq.process(&mut block);

        // After initial filter transient settles, output energy should match input energy.
        let in_energy: f64 = orig[2048..].iter().map(|x| x * x).sum();
        let out_energy: f64 = block.left[2048..].iter().map(|x| x * x).sum();
        let ratio_db = 10.0 * (out_energy / in_energy).log10();
        assert!(ratio_db.abs() < 0.05, "unity LR4 gain error: {ratio_db} dB");
    }

    #[test]
    fn lr4_isolator_kills_low_band() {
        let sr = 48_000;
        let mut eq = IsolatorEq3::new(sr);
        eq.low_gain.snap(0.0);
        eq.set_gains(0.0, 1.0, 1.0);

        let mut block = StereoBlock::new(4096);
        for i in 0..4096 {
            let t = i as f64 / sr as f64;
            let s = (2.0 * std::f64::consts::PI * 50.0 * t).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        eq.process(&mut block);
        let peak = block.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(peak < 0.01, "50 Hz should be killed, got peak {peak}");
    }

    #[test]
    fn lr4_isolator_kills_mid_high_and_boosts() {
        let sr = 48_000;
        let run = |gains: (f64, f64, f64), freq: f64| -> f64 {
            let mut eq = IsolatorEq3::new(sr);
            eq.low_gain.snap(gains.0);
            eq.mid_gain.snap(gains.1);
            eq.high_gain.snap(gains.2);
            eq.set_gains(gains.0, gains.1, gains.2);
            let mut block = StereoBlock::new(4096);
            for i in 0..4096 {
                let s = (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin();
                block.left[i] = s;
                block.right[i] = s;
            }
            eq.process(&mut block);
            block.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()))
        };

        let mid_kill = run((1.0, 0.0, 1.0), 790.0);
        assert!(mid_kill < 0.05, "mid kill failed: {mid_kill}");
        let high_kill = run((1.0, 1.0, 0.0), 9000.0);
        assert!(high_kill < 0.02, "high kill failed: {high_kill}");
        let boosted = run((2.0, 1.0, 1.0), 60.0);
        assert!(boosted > 1.85 && boosted < 2.1, "expected ~2x low boost, got {boosted}");
    }
}
