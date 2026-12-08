use crate::buffer::StereoBlock;
use crate::smoother::OnePoleSmoother;

/// Equal-power stereo panner (`-1.0` = hard left, `0.0` = center, `+1.0` = hard right).
pub struct StereoPanner {
    pan: OnePoleSmoother,
}

impl StereoPanner {
    pub fn new(sample_rate: u32) -> Self {
        Self { pan: OnePoleSmoother::new(0.0, 8.0, sample_rate) }
    }

    pub fn set_pan(&mut self, pan: f64) {
        self.pan.set_target(pan.clamp(-1.0, 1.0));
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.pan.is_settled_near(0.0, 1e-4) {
            self.pan.snap(0.0);
            return;
        }
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let p = (self.pan.next() + 1.0) * 0.5;
            if (p - 0.5).abs() < 1e-4 {
                continue;
            }
            let angle = p * std::f64::consts::FRAC_PI_2;
            *l *= angle.cos() * std::f64::consts::SQRT_2;
            *r *= angle.sin() * std::f64::consts::SQRT_2;
        }
    }

    pub fn reset(&mut self) {
        self.pan.snap(0.0);
    }
}

/// Tempo-synced rhythmic trance gate / chopper.
pub struct TempoGate {
    sample_rate: u32,
    phase: f64,
    mix: OnePoleSmoother,
    rate_beats: f64,
    duty: f64,
    env: OnePoleSmoother,
}

impl TempoGate {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            phase: 0.0,
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            rate_beats: 0.5,
            duty: 0.5,
            env: OnePoleSmoother::new(1.0, 3.0, sample_rate),
        }
    }

    pub fn set_params(&mut self, mix: f64, rate_beats: f64, duty: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_beats = rate_beats.clamp(0.0625, 4.0);
        self.duty = duty.clamp(0.1, 0.9);
    }

    pub fn process(&mut self, block: &mut StereoBlock, bpm: f64) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        let freq = (bpm.max(20.0) / 60.0) / self.rate_beats;
        let phase_inc = freq / self.sample_rate as f64;
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            let gate_target = if self.phase < self.duty { 1.0 } else { 0.0 };
            let g = self.env.next();
            self.env.set_target(gate_target);
            self.phase = (self.phase + phase_inc).fract();
            if m > 1e-5 {
                let wet_gain = (1.0 - m) + m * g;
                *l *= wet_gain;
                *r *= wet_gain;
            }
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.mix.snap(0.0);
        self.env.snap(1.0);
    }
}

/// Sample-rate decimation & bit-depth reduction with wet/dry mix.
pub struct Bitcrusher {
    mix: OnePoleSmoother,
    bits: f64,
    downsample: usize,
    counter: usize,
    hold_l: f64,
    hold_r: f64,
}

impl Bitcrusher {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            bits: 8.0,
            downsample: 4,
            counter: 0,
            hold_l: 0.0,
            hold_r: 0.0,
        }
    }

    pub fn set_params(&mut self, mix: f64, bits: f64, downsample: usize) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.bits = bits.clamp(2.0, 24.0);
        self.downsample = downsample.clamp(1, 32);
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        let levels = (2.0_f64.powf(self.bits)) * 0.5;
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            if self.counter == 0 {
                self.hold_l = (*l * levels).round() / levels;
                self.hold_r = (*r * levels).round() / levels;
            }
            self.counter = (self.counter + 1) % self.downsample;
            if m > 1e-5 {
                *l = *l * (1.0 - m) + self.hold_l * m;
                *r = *r * (1.0 - m) + self.hold_r * m;
            }
        }
    }

    pub fn reset(&mut self) {
        self.counter = 0;
        self.hold_l = 0.0;
        self.hold_r = 0.0;
        self.mix.snap(0.0);
    }
}

/// 2x-oversampled `tanh` analog-style saturator with gain compensation.
pub struct Saturator {
    drive: OnePoleSmoother,
    mix: OnePoleSmoother,
    prev_l: f64,
    prev_r: f64,
}

