//! The riser: a build-up sound added to a deck, its intensity following the `riser.mix` curve
//! (`0%` silent, `100%` the peak of the build).
//!
//! Every style rises with the curve, so a ramp from `0%` to `100%` across a build plays the
//! whole rise and the same curve drawn shorter plays it faster. The tonal styles start at
//! `pitch` (semitones from A3) and climb `range` semitones by the peak.

use crate::buffer::StereoBlock;
use crate::smoother::OnePoleSmoother;

use std::f64::consts::{PI, TAU};

/// The riser's sounds, numbered as the script writes them (`riser_style = 1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RiserStyle {
    /// White noise through a resonant filter that opens with the curve.
    #[default]
    NoiseSweep = 0,
    /// Snare hits on the beat grid that speed up from quarters to 32nds and climb in pitch.
    SnareRoll = 1,
    /// A detuned supersaw climbing in pitch while its filter opens.
    SynthRise = 2,
    /// A rising tone that wails faster and wider as it builds.
    Siren = 3,
    /// An endlessly rising Shepard tone that speeds up as it builds.
    Shepard = 4,
    /// Airy pink noise through a narrow sweeping band, swirling across the stereo field.
    Whoosh = 5,
}

impl RiserStyle {
    pub const COUNT: usize = 6;

    /// The style numbered `n` (rounded; out of range is clamped).
    pub fn from_number(n: f64) -> Self {
        match n.round().clamp(0.0, (Self::COUNT - 1) as f64) as u8 {
            1 => Self::SnareRoll,
            2 => Self::SynthRise,
            3 => Self::Siren,
            4 => Self::Shepard,
            5 => Self::Whoosh,
            _ => Self::NoiseSweep,
        }
    }
}

/// Topology-preserving state-variable filter (one channel).
#[derive(Debug, Clone, Copy, Default)]
struct Svf {
    ic1: f64,
    ic2: f64,
}

/// Low-, band- and high-pass outputs of one `Svf` step.
struct SvfOut {
    low: f64,
    band: f64,
    high: f64,
}

impl Svf {
    #[inline]
    fn step(&mut self, x: f64, g: f64, k: f64) -> SvfOut {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = x - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        SvfOut { low: v2, band: v1, high: x - k * v1 - v2 }
    }
}

/// Pink noise from white (Paul Kellet's economy filter).
#[derive(Debug, Clone, Copy, Default)]
struct Pink {
    b0: f64,
    b1: f64,
    b2: f64,
}

impl Pink {
    #[inline]
    fn step(&mut self, white: f64) -> f64 {
        self.b0 = 0.99765 * self.b0 + white * 0.0990460;
        self.b1 = 0.96300 * self.b1 + white * 0.2965164;
        self.b2 = 0.57000 * self.b2 + white * 1.0526913;
        (self.b0 + self.b1 + self.b2 + white * 0.1848) * 0.2
    }
}

/// Band-limited sawtooth step (PolyBLEP), `phase` in `[0, 1)`.
#[inline]
fn saw(phase: f64, dt: f64) -> f64 {
    let mut y = 2.0 * phase - 1.0;
    if phase < dt {
        let t = phase / dt;
        y -= t + t - t * t - 1.0;
    } else if phase > 1.0 - dt {
        let t = (phase - 1.0) / dt;
        y -= t * t + t + t + 1.0;
    }
    y
}

/// Rounds off noise spikes so they peak near the noise sweep's level (about 0.5).
#[inline]
fn soft_limit(x: f64) -> f64 {
    0.55 * (x / 0.55).tanh()
}

#[inline]
fn advance(phase: &mut f64, inc: f64) {
    *phase += inc;
    *phase -= phase.floor();
}

const SHEPARD_PARTIALS: usize = 9;
/// Detune (cents) of the supersaw's voices, left and right.
const SAW_DETUNE: [[f64; 3]; 2] = [[0.0, 13.0, -9.0], [0.0, -11.0, 8.0]];

pub struct Riser {
    sample_rate: u32,
    pub mix: OnePoleSmoother,
    res: f64,
    style: RiserStyle,
    pitch: f64,
    range: f64,
    rng_state: u64,
    filt: [Svf; 2],
    pink: [Pink; 2],
    // Snare roll
    last_grid: Option<i64>,
    hit_env: f64,
    hit_phase: f64,
    // Synth and siren oscillators
    saw_phase: [[f64; 3]; 2],
    sub_phase: f64,
    lfo_phase: f64,
    // Shepard tone
    shepard_pos: f64,
    shepard_phase: [f64; SHEPARD_PARTIALS],
}

