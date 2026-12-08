use crate::buffer::StereoBlock;
use crate::smoother::OnePoleSmoother;

/// Tempo-synced stereo ping-pong delay with one-pole high-cut damping in the feedback loop.
pub struct StereoPingPongDelay {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    write_idx: usize,
    delay_samples: OnePoleSmoother,
    feedback: OnePoleSmoother,
    damping: f64,
    lp_l: f64,
    lp_r: f64,
}

impl StereoPingPongDelay {
    pub fn new(sample_rate: u32, max_delay_sec: f64) -> Self {
        let cap = ((sample_rate as f64 * max_delay_sec).ceil() as usize).max(1);
        let default_delay = (sample_rate as f64 * 0.375).min(cap as f64 - 1.0);
        Self {
            sample_rate,
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            write_idx: 0,
            delay_samples: OnePoleSmoother::new(default_delay, 25.0, sample_rate),
            feedback: OnePoleSmoother::new(0.45, 10.0, sample_rate),
            damping: 0.35,
            lp_l: 0.0,
            lp_r: 0.0,
        }
    }

    pub fn set_tempo_synced(&mut self, bpm: f64, beats: f64, feedback: f64, damping: f64) {
        let sec = (beats.max(0.0625) * 60.0) / bpm.max(20.0);
        let samples = (sec * self.sample_rate as f64).clamp(1.0, (self.buf_l.len() - 2) as f64);
        self.delay_samples.set_target(samples);
        self.feedback.set_target(feedback.clamp(0.0, 0.95));
        self.damping = damping.clamp(0.0, 0.95);
    }

    /// Processes a send bus in-place (input is wet send accumulation; output is 100% wet return).
    pub fn process_wet(&mut self, block: &mut StereoBlock) {
        let len = self.buf_l.len();
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let delay = self.delay_samples.next();
            let fb = self.feedback.next();

            let d_int = delay.floor() as usize;
            let frac = delay - d_int as f64;
            let idx0 = (self.write_idx + len - d_int) % len;
            let idx1 = (idx0 + len - 1) % len;

            let tap_l = self.buf_l[idx0] * (1.0 - frac) + self.buf_l[idx1] * frac;
            let tap_r = self.buf_r[idx0] * (1.0 - frac) + self.buf_r[idx1] * frac;

            self.lp_l = crate::flush_denormal(tap_l * (1.0 - self.damping) + self.lp_l * self.damping);
            self.lp_r = crate::flush_denormal(tap_r * (1.0 - self.damping) + self.lp_r * self.damping);

            let in_l = *l;
            let in_r = *r;

            // Cross-feedback for ping-pong stereo spread
            self.buf_l[self.write_idx] = crate::flush_denormal(in_l + self.lp_r * fb);
            self.buf_r[self.write_idx] = crate::flush_denormal(in_r + self.lp_l * fb);

            *l = tap_l;
            *r = tap_r;

            self.write_idx = (self.write_idx + 1) % len;
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.lp_l = 0.0;
        self.lp_r = 0.0;
    }
}

#[derive(Debug, Clone)]
struct CombFilter {
    buf: Vec<f64>,
    idx: usize,
    filter_store: f64,
}

impl CombFilter {
    fn new(size: usize) -> Self {
        Self { buf: vec![0.0; size.max(1)], idx: 0, filter_store: 0.0 }
    }

    #[inline]
    fn process(&mut self, input: f64, feedback: f64, damp: f64) -> f64 {
        let output = self.buf[self.idx];
        self.filter_store = crate::flush_denormal(output * (1.0 - damp) + self.filter_store * damp);
        self.buf[self.idx] = crate::flush_denormal(input + self.filter_store * feedback);
        self.idx = (self.idx + 1) % self.buf.len();
        output
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
        self.filter_store = 0.0;
    }
}

#[derive(Debug, Clone)]
struct AllpassFilter {
    buf: Vec<f64>,
    idx: usize,
}

impl AllpassFilter {
    fn new(size: usize) -> Self {
        Self { buf: vec![0.0; size.max(1)], idx: 0 }
    }