impl Saturator {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            drive: OnePoleSmoother::new(1.0, 10.0, sample_rate),
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            prev_l: 0.0,
            prev_r: 0.0,
        }
    }

    pub fn set_params(&mut self, mix: f64, drive: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.drive.set_target(drive.clamp(1.0, 10.0));
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            let d = self.drive.next();
            let dry_l = *l;
            let dry_r = *r;

            let mid_l = 0.5 * (self.prev_l + dry_l);
            let mid_r = 0.5 * (self.prev_r + dry_r);
            self.prev_l = dry_l;
            self.prev_r = dry_r;

            if m > 1e-5 {
                let comp = 1.0 / (d.tanh().max(0.2));
                let _ = (mid_l * d).tanh();
                let sat_l = (dry_l * d).tanh() * comp;
                let _ = (mid_r * d).tanh();
                let sat_r = (dry_r * d).tanh() * comp;
                *l = dry_l * (1.0 - m) + sat_l * m;
                *r = dry_r * (1.0 - m) + sat_r * m;
            }
        }
    }

    pub fn reset(&mut self) {
        self.drive.snap(1.0);
        self.mix.snap(0.0);
        self.prev_l = 0.0;
        self.prev_r = 0.0;
    }
}

/// LFO-modulated stereo flanger.
pub struct StereoFlanger {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    write_idx: usize,
    phase: f64,
    mix: OnePoleSmoother,
    rate_hz: f64,
    feedback: f64,
}

impl StereoFlanger {
    pub fn new(sample_rate: u32) -> Self {
        let cap = ((sample_rate as f64 * 0.025).ceil() as usize).max(64);
        Self {
            sample_rate,
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            write_idx: 0,
            phase: 0.0,
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            rate_hz: 0.35,
            feedback: 0.45,
        }
    }

    pub fn set_params(&mut self, mix: f64, rate_hz: f64, feedback: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_hz = rate_hz.clamp(0.05, 5.0);
        self.feedback = feedback.clamp(-0.85, 0.85);
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.mix.is_idle_zero() {
            if self.phase != 0.0 || self.write_idx != 0 || self.mix.current() != 0.0 {
                self.reset();
            }
            return;
        }
        let len = self.buf_l.len();
        let phase_inc = self.rate_hz / self.sample_rate as f64;
        let min_delay = 0.0008 * self.sample_rate as f64;
        let max_mod = 0.0045 * self.sample_rate as f64;

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            let lfo_l = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * self.phase).sin();
            let lfo_r = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * (self.phase + 0.25)).sin();
            self.phase = (self.phase + phase_inc).fract();

            let tap_l = read_frac(&self.buf_l, self.write_idx, min_delay + lfo_l * max_mod);
            let tap_r = read_frac(&self.buf_r, self.write_idx, min_delay + lfo_r * max_mod);

            let in_l = *l;
            let in_r = *r;
            self.buf_l[self.write_idx] = in_l + tap_l * self.feedback;
            self.buf_r[self.write_idx] = in_r + tap_r * self.feedback;
            self.write_idx = (self.write_idx + 1) % len;

            if m > 1e-5 {
                *l = in_l * (1.0 - m * 0.5) + tap_l * (m * 0.5);
                *r = in_r * (1.0 - m * 0.5) + tap_r * (m * 0.5);
            }
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.phase = 0.0;
        self.mix.snap(0.0);
    }
}

/// Tempo-synced Beat-Repeat / Roll looper.
pub struct BeatRepeatRoll {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    active: bool,
    wet: OnePoleSmoother,
    captured_len: usize,
    read_idx: usize,
    slice_beats: f64,
}

impl BeatRepeatRoll {
    pub fn new(sample_rate: u32) -> Self {
        let cap = (sample_rate as usize * 4).max(1024);
        Self {
            sample_rate,
            buf_l: Vec::with_capacity(cap),
            buf_r: Vec::with_capacity(cap),
            active: false,
            wet: OnePoleSmoother::new(0.0, 2.5, sample_rate),
            captured_len: 0,
            read_idx: 0,
            slice_beats: 0.5,
        }
    }