impl Riser {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            mix: OnePoleSmoother::new(0.0, 12.0, sample_rate),
            res: 2.2,
            style: RiserStyle::NoiseSweep,
            pitch: 0.0,
            range: 24.0,
            rng_state: 0x9E37_79B9_7F4A_7C15,
            filt: [Svf::default(); 2],
            pink: [Pink::default(); 2],
            last_grid: None,
            hit_env: 0.0,
            hit_phase: 0.0,
            saw_phase: [[0.0, 0.31, 0.67], [0.13, 0.52, 0.89]],
            sub_phase: 0.0,
            lfo_phase: 0.0,
            shepard_pos: 0.0,
            shepard_phase: [0.0; SHEPARD_PARTIALS],
        }
    }

    /// `mix` 0..1, `res` the filter resonance (Q), `style` a [`RiserStyle`] number, `pitch`
    /// the tonal styles' starting note in semitones from A3 and `range` how many semitones
    /// they climb by the peak.
    pub fn set_params(&mut self, mix: f64, res: f64, style: f64, pitch: f64, range: f64) {
        self.mix.set_target(mix.clamp(0.0, 1.0));
        self.res = res.clamp(0.5, 8.0);
        let style = RiserStyle::from_number(style);
        if style != self.style {
            self.filt = [Svf::default(); 2];
            self.last_grid = None;
            self.hit_env = 0.0;
        }
        self.style = style;
        self.pitch = pitch.clamp(-24.0, 24.0);
        self.range = range.clamp(0.0, 48.0);
    }

    pub fn style(&self) -> RiserStyle {
        self.style
    }

    #[inline]
    fn next_white(&mut self) -> f64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        ((x >> 11) as f64 / ((1_u64 << 53) as f64)) * 2.0 - 1.0
    }

    /// The tonal styles' pitch (Hz) at intensity `m`.
    #[inline]
    fn rising_hz(&self, m: f64) -> f64 {
        220.0 * 2f64.powf((self.pitch + self.range * m) / 12.0)
    }

    /// Adds the riser to `block`, which starts at mix beat `block_start_beat` at `bpm`.
    pub fn process(&mut self, block: &mut StereoBlock, bpm: f64, block_start_beat: f64) {
        let sr = self.sample_rate as f64;
        let beats_per_sample = (bpm.max(20.0) / 60.0) / sr;
        for (i, (l, r)) in block.left.iter_mut().zip(block.right.iter_mut()).enumerate() {
            let m = self.mix.next();
            if m <= 1e-5 {
                if self.style == RiserStyle::SnareRoll {
                    self.last_grid = None;
                }
                continue;
            }
            let beat = block_start_beat + i as f64 * beats_per_sample;
            let (out_l, out_r) = match self.style {
                RiserStyle::NoiseSweep => self.noise_sweep(m, sr),
                RiserStyle::SnareRoll => self.snare_roll(m, sr, beat, bpm),
                RiserStyle::SynthRise => self.synth_rise(m, sr),
                RiserStyle::Siren => self.siren(m, sr),
                RiserStyle::Shepard => self.shepard(m, sr, beats_per_sample),
                RiserStyle::Whoosh => self.whoosh(m, sr, beat),
            };
            *l += out_l;
            *r += out_r;
        }
    }

    fn noise_sweep(&mut self, m: f64, sr: f64) -> (f64, f64) {
        let k = 1.0 / self.res.max(0.5);
        let fc = (180.0 * (10_000.0_f64 / 180.0).powf(m)).min(sr * 0.42);
        let g = (PI * fc / sr).tan();
        let mut out = [0.0; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            let n = self.next_white();
            let f = self.filt[ch].step(n, g, k);
            *o = (f.band * 0.7 + f.high * 0.3) * (0.32 * m);
        }
        (out[0], out[1])
    }

    fn snare_roll(&mut self, m: f64, sr: f64, beat: f64, bpm: f64) -> (f64, f64) {
        // Quarters, then 8ths, 16ths and 32nds as the build passes 25%, 50% and 75%.
        let interval_32nds: i64 = match m {
            m if m < 0.25 => 8,
            m if m < 0.5 => 4,
            m if m < 0.75 => 2,
            _ => 1,
        };
        let grid = (beat * 8.0).floor() as i64;
        if self.last_grid != Some(grid) {
            if self.last_grid.is_some() && grid.rem_euclid(interval_32nds) == 0 {
                self.hit_env = 1.0;
                self.hit_phase = 0.0;
            }
            self.last_grid = Some(grid);
        }
        // Each hit rings for at most 60% of the gap to the next one.
        let gap_sec = interval_32nds as f64 / 8.0 * 60.0 / bpm.max(20.0);
        let decay_sec = (gap_sec * 0.6).clamp(0.025, 0.14);
        self.hit_env *= (-1.0 / (decay_sec * 0.25 * sr)).exp();
        let env = self.hit_env;

        let body_hz = 0.8 * self.rising_hz(m);
        let body = (TAU * self.hit_phase).sin() * env * env;
        advance(&mut self.hit_phase, body_hz / sr);
        let k = 1.0 / (0.6 * self.res.max(0.5));
        let g = (PI * (1_800.0 + 2_400.0 * m).min(sr * 0.42) / sr).tan();
        let level = 1.0 * m.sqrt();
        let mut out = [0.0; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            let n = self.next_white();
            let snap = self.filt[ch].step(n, g, k);
            *o = soft_limit((0.75 * (snap.band + 0.35 * snap.high) + 0.45 * body) * env * level);
        }
        (out[0], out[1])
    }

    fn synth_rise(&mut self, m: f64, sr: f64) -> (f64, f64) {
        let hz = self.rising_hz(m);
        let k = 1.0 / self.res.max(0.5);
        let fc = (400.0 * (14_000.0_f64 / 400.0).powf(m)).min(sr * 0.42);
        let g = (PI * fc / sr).tan();
        let sub = (TAU * self.sub_phase).sin();
        advance(&mut self.sub_phase, hz * 0.5 / sr);
        let mut out = [0.0; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            let mut voices = 0.0;
            for (v, cents) in SAW_DETUNE[ch].iter().enumerate() {
                let dt = (hz * 2f64.powf(cents / 1200.0) / sr).min(0.45);
                voices += saw(self.saw_phase[ch][v], dt);
                advance(&mut self.saw_phase[ch][v], dt);
            }
            let f = self.filt[ch].step(voices / 3.0 + 0.35 * sub, g, k);
            *o = f.low * (0.3 * m);
        }
        (out[0], out[1])
    }

    fn siren(&mut self, m: f64, sr: f64) -> (f64, f64) {
        // The wail: 1.5 Hz and a semitone wide at first, 9 Hz and three semitones at the peak.
        let lfo_hz = 1.5 + 7.5 * m * m;
        let depth = 1.0 + 2.0 * m;
        let lfo = (TAU * self.lfo_phase).sin();
        advance(&mut self.lfo_phase, lfo_hz / sr);
        let hz = self.rising_hz(m) * 2f64.powf(depth * lfo / 12.0);
        let mut out = [0.0; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            // A slightly detuned pair, softly squared for presence.
            let spread = if ch == 0 { 1.0 } else { 1.004 };
            let tone = (3.0 * (TAU * self.saw_phase[ch][0]).sin()).tanh();
            advance(&mut self.saw_phase[ch][0], hz * spread / sr);
            *o = tone * (0.16 * m);
        }
        (out[0], out[1])
    }

    fn shepard(&mut self, m: f64, sr: f64, beats_per_sample: f64) -> (f64, f64) {
        // Climbs an octave every 16 beats at first and every 4 at the peak.
        let octaves_per_beat = (1.0 + 3.0 * m) / 16.0;
        self.shepard_pos += octaves_per_beat * beats_per_sample;
        if self.shepard_pos >= 1.0 {
            // Every partial has risen an octave: each takes the place of the one above.
            self.shepard_pos -= 1.0;
            self.shepard_phase.rotate_right(1);
            self.shepard_phase[0] = 0.0;
        }
        let base = 27.5 * 2f64.powf(self.pitch / 12.0);
        let mut sum = 0.0;
        let mut norm = 0.0;
        for (i, phase) in self.shepard_phase.iter_mut().enumerate() {
            let octave = i as f64 + self.shepard_pos;
            let x = octave / SHEPARD_PARTIALS as f64 - 0.5;
            let amp = (-(x * x) / (2.0 * 0.16 * 0.16)).exp();
            let hz = base * 2f64.powf(octave);
            if hz < sr * 0.45 {
                sum += amp * (TAU * *phase).sin();
            }
            norm += amp;
            advance(phase, hz / sr);
        }
        let tone = sum / norm.max(1e-9) * (0.5 * m);
        (tone, tone)
    }

    fn whoosh(&mut self, m: f64, sr: f64, beat: f64) -> (f64, f64) {
        let k = 1.0 / (1.6 * self.res.max(0.5));
        let fc = (300.0 * (8_000.0_f64 / 300.0).powf(m)).min(sr * 0.42);
        let g = (PI * fc / sr).tan();
        // Swirls once every 4 beats, wider as it builds.
        let pan = (TAU * beat / 4.0).sin() * 0.7 * m;
        let mut out = [0.0; 2];
        for (ch, o) in out.iter_mut().enumerate() {
            let white = self.next_white();
            let n = self.pink[ch].step(white);
            let f = self.filt[ch].step(n, g, k);
            let side = if ch == 0 { 1.0 - pan } else { 1.0 + pan };
            *o = soft_limit((f.band * 1.1 + f.low * 0.25) * side * (0.55 * m));
        }
        (out[0], out[1])
    }

    pub fn reset(&mut self) {
        self.filt = [Svf::default(); 2];
        self.pink = [Pink::default(); 2];
        self.last_grid = None;
        self.hit_env = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 48_000;

    /// RMS of one second of style `style` held at `mix`, after a settling second.
    fn rms(style: RiserStyle, mix: f64) -> f64 {
        let mut riser = Riser::new(SR);
        riser.mix.snap(mix);
        riser.set_params(mix, 2.2, style as u8 as f64, 0.0, 24.0);
        let mut block = StereoBlock::new(SR as usize);
        riser.process(&mut block, 128.0, 0.0);
        let mut block = StereoBlock::new(SR as usize);
        riser.process(&mut block, 128.0, 128.0 / 60.0);
        let sum: f64 = block.left.iter().chain(block.right.iter()).map(|x| x * x).sum();
        let peak = block.left.iter().chain(block.right.iter()).fold(0.0_f64, |a, x| a.max(x.abs()));
        assert!(peak < 0.6, "{style:?} at {mix} peaks at {peak:.3}");
        (sum / (2.0 * SR as f64)).sqrt()
    }

    #[test]
    fn every_style_is_silent_off_and_close_to_the_noise_sweeps_level_at_its_peak() {
        let reference = rms(RiserStyle::NoiseSweep, 1.0);
        assert!(reference > 0.01);
        for n in 0..RiserStyle::COUNT {
            let style = RiserStyle::from_number(n as f64);
            assert_eq!(rms(style, 0.0), 0.0, "{style:?} is silent at 0%");
            let peak = rms(style, 1.0);
            assert!(peak.is_finite());
            let ratio = peak / reference;
            assert!((0.5..1.6).contains(&ratio), "{style:?} peak RMS {peak:.4} vs {reference:.4}");
            let half = rms(style, 0.5);
            assert!(half > 0.0 && half < peak * 1.05, "{style:?} grows with the curve: {half} -> {peak}");
        }
    }

    #[test]
    fn snare_roll_hits_on_the_grid_and_doubles_its_rate_as_it_builds() {
        // Count hits (envelope restarts) across 4 beats at each stage.
        let hits = |mix: f64| {
            let mut riser = Riser::new(SR);
            riser.mix.snap(mix);
            riser.set_params(mix, 2.2, 1.0, 0.0, 24.0);
            let samples_per_beat = SR as usize * 60 / 120;
            let mut count = 0;
            let mut prev = 0.0;
            for b in 0..(samples_per_beat * 4 / 64) {
                let mut block = StereoBlock::new(64);
                riser.process(&mut block, 120.0, 0.999 + (b * 64) as f64 / samples_per_beat as f64);
                if riser.hit_env > prev + 0.5 {
                    count += 1;
                }
                prev = riser.hit_env;
            }
            count
        };
        assert_eq!(hits(0.1), 4, "quarters");
        assert_eq!(hits(0.3), 8, "8ths");
        assert_eq!(hits(0.6), 16, "16ths");
        assert_eq!(hits(0.9), 32, "32nds");
    }

    #[test]
    fn styles_are_numbered_as_the_script_writes_them() {
        assert_eq!(RiserStyle::from_number(0.0), RiserStyle::NoiseSweep);
        assert_eq!(RiserStyle::from_number(1.4), RiserStyle::SnareRoll);
        assert_eq!(RiserStyle::from_number(4.0), RiserStyle::Shepard);
        assert_eq!(RiserStyle::from_number(99.0), RiserStyle::Whoosh);
        assert_eq!(RiserStyle::from_number(-3.0), RiserStyle::NoiseSweep);
    }
}