    #[inline]
    fn process(&mut self, input: f64) -> f64 {
        let buf_out = self.buf[self.idx];
        let output = -input + buf_out;
        self.buf[self.idx] = crate::flush_denormal(input + buf_out * 0.5);
        self.idx = (self.idx + 1) % self.buf.len();
        output
    }

    fn reset(&mut self) {
        self.buf.fill(0.0);
    }
}

/// Algorithmic DJ hall/plate stereo reverb (`f64`) with pre-delay and input low-cut for send buses.
pub struct StereoReverb {
    predelay_l: Vec<f64>,
    predelay_r: Vec<f64>,
    predelay_idx: usize,
    hp_coeff: f64,
    hp_in_l: f64,
    hp_out_l: f64,
    hp_in_r: f64,
    hp_out_r: f64,
    combs_l: Vec<CombFilter>,
    combs_r: Vec<CombFilter>,
    allpasses_l: Vec<AllpassFilter>,
    allpasses_r: Vec<AllpassFilter>,
    room_size: f64,
    damping: f64,
}

impl StereoReverb {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f64;
        let scale = sr / 44_100.0;
        let comb_tunings = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
        let allpass_tunings = [556, 441, 341, 225];
        let stereo_spread = 29;

        // ~22 ms pre-delay keeps drum/vocal transients clear ahead of the lush tail
        let predelay_len = ((0.022 * sr).round() as usize).max(1);
        // ~150 Hz 1-pole high-pass prevents sub-bass muddiness in the reverb tank
        let hp_coeff = (-2.0 * std::f64::consts::PI * 150.0 / sr).exp();

        let combs_l = comb_tunings.iter().map(|&t| CombFilter::new((t as f64 * scale).round() as usize)).collect();
        let combs_r = comb_tunings
            .iter()
            .map(|&t| CombFilter::new(((t + stereo_spread) as f64 * scale).round() as usize))
            .collect();
        let allpasses_l =
            allpass_tunings.iter().map(|&t| AllpassFilter::new((t as f64 * scale).round() as usize)).collect();
        let allpasses_r = allpass_tunings
            .iter()
            .map(|&t| AllpassFilter::new(((t + stereo_spread) as f64 * scale).round() as usize))
            .collect();

        Self {
            predelay_l: vec![0.0; predelay_len],
            predelay_r: vec![0.0; predelay_len],
            predelay_idx: 0,
            hp_coeff,
            hp_in_l: 0.0,
            hp_out_l: 0.0,
            hp_in_r: 0.0,
            hp_out_r: 0.0,
            combs_l,
            combs_r,
            allpasses_l,
            allpasses_r,
            room_size: 0.89,
            damping: 0.24,
        }
    }

    pub fn set_params(&mut self, room_size: f64, damping: f64) {
        self.room_size = room_size.clamp(0.1, 0.96);
        self.damping = damping.clamp(0.0, 0.95);
    }

    pub fn process_wet(&mut self, block: &mut StereoBlock) {
        let input_gain = 0.055;
        let wet_gain = 1.65;
        let pd_len = self.predelay_l.len();

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            // 150 Hz high-pass on send input
            let hpf_l = crate::flush_denormal(self.hp_coeff * (self.hp_out_l + *l - self.hp_in_l));
            self.hp_in_l = *l;
            self.hp_out_l = hpf_l;

            let hpf_r = crate::flush_denormal(self.hp_coeff * (self.hp_out_r + *r - self.hp_in_r));
            self.hp_in_r = *r;
            self.hp_out_r = hpf_r;

            // Stereo pre-delay
            let delayed_l = self.predelay_l[self.predelay_idx];
            let delayed_r = self.predelay_r[self.predelay_idx];
            self.predelay_l[self.predelay_idx] = hpf_l;
            self.predelay_r[self.predelay_idx] = hpf_r;
            self.predelay_idx = (self.predelay_idx + 1) % pd_len;

            // Stereo cross-feed preserves spatial width while diffusing across both channels
            let drive_l = (delayed_l * 0.75 + delayed_r * 0.25) * input_gain;
            let drive_r = (delayed_r * 0.75 + delayed_l * 0.25) * input_gain;

            let mut out_l = 0.0;
            let mut out_r = 0.0;

            for c in &mut self.combs_l {
                out_l += c.process(drive_l, self.room_size, self.damping);
            }
            for c in &mut self.combs_r {
                out_r += c.process(drive_r, self.room_size, self.damping);
            }
            for ap in &mut self.allpasses_l {
                out_l = ap.process(out_l);
            }
            for ap in &mut self.allpasses_r {
                out_r = ap.process(out_r);
            }

            *l = out_l * wet_gain;
            *r = out_r * wet_gain;
        }
    }

    pub fn reset(&mut self) {
        self.predelay_l.fill(0.0);
        self.predelay_r.fill(0.0);
        self.predelay_idx = 0;
        self.hp_in_l = 0.0;
        self.hp_out_l = 0.0;
        self.hp_in_r = 0.0;
        self.hp_out_r = 0.0;
        for c in &mut self.combs_l {
            c.reset();
        }
        for c in &mut self.combs_r {
            c.reset();
        }
        for ap in &mut self.allpasses_l {
            ap.reset();
        }
        for ap in &mut self.allpasses_r {
            ap.reset();
        }
    }
}