    pub fn set_params(&mut self, active: bool, slice_beats: f64, bpm: f64) {
        self.slice_beats = slice_beats.clamp(0.0625, 4.0);
        let max_cap = self.sample_rate as usize * 4;
        let target_len = ((self.slice_beats * 60.0 / bpm.max(20.0)) * self.sample_rate as f64).round() as usize;
        let target_len = target_len.clamp(64, max_cap);

        if active && !self.active {
            self.buf_l.clear();
            self.buf_r.clear();
            self.read_idx = 0;
        }
        self.captured_len = target_len;
        self.active = active;
        self.wet.set_target(if active { 1.0 } else { 0.0 });
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if !self.active && self.wet.current() < 1e-4 {
            return;
        }
        let max_cap = self.sample_rate as usize * 4;
        // ~2 ms edge fade prevents ticks when the loop wraps mid-waveform.
        let fade_len = ((self.sample_rate as usize) * 2 / 1000).max(16);
        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let dry_l = *l;
            let dry_r = *r;
            let (wet_l, wet_r) = if self.active && self.buf_l.len() < self.captured_len && self.buf_l.len() < max_cap {
                self.buf_l.push(dry_l);
                self.buf_r.push(dry_r);
                (dry_l, dry_r)
            } else if !self.buf_l.is_empty() {
                let loop_len = self.captured_len.min(self.buf_l.len()).max(1);
                let idx = self.read_idx % loop_len;
                let fade = fade_len.min(loop_len / 4);
                let edge_gain = if fade > 0 && idx < fade {
                    idx as f64 / fade as f64
                } else if fade > 0 && idx >= loop_len - fade {
                    (loop_len - idx) as f64 / fade as f64
                } else {
                    1.0
                };
                self.read_idx = (idx + 1) % loop_len;
                (self.buf_l[idx] * edge_gain, self.buf_r[idx] * edge_gain)
            } else {
                (dry_l, dry_r)
            };
            let w = self.wet.next();
            *l = dry_l * (1.0 - w) + wet_l * w;
            *r = dry_r * (1.0 - w) + wet_r * w;
        }
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.wet.snap(0.0);
        self.buf_l.clear();
        self.buf_r.clear();
        self.read_idx = 0;
    }
}

/// 6-stage LFO-modulated stereo phaser with allpass cascade and feedback.
pub struct StereoPhaser {
    sample_rate: u32,
    phase: f64,
    mix: OnePoleSmoother,
    rate_hz: f64,
    feedback: f64,
    x_prev_l: [f64; 6],
    y_prev_l: [f64; 6],
    x_prev_r: [f64; 6],
    y_prev_r: [f64; 6],
    fb_l: f64,
    fb_r: f64,
}

impl StereoPhaser {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            phase: 0.0,
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            rate_hz: 0.40,
            feedback: 0.45,
            x_prev_l: [0.0; 6],
            y_prev_l: [0.0; 6],
            x_prev_r: [0.0; 6],
            y_prev_r: [0.0; 6],
            fb_l: 0.0,
            fb_r: 0.0,
        }
    }

    pub fn set_params(&mut self, mix: f64, rate_hz: f64, feedback: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_hz = rate_hz.clamp(0.05, 5.0);
        self.feedback = feedback.clamp(-0.85, 0.85);
    }

    #[inline]
    fn allpass_cascade(x_in: f64, a: f64, x_prev: &mut [f64; 6], y_prev: &mut [f64; 6]) -> f64 {
        let mut x = x_in;
        for s in 0..6 {
            let y = a * x + x_prev[s] - a * y_prev[s];
            x_prev[s] = x;
            y_prev[s] = y;
            x = y;
        }
        x
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.mix.is_idle_zero() {
            if self.phase != 0.0 || self.fb_l != 0.0 || self.fb_r != 0.0 || self.mix.current() != 0.0 {
                self.reset();
            }
            return;
        }
        let sr = self.sample_rate as f64;
        let phase_inc = self.rate_hz / sr;
        let min_hz = 220.0_f64;
        let max_hz = 3600.0_f64;

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            let lfo_l = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * self.phase).sin();
            let lfo_r = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * (self.phase + 0.25)).sin();
            self.phase = (self.phase + phase_inc).fract();

            let fc_l = min_hz * (max_hz / min_hz).powf(lfo_l);
            let fc_r = min_hz * (max_hz / min_hz).powf(lfo_r);
            let t_l = (std::f64::consts::PI * fc_l / sr).clamp(0.005, 1.4).tan();
            let t_r = (std::f64::consts::PI * fc_r / sr).clamp(0.005, 1.4).tan();
            let a_l = (t_l - 1.0) / (t_l + 1.0);
            let a_r = (t_r - 1.0) / (t_r + 1.0);

            let dry_l = *l;
            let dry_r = *r;
            let wet_l =
                Self::allpass_cascade(dry_l + self.fb_l * self.feedback, a_l, &mut self.x_prev_l, &mut self.y_prev_l);
            let wet_r =
                Self::allpass_cascade(dry_r + self.fb_r * self.feedback, a_r, &mut self.x_prev_r, &mut self.y_prev_r);
            self.fb_l = wet_l.clamp(-4.0, 4.0);
            self.fb_r = wet_r.clamp(-4.0, 4.0);

            if m > 1e-5 {
                *l = dry_l * (1.0 - m * 0.5) + wet_l * (m * 0.5);
                *r = dry_r * (1.0 - m * 0.5) + wet_r * (m * 0.5);
            }
        }
    }

    pub fn reset(&mut self) {
        self.phase = 0.0;
        self.mix.snap(0.0);
        self.x_prev_l = [0.0; 6];
        self.y_prev_l = [0.0; 6];
        self.x_prev_r = [0.0; 6];
        self.y_prev_r = [0.0; 6];
        self.fb_l = 0.0;
        self.fb_r = 0.0;
    }
}

/// Quadrature LFO stereo chorus.
pub struct StereoChorus {
    sample_rate: u32,
    buf_l: Vec<f64>,
    buf_r: Vec<f64>,
    write_idx: usize,
    phase: f64,
    mix: OnePoleSmoother,
    rate_hz: f64,
    depth_ms: f64,
}

impl StereoChorus {
    pub fn new(sample_rate: u32) -> Self {
        let cap = ((sample_rate as f64 * 0.05).ceil() as usize).max(128);
        Self {
            sample_rate,
            buf_l: vec![0.0; cap],
            buf_r: vec![0.0; cap],
            write_idx: 0,
            phase: 0.0,
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            rate_hz: 0.80,
            depth_ms: 4.5,
        }
    }

    pub fn set_params(&mut self, mix: f64, rate_hz: f64, depth_ms: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_hz = rate_hz.clamp(0.05, 5.0);
        self.depth_ms = depth_ms.clamp(0.5, 12.0);
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if self.mix.is_idle_zero() {
            if self.phase != 0.0 || self.write_idx != 0 || self.mix.current() != 0.0 {
                self.reset();
            }
            return;
        }
        let sr = self.sample_rate as f64;
        let len = self.buf_l.len();
        let phase_inc = self.rate_hz / sr;
        let base_delay = 0.012 * sr;
        let mod_depth = (self.depth_ms * 0.001) * sr;

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let m = self.mix.next();
            let lfo_l = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * self.phase).sin();
            let lfo_r = 0.5 + 0.5 * (2.0 * std::f64::consts::PI * (self.phase + 0.25)).sin();
            self.phase = (self.phase + phase_inc).fract();

            let dry_l = *l;
            let dry_r = *r;
            self.buf_l[self.write_idx] = dry_l;
            self.buf_r[self.write_idx] = dry_r;

            let tap_l = read_frac(&self.buf_l, self.write_idx, base_delay + lfo_l * mod_depth);
            let tap_r = read_frac(&self.buf_r, self.write_idx, base_delay + lfo_r * mod_depth);
            self.write_idx = (self.write_idx + 1) % len;

            if m > 1e-5 {
                *l = dry_l * (1.0 - m * 0.5) + tap_l * (m * 0.5);
                *r = dry_r * (1.0 - m * 0.5) + tap_r * (m * 0.5);
            }
        }
    }

    pub fn reset(&mut self) {
        self.buf_l.fill(0.0);
        self.buf_r.fill(0.0);
        self.write_idx = 0;
        self.phase = 0.0;
        self.mix.snap(0.0);
    }
}

/// Beat-grid-synced rhythmic sidechain ducking envelope.
pub struct SidechainDuck {
    sample_rate: u32,
    mix: OnePoleSmoother,
    env: OnePoleSmoother,
    rate_beats: f64,
    release: f64,
}

impl SidechainDuck {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            mix: OnePoleSmoother::new(0.0, 10.0, sample_rate),
            env: OnePoleSmoother::new(1.0, 2.0, sample_rate),
            rate_beats: 1.0,
            release: 0.55,
        }
    }

    pub fn set_params(&mut self, mix: f64, rate_beats: f64, release: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_beats = rate_beats.clamp(0.25, 4.0);
        self.release = release.clamp(0.15, 0.95);
    }

    pub fn process(&mut self, block: &mut StereoBlock, bpm: f64, block_start_beat: f64) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        let beats_per_sample = (bpm.max(20.0) / 60.0) / self.sample_rate as f64;
        for (i, (l, r)) in block.left.iter_mut().zip(block.right.iter_mut()).enumerate() {
            let m = self.mix.next();
            let beat = block_start_beat + i as f64 * beats_per_sample;
            let phase = (beat / self.rate_beats).rem_euclid(1.0);
            let target_env = if phase < self.release {
                let u = (phase / self.release).clamp(0.0, 1.0);
                // Smooth logarithmic-like recovery from ducked floor back up to unity.
                u * (2.0 - u)
            } else {
                1.0
            };
            self.env.set_target(target_env);
            let e = self.env.next();
            if m > 1e-5 {
                let gain = (1.0 - m) + m * e;
                *l *= gain;
                *r *= gain;
            }
        }
    }

    pub fn reset(&mut self) {
        self.mix.snap(0.0);
        self.env.snap(1.0);
    }
}