/// Tempo-synced stereo ping-pong delay with an octave-up (+12 st) dual-grain shimmer loop.
pub struct StereoShimmerDelay {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    write_idx: usize,
    delay_samples: OnePoleSmoother,
    feedback: OnePoleSmoother,
    pitch_buf_l: Vec<f64>,
    pitch_buf_r: Vec<f64>,
    pitch_write: usize,
    grain_phase: f64,
    lp_l: f64,
    lp_r: f64,
}

impl StereoShimmerDelay {
    pub fn new(sample_rate: u32, max_delay_sec: f64) -> Self {
        let cap = ((sample_rate as f64 * max_delay_sec).ceil() as usize).max(16);
        let pitch_cap = ((sample_rate as f64 * 0.09).ceil() as usize).max(256);
        let default_delay = (sample_rate as f64 * 0.25).min(cap as f64 - 2.0);
        Self {
            sample_rate,
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            write_idx: 0,
            delay_samples: OnePoleSmoother::new(default_delay, 25.0, sample_rate),
            feedback: OnePoleSmoother::new(0.65, 10.0, sample_rate),
            pitch_buf_l: vec![0.0; pitch_cap],
            pitch_buf_r: vec![0.0; pitch_cap],
            pitch_write: 0,
            grain_phase: 0.0,
            lp_l: 0.0,
            lp_r: 0.0,
        }
    }

    pub fn set_tempo_synced(&mut self, bpm: f64, beats: f64, feedback: f64) {
        let sec = (beats.max(0.0625) * 60.0) / bpm.max(20.0);
        let samples = (sec * self.sample_rate as f64).clamp(1.0, (self.buf_l.len() - 2) as f64);
        self.delay_samples.set_target(samples);
        self.feedback.set_target(feedback.clamp(0.0, 0.95));
    }

    #[inline]
    fn read_linear(buf: &[f64], write_idx: usize, delay: f64) -> f64 {
        let len = buf.len();
        let d_int = delay.floor() as usize;
        let frac = delay - d_int as f64;
        let i0 = (write_idx + len - (d_int % len)) % len;
        let i1 = (i0 + len - 1) % len;
        buf[i0] * (1.0 - frac) + buf[i1] * frac
    }