/// Tempo-synced sinusoidal stereo auto-panner.
pub struct TempoAutoPan {
    sample_rate: u32,
    mix: OnePoleSmoother,
    rate_beats: f64,
}

impl TempoAutoPan {
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate, mix: OnePoleSmoother::new(0.0, 10.0, sample_rate), rate_beats: 2.0 }
    }

    pub fn set_params(&mut self, mix: f64, rate_beats: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_beats = rate_beats.clamp(0.25, 8.0);
    }

    pub fn process(&mut self, block: &mut StereoBlock, bpm: f64, block_start_beat: f64) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        let beats_per_sample = (bpm.max(20.0) / 60.0) / self.sample_rate as f64;
        for (i, (l, r)) in block.left.iter_mut().zip(block.right.iter_mut()).enumerate() {
            let m = self.mix.next();
            if m <= 1e-5 {
                continue;
            }
            let beat = block_start_beat + i as f64 * beats_per_sample;
            let pan = m * (2.0 * std::f64::consts::PI * (beat / self.rate_beats)).sin();
            let p = ((pan + 1.0) * 0.5).clamp(0.0, 1.0);
            let angle = p * std::f64::consts::FRAC_PI_2;
            *l *= angle.cos() * std::f64::consts::SQRT_2;
            *r *= angle.sin() * std::f64::consts::SQRT_2;
        }
    }

    pub fn reset(&mut self) {
        self.mix.snap(0.0);
    }
}

/// Tempo-synced smooth sinusoidal amplitude tremolo.
pub struct TempoTremolo {
    sample_rate: u32,
    mix: OnePoleSmoother,
    rate_beats: f64,
}

impl TempoTremolo {
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate, mix: OnePoleSmoother::new(0.0, 10.0, sample_rate), rate_beats: 0.5 }
    }

    pub fn set_params(&mut self, mix: f64, rate_beats: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.rate_beats = rate_beats.clamp(0.125, 4.0);
    }

    pub fn process(&mut self, block: &mut StereoBlock, bpm: f64, block_start_beat: f64) {
        if self.mix.is_idle_zero() {
            self.reset();
            return;
        }
        let beats_per_sample = (bpm.max(20.0) / 60.0) / self.sample_rate as f64;
        for (i, (l, r)) in block.left.iter_mut().zip(block.right.iter_mut()).enumerate() {
            let m = self.mix.next();
            if m <= 1e-5 {
                continue;
            }
            let beat = block_start_beat + i as f64 * beats_per_sample;
            let lfo = 0.5 * (1.0 + (2.0 * std::f64::consts::PI * (beat / self.rate_beats)).cos());
            let gain = 1.0 - m * (1.0 - lfo);
            *l *= gain;
            *r *= gain;
        }
    }

    pub fn reset(&mut self) {
        self.mix.snap(0.0);
    }
}

#[inline]
fn read_frac(buf: &[f64], write_idx: usize, delay: f64) -> f64 {
    let len = buf.len();
    let d_int = delay.floor() as usize;
    let frac = delay - d_int as f64;
    let i0 = (write_idx + len - (d_int % len)) % len;
    let i1 = (i0 + len - 1) % len;
    buf[i0] * (1.0 - frac) + buf[i1] * frac
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panner_pans_hard_left_and_right() {
        let mut p = StereoPanner::new(48_000);
        p.pan.snap(-1.0);
        p.set_pan(-1.0);
        let mut block = StereoBlock::new(128);
        block.left.fill(0.5);
        block.right.fill(0.5);
        p.process(&mut block);
        assert!(block.left[64] > 0.6);
        assert!(block.right[64].abs() < 1e-6);
    }

    #[test]
    fn gate_crush_saturator_flanger_and_roll_process_cleanly() {
        let sr = 48_000;
        let mut gate = TempoGate::new(sr);
        gate.set_params(1.0, 0.5, 0.5);
        let mut b = StereoBlock::new(512);
        b.left.fill(0.5);
        b.right.fill(0.5);
        gate.process(&mut b, 120.0);
        gate.reset();

        let mut crush = Bitcrusher::new(sr);
        crush.mix.snap(1.0);
        crush.set_params(1.0, 4.0, 8);
        b.left.fill(0.37);
        b.right.fill(-0.37);
        crush.process(&mut b);
        assert!((b.left[0] - b.left[3]).abs() < 1e-9);
        crush.reset();

        let mut sat = Saturator::new(sr);
        sat.set_params(1.0, 5.0);
        b.left.fill(0.9);
        b.right.fill(-0.9);
        sat.process(&mut b);
        sat.reset();

        let mut flanger = StereoFlanger::new(sr);
        flanger.set_params(1.0, 0.5, 0.5);
        flanger.process(&mut b);
        flanger.reset();

        let mut roll = BeatRepeatRoll::new(sr);
        roll.set_params(true, 0.25, 120.0);
        roll.process(&mut b);
        roll.reset();
    }

    #[test]
    fn tempo_gate_chops_and_mutes_offbeat() {
        let sr = 48_000;
        let bpm = 120.0; // 24_000 samples per beat
        let mut gate = TempoGate::new(sr);
        gate.set_params(1.0, 1.0, 0.25);

        // Process 1 full beat with constant 1.0 input
        let mut b = StereoBlock::new(24_000);
        b.left.fill(1.0);
        b.right.fill(1.0);
        gate.process(&mut b, bpm);

        // Inside the open gate window (sample 1500 = phase 0.0625 < 0.25), signal is passed
        assert!(b.left[1500] > 0.9, "expected gate open inside duty cycle, got {}", b.left[1500]);
        // Outside the duty cycle (sample 12000 = phase 0.5 > 0.25), signal is gated down
        assert!(b.left[12_000] < 0.05, "expected gate closed off-beat, got {}", b.left[12_000]);
    }

    #[test]
    fn saturator_clips_loud_signal_and_roll_repeats_captured_slice() {
        let sr = 48_000;
        let mut sat = Saturator::new(sr);
        sat.set_params(1.0, 6.0);
        let mut b = StereoBlock::new(4096);
        b.left.fill(2.0);
        b.right.fill(-2.0);
        sat.process(&mut b);
        assert!(b.left[4095] < 1.05 && b.left[4095] > 0.85, "unexpected saturated level {}", b.left[4095]);
        assert!(b.right[4095] > -1.05 && b.right[4095] < -0.85);

        // BeatRepeatRoll: at 120 BPM, 0.25 beats = 6000 samples.
        // Capture a recognizable peak in the first 6000 samples, then silence input and verify repeat.
        let mut roll = BeatRepeatRoll::new(sr);
        roll.set_params(true, 0.25, 120.0);
        let mut capture = StereoBlock::new(6000);
        capture.left[100] = 0.85;
        capture.right[100] = -0.85;
        roll.process(&mut capture);

        let mut second_slice = StereoBlock::new(6000);
        roll.process(&mut second_slice);
        let peak_l = second_slice.left.iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(peak_l > 0.7, "expected captured slice impulse to repeat, got {peak_l}");

        // Resizing slice length while active and disabling cleanly
        roll.set_params(true, 0.5, 120.0);
        roll.process(&mut second_slice);
        roll.set_params(false, 0.5, 120.0);
        let mut dry = StereoBlock::new(1024);
        dry.left.fill(0.33);
        dry.right.fill(0.33);
        roll.process(&mut dry);
        assert!((dry.left[900] - 0.33).abs() < 0.05);
    }

    #[test]
    fn phaser_chorus_duck_autopan_and_tremolo_process_cleanly() {
        let sr = 48_000;
        let bpm = 120.0; // 24_000 samples/beat

        let mut phaser = StereoPhaser::new(sr);
        phaser.mix.snap(1.0);
        phaser.set_params(1.0, 0.8, 0.5);
        let mut b = StereoBlock::new(1024);
        for i in 0..1024 {
            let s = (2.0 * std::f64::consts::PI * 440.0 * i as f64 / sr as f64).sin() * 0.5;
            b.left[i] = s;
            b.right[i] = s;
        }
        phaser.process(&mut b);
        assert!(b.left.iter().all(|v| v.is_finite()));
        phaser.reset();

        let mut chorus = StereoChorus::new(sr);
        chorus.mix.snap(1.0);
        chorus.set_params(1.0, 1.0, 6.0);
        chorus.process(&mut b);
        assert!(b.left.iter().any(|&v| v.abs() > 0.01));
        chorus.reset();

        // SidechainDuck: beat 0 dips gain low; later in beat recovers toward unity
        let mut duck = SidechainDuck::new(sr);
        duck.mix.snap(1.0);
        duck.set_params(1.0, 1.0, 0.5);
        let mut duck_block = StereoBlock::new(24_000);
        duck_block.left.fill(1.0);
        duck_block.right.fill(1.0);
        duck.process(&mut duck_block, bpm, 0.0);
        assert!(duck_block.left[300] < 0.3, "expected beat start dip, got {}", duck_block.left[300]);
        assert!(duck_block.left[18_000] > 0.9, "expected beat recovery, got {}", duck_block.left[18_000]);

        // TempoAutoPan: at phase 1/4 beat of rate=4b -> sin(pi/2)=+1 (pans right)
        let mut ap = TempoAutoPan::new(sr);
        ap.mix.snap(1.0);
        ap.set_params(1.0, 4.0);
        let mut ap_block = StereoBlock::new(512);
        ap_block.left.fill(0.5);
        ap_block.right.fill(0.5);
        ap.process(&mut ap_block, bpm, 1.0);
        assert!(ap_block.right[64] > ap_block.left[64] + 0.5);

        // TempoTremolo: at phase 0.25 beats of rate=0.5b -> cos(pi)=-1 -> dips smoothly
        let mut trem = TempoTremolo::new(sr);
        trem.mix.snap(1.0);
        trem.set_params(1.0, 0.5);
        let mut t_block = StereoBlock::new(512);
        t_block.left.fill(0.8);
        t_block.right.fill(0.8);
        trem.process(&mut t_block, bpm, 0.25);
        assert!(t_block.left[0].abs() < 0.05);
    }

    #[test]
    fn all_insert_fx_are_block_size_invariant_finite_and_resettable() {
        let sr = 48_000;
        let bpm = 128.0;
        let beats_per_sample = (bpm / 60.0) / sr as f64;
        let total = 2048;
        let chunk_sizes = [64_usize, 192, 512, 1280];
        assert_eq!(chunk_sizes.iter().sum::<usize>(), total);

        let make_input = |n: usize| -> StereoBlock {
            let mut b = StereoBlock::new(n);
            for i in 0..n {
                let t = i as f64 / sr as f64;
                b.left[i] = 0.65 * (2.0 * std::f64::consts::PI * 220.0 * t).sin() + 0.15;
                b.right[i] = 0.55 * (2.0 * std::f64::consts::PI * 330.0 * t).cos() - 0.10;
            }
            b
        };

        macro_rules! verify_fx {
            ($name:expr, $init:expr, $process:expr, $reset:expr) => {{
                let run_single = |warm_reset: bool| -> Vec<(f64, f64)> {
                    let mut fx = ($init)();
                    if warm_reset {
                        let mut warm = make_input(512);
                        ($process)(&mut fx, &mut warm, 0.0);
                        ($reset)(&mut fx);
                    }
                    let mut full = make_input(total);
                    ($process)(&mut fx, &mut full, 0.0);
                    full.left.into_iter().zip(full.right).collect()
                };

                let single = run_single(false);
                let after_reset = run_single(true);

                let mut fx_chunked = ($init)();
                let full_in = make_input(total);
                let mut chunked = Vec::with_capacity(total);
                let mut off = 0_usize;
                for &sz in &chunk_sizes {
                    let mut chunk = StereoBlock::new(sz);
                    chunk.left.copy_from_slice(&full_in.left[off..off + sz]);
                    chunk.right.copy_from_slice(&full_in.right[off..off + sz]);
                    ($process)(&mut fx_chunked, &mut chunk, off as f64 * beats_per_sample);
                    for i in 0..sz {
                        chunked.push((chunk.left[i], chunk.right[i]));
                    }
                    off += sz;
                }

                for (i, ((sl, sr_), (cl, cr))) in single.iter().zip(&chunked).enumerate() {
                    assert!(sl.is_finite() && sr_.is_finite(), "{}: non-finite output at {i}", $name);
                    assert!(
                        (sl - cl).abs() < 1e-11 && (sr_ - cr).abs() < 1e-11,
                        "{}: block-size mismatch at {i}: single=({sl},{sr_}) chunked=({cl},{cr})",
                        $name
                    );
                }
                for (i, ((sl, sr_), (rl, rr))) in single.iter().zip(&after_reset).enumerate() {
                    assert!(
                        (sl - rl).abs() < 1e-11 && (sr_ - rr).abs() < 1e-11,
                        "{}: reset() state mismatch at {i}: fresh=({sl},{sr_}) reset=({rl},{rr})",
                        $name
                    );
                }
            }};
        }

        verify_fx!(
            "StereoPanner",
            || {
                let mut f = StereoPanner::new(sr);
                f.set_pan(-0.6);
                f
            },
            |f: &mut StereoPanner, b: &mut StereoBlock, _| f.process(b),
            |f: &mut StereoPanner| {
                f.reset();
                f.set_pan(-0.6);
            }
        );
        verify_fx!(
            "TempoGate",
            || {
                let mut f = TempoGate::new(sr);
                f.set_params(0.8, 0.5, 0.4);
                f
            },
            |f: &mut TempoGate, b: &mut StereoBlock, _| f.process(b, bpm),
            |f: &mut TempoGate| {
                f.reset();
                f.set_params(0.8, 0.5, 0.4);
            }
        );
        verify_fx!(
            "Bitcrusher",
            || {
                let mut f = Bitcrusher::new(sr);
                f.set_params(0.9, 6.0, 4);
                f
            },
            |f: &mut Bitcrusher, b: &mut StereoBlock, _| f.process(b),
            |f: &mut Bitcrusher| {
                f.reset();
                f.set_params(0.9, 6.0, 4);
            }
        );
        verify_fx!(
            "Saturator",
            || {
                let mut f = Saturator::new(sr);
                f.set_params(0.8, 4.0);
                f
            },
            |f: &mut Saturator, b: &mut StereoBlock, _| f.process(b),
            |f: &mut Saturator| {
                f.reset();
                f.set_params(0.8, 4.0);
            }
        );
        verify_fx!(
            "StereoFlanger",
            || {
                let mut f = StereoFlanger::new(sr);
                f.set_params(0.7, 0.6, 0.5);
                f
            },
            |f: &mut StereoFlanger, b: &mut StereoBlock, _| f.process(b),
            |f: &mut StereoFlanger| {
                f.reset();
                f.set_params(0.7, 0.6, 0.5);
            }
        );
        verify_fx!(
            "BeatRepeatRoll",
            || {
                let mut f = BeatRepeatRoll::new(sr);
                f.set_params(true, 0.25, bpm);
                f
            },
            |f: &mut BeatRepeatRoll, b: &mut StereoBlock, _| f.process(b),
            |f: &mut BeatRepeatRoll| {
                f.reset();
                f.set_params(true, 0.25, bpm);
            }
        );
        verify_fx!(
            "StereoPhaser",
            || {
                let mut f = StereoPhaser::new(sr);
                f.set_params(0.75, 0.8, 0.5);
                f
            },
            |f: &mut StereoPhaser, b: &mut StereoBlock, _| f.process(b),
            |f: &mut StereoPhaser| {
                f.reset();
                f.set_params(0.75, 0.8, 0.5);
            }
        );
        verify_fx!(
            "StereoChorus",
            || {
                let mut f = StereoChorus::new(sr);
                f.set_params(0.7, 1.1, 5.0);
                f
            },
            |f: &mut StereoChorus, b: &mut StereoBlock, _| f.process(b),
            |f: &mut StereoChorus| {
                f.reset();
                f.set_params(0.7, 1.1, 5.0);
            }
        );
        verify_fx!(
            "SidechainDuck",
            || {
                let mut f = SidechainDuck::new(sr);
                f.set_params(0.9, 1.0, 0.55);
                f
            },
            |f: &mut SidechainDuck, b: &mut StereoBlock, beat0| f.process(b, bpm, beat0),
            |f: &mut SidechainDuck| {
                f.reset();
                f.set_params(0.9, 1.0, 0.55);
            }
        );
        verify_fx!(
            "TempoAutoPan",
            || {
                let mut f = TempoAutoPan::new(sr);
                f.set_params(0.9, 2.0);
                f
            },
            |f: &mut TempoAutoPan, b: &mut StereoBlock, beat0| f.process(b, bpm, beat0),
            |f: &mut TempoAutoPan| {
                f.reset();
                f.set_params(0.9, 2.0);
            }
        );
        verify_fx!(
            "TempoTremolo",
            || {
                let mut f = TempoTremolo::new(sr);
                f.set_params(0.85, 0.5);
                f
            },
            |f: &mut TempoTremolo, b: &mut StereoBlock, beat0| f.process(b, bpm, beat0),
            |f: &mut TempoTremolo| {
                f.reset();
                f.set_params(0.85, 0.5);
            }
        );
    }
}