    pub fn process_wet(&mut self, block: &mut StereoBlock) {
        let len = self.buf_l.len();
        let pitch_len = self.pitch_buf_l.len();
        let grain_span = (pitch_len as f64 * 0.5).max(32.0);
        let phase_inc = 1.0 / grain_span;
        let damp = 0.25;

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let delay = self.delay_samples.next();
            let fb = self.feedback.next();

            let tap_l = Self::read_linear(&self.buf_l, self.write_idx, delay);
            let tap_r = Self::read_linear(&self.buf_r, self.write_idx, delay);

            // Feed delay taps into dual-grain +12st octave pitch shifter.
            self.pitch_buf_l[self.pitch_write] = tap_l;
            self.pitch_buf_r[self.pitch_write] = tap_r;

            let p0 = self.grain_phase;
            let p1 = (p0 + 0.5).fract();
            let d0 = (1.0 - p0) * (grain_span - 2.0) + 2.0;
            let d1 = (1.0 - p1) * (grain_span - 2.0) + 2.0;
            let w0 = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * p0).cos());
            let w1 = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * p1).cos());

            let oct_l = w0 * Self::read_linear(&self.pitch_buf_l, self.pitch_write, d0)
                + w1 * Self::read_linear(&self.pitch_buf_l, self.pitch_write, d1);
            let oct_r = w0 * Self::read_linear(&self.pitch_buf_r, self.pitch_write, d0)
                + w1 * Self::read_linear(&self.pitch_buf_r, self.pitch_write, d1);
            self.pitch_write = (self.pitch_write + 1) % pitch_len;
            self.grain_phase = (self.grain_phase + phase_inc).fract();

            let shimmer_l = tap_l * 0.42 + oct_l * 0.58;
            let shimmer_r = tap_r * 0.42 + oct_r * 0.58;
            self.lp_l = crate::flush_denormal(shimmer_l * (1.0 - damp) + self.lp_l * damp);
            self.lp_r = crate::flush_denormal(shimmer_r * (1.0 - damp) + self.lp_r * damp);

            let in_l = *l;
            let in_r = *r;
            // Cross-feedback stereo shimmer bounce.
            self.buf_l[self.write_idx] = crate::flush_denormal((in_l + self.lp_r * fb).clamp(-4.0, 4.0));
            self.buf_r[self.write_idx] = crate::flush_denormal((in_r + self.lp_l * fb).clamp(-4.0, 4.0));
            self.write_idx = (self.write_idx + 1) % len;

            *l = shimmer_l;
            *r = shimmer_r;
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.pitch_buf_l.fill(0.0);
        self.pitch_buf_r.fill(0.0);
        self.write_idx = 0;
        self.pitch_write = 0;
        self.grain_phase = 0.0;
        self.lp_l = 0.0;
        self.lp_r = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_and_reverb_produce_wet_tails_and_reset() {
        let sr = 48_000;
        let mut delay = StereoPingPongDelay::new(sr, 2.0);
        delay.set_tempo_synced(120.0, 0.5, 0.5, 0.2); // 0.25s = 12000 samples
        delay.delay_samples.snap(12_000.0);

        let mut block = StereoBlock::new(1024);
        block.left[0] = 1.0;
        delay.process_wet(&mut block);

        // Feed silence until 12000 samples elapsed
        let mut tail_energy = 0.0;
        for _ in 0..14 {
            block.clear();
            delay.process_wet(&mut block);
            tail_energy += block.left.iter().chain(block.right.iter()).map(|x| x * x).sum::<f64>();
        }
        assert!(tail_energy > 0.1, "expected delay echo tail, got {tail_energy}");
        delay.reset();

        let mut rev = StereoReverb::new(sr);
        rev.set_params(0.85, 0.3);
        block.clear();
        block.left[0] = 1.0;
        block.right[0] = 1.0;
        rev.process_wet(&mut block);
        let mut rev_energy = 0.0;
        for _ in 0..8 {
            block.clear();
            rev.process_wet(&mut block);
            rev_energy += block.left.iter().map(|x| x * x).sum::<f64>();
        }
        assert!(rev_energy > 0.02, "expected audible reverb tail, got {rev_energy}");
        rev.reset();

        let mut shimmer = StereoShimmerDelay::new(sr, 2.0);
        shimmer.set_tempo_synced(120.0, 0.25, 0.7); // 0.125s = 6000 samples
        shimmer.delay_samples.snap(6_000.0);
        let mut s_block = StereoBlock::new(1024);
        for i in 0..1024 {
            let s = (2.0 * std::f64::consts::PI * 220.0 * i as f64 / sr as f64).sin() * 0.5;
            s_block.left[i] = s;
            s_block.right[i] = s;
        }
        shimmer.process_wet(&mut s_block);
        let mut shim_energy = 0.0;
        for _ in 0..8 {
            s_block.clear();
            shimmer.process_wet(&mut s_block);
            shim_energy += s_block.left.iter().map(|x| x * x).sum::<f64>();
        }
        assert!(shim_energy > 0.05, "expected shimmer delay tail, got {shim_energy}");
        shimmer.reset();
    }
}
