use mix_types::FilterMode;

use crate::buffer::StereoBlock;
use crate::smoother::OnePoleSmoother;

#[derive(Debug, Clone, Copy, Default)]
struct SvFilterChannel {
    ic1eq: f64,
    ic2eq: f64,
}

impl SvFilterChannel {
    #[inline]
    fn process(&mut self, v0: f64, mode: FilterMode, g: f64, k: f64) -> f64 {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;

        let v3 = v0 - self.ic2eq;
        let v1 = a1 * self.ic1eq + a2 * v3;
        let v2 = self.ic2eq + a2 * self.ic1eq + a3 * v3;

        self.ic1eq = crate::flush_denormal(2.0 * v1 - self.ic1eq);
        self.ic2eq = crate::flush_denormal(2.0 * v2 - self.ic2eq);

        match mode {
            FilterMode::Bypass => v0,
            FilterMode::LowPass => v2,
            FilterMode::BandPass => v1,
            FilterMode::HighPass => v0 - k * v1 - v2,
            FilterMode::Notch => v0 - k * v1,
        }
    }

    fn reset(&mut self) {
        self.ic1eq = 0.0;
        self.ic2eq = 0.0;
    }
}

/// 2x-oversampled Zero-Delay Feedback State-Variable Filter (ZDF-SVF)
/// for smooth, resonant DJ LPF/HPF/BPF sweeps without instability.
pub struct DjFilter {
    sample_rate: u32,
    mode: FilterMode,
    bypassed: bool,
    left: SvFilterChannel,
    right: SvFilterChannel,
    cutoff_hz: OnePoleSmoother,
    resonance_q: OnePoleSmoother,
    mix: OnePoleSmoother,
    prev_l: f64,
    prev_r: f64,
}

impl DjFilter {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate,
            mode: FilterMode::Bypass,
            bypassed: true,
            left: SvFilterChannel::default(),
            right: SvFilterChannel::default(),
            cutoff_hz: OnePoleSmoother::new(1_000.0, 10.0, sample_rate),
            resonance_q: OnePoleSmoother::new(0.707, 10.0, sample_rate),
            mix: OnePoleSmoother::new(0.0, 8.0, sample_rate),
            prev_l: 0.0,
            prev_r: 0.0,
        }
    }

    pub fn set_params(&mut self, mode: FilterMode, cutoff_hz: f64, resonance_q: f64, mix: f64) {
        let max_freq = (self.sample_rate as f64 * 0.45).min(20_000.0);
        self.cutoff_hz.set_target(cutoff_hz.clamp(20.0, max_freq));
        self.resonance_q.set_target(resonance_q.clamp(0.5, 12.0));
        if mode == FilterMode::Bypass {
            // Keep filtering with the last active topology while `mix` ramps smoothly to 0.
            self.bypassed = true;
            self.mix.set_target(0.0);
        } else {
            self.mode = mode;
            self.bypassed = false;
            self.mix.set_target(mix.clamp(0.0, 1.0));
        }
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if (self.bypassed || self.mode == FilterMode::Bypass) && self.mix.current() < 1e-4 {
            return;
        }
        // 2x oversampled internal sample rate
        let os_sr = self.sample_rate as f64 * 2.0;

        for (l, r) in block.left.iter_mut().zip(block.right.iter_mut()) {
            let cutoff = self.cutoff_hz.next();
            let q = self.resonance_q.next();
            let wet = self.mix.next();

            let g = (std::f64::consts::PI * cutoff / os_sr).tan();
            let k = 1.0 / q;

            let dry_l = *l;
            let dry_r = *r;

            // Linearly interpolated 2x oversampling
            let mid_l = 0.5 * (self.prev_l + dry_l);
            let mid_r = 0.5 * (self.prev_r + dry_r);
            self.prev_l = dry_l;
            self.prev_r = dry_r;

            let _ = self.left.process(mid_l, self.mode, g, k);
            let out_l = self.left.process(dry_l, self.mode, g, k);

            let _ = self.right.process(mid_r, self.mode, g, k);
            let out_r = self.right.process(dry_r, self.mode, g, k);

            *l = dry_l * (1.0 - wet) + out_l * wet;
            *r = dry_r * (1.0 - wet) + out_r * wet;
        }
    }

    pub fn reset(&mut self) {
        self.mode = FilterMode::Bypass;
        self.bypassed = true;
        self.mix.snap(0.0);
        self.left.reset();
        self.right.reset();
        self.prev_l = 0.0;
        self.prev_r = 0.0;
    }
}

/// Pioneer-style bipolar DJ Color Filter:
/// `0.0` = bypass, `< 0.0` = LPF sweep (`18 kHz -> 80 Hz`), `> 0.0` = HPF sweep (`20 Hz -> 8 kHz`).
pub struct BipolarColorFilter {
    inner: DjFilter,
    color: f64,
}

impl BipolarColorFilter {
    pub fn new(sample_rate: u32) -> Self {
        Self { inner: DjFilter::new(sample_rate), color: 0.0 }
    }

    pub fn set_color(&mut self, color: f64) {
        self.color = color.clamp(-1.0, 1.0);
        if self.color.abs() < 0.015 {
            self.inner.set_params(FilterMode::Bypass, 1_000.0, 0.707, 1.0);
        } else if self.color < 0.0 {
            let t = (-self.color).clamp(0.0, 1.0);
            let hz = 18_000.0 * (80.0 / 18_000.0_f64).powf(t);
            self.inner.set_params(FilterMode::LowPass, hz, 1.1, 1.0);
        } else {
            let t = self.color.clamp(0.0, 1.0);
            let hz = 20.0 * (8_000.0 / 20.0_f64).powf(t);
            self.inner.set_params(FilterMode::HighPass, hz, 1.1, 1.0);
        }
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        self.inner.process(block);
    }

    pub fn reset(&mut self) {
        self.inner.reset();
    }
}

/// Dedicated 24 dB/oct (4-pole cascaded ZDF-SVF) Low-Pass or High-Pass DJ sweep filter.
/// - Low-Pass: `0%` = bypass, `0% -> 100%` sweeps `16 kHz -> 30 Hz`.
/// - High-Pass: `0%` = bypass, `0% -> 100%` sweeps `20 Hz -> 14 kHz`.
pub struct SweepFilter {
    stage1: DjFilter,
    stage2: DjFilter,
    mode: FilterMode,
    wet: OnePoleSmoother,
    active: bool,
    dry_l: Vec<f64>,
    dry_r: Vec<f64>,
}

impl SweepFilter {
    pub fn low_pass(sample_rate: u32) -> Self {
        Self::with_mode(sample_rate, FilterMode::LowPass)
    }

    pub fn high_pass(sample_rate: u32) -> Self {
        Self::with_mode(sample_rate, FilterMode::HighPass)
    }

    fn with_mode(sample_rate: u32, mode: FilterMode) -> Self {
        let mut stage1 = DjFilter::new(sample_rate);
        let mut stage2 = DjFilter::new(sample_rate);
        let open_hz = match mode {
            FilterMode::HighPass => 20.0,
            _ => 16_000.0,
        };
        stage1.cutoff_hz.snap(open_hz);
        stage2.cutoff_hz.snap(open_hz);
        Self {
            stage1,
            stage2,
            mode,
            wet: OnePoleSmoother::new(0.0, 8.0, sample_rate),
            active: false,
            dry_l: Vec::new(),
            dry_r: Vec::new(),
        }
    }

    pub fn set_params(&mut self, amount: f64, resonance_q: f64) {
        let amt = amount.clamp(0.0, 1.0);
        let q = resonance_q.clamp(0.5, 8.0);
        if amt < 0.005 {
            self.active = false;
            self.wet.set_target(0.0);
            let open_hz = match self.mode {
                FilterMode::HighPass => 20.0,
                _ => 16_000.0,
            };
            self.stage1.set_params(self.mode, open_hz, q, 1.0);
            self.stage2.set_params(self.mode, open_hz, 0.707, 1.0);
            return;
        }
        self.active = true;
        self.wet.set_target((amt / 0.03).min(1.0));
        let hz = match self.mode {
            FilterMode::HighPass => 20.0 * (14_000.0 / 20.0_f64).powf(amt),
            _ => 16_000.0 * (30.0 / 16_000.0_f64).powf(amt),
        };
        self.stage1.set_params(self.mode, hz, q, 1.0);
        self.stage2.set_params(self.mode, hz, 0.707, 1.0);
    }

    pub fn process(&mut self, block: &mut StereoBlock) {
        if !self.active && self.wet.current() < 1e-4 {
            return;
        }
        let n = block.left.len().min(block.right.len());
        self.dry_l.clear();
        self.dry_r.clear();
        self.dry_l.extend_from_slice(&block.left[..n]);
        self.dry_r.extend_from_slice(&block.right[..n]);

        self.stage1.process(block);
        self.stage2.process(block);

        for i in 0..n {
            let w = self.wet.next();
            block.left[i] = self.dry_l[i] * (1.0 - w) + block.left[i] * w;
            block.right[i] = self.dry_r[i] * (1.0 - w) + block.right[i] * w;
        }
    }

    pub fn reset(&mut self) {
        self.stage1.reset();
        self.stage2.reset();
        self.wet.snap(0.0);
        self.active = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svf_lpf_and_hpf_attenuate_stopbands() {
        let sr = 48_000;
        let mut lpf = DjFilter::new(sr);
        lpf.set_params(FilterMode::LowPass, 200.0, 0.707, 1.0);
        lpf.cutoff_hz.snap(200.0);

        let mut block = StereoBlock::new(4096);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 8000.0 * i as f64 / sr as f64).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        lpf.process(&mut block);
        let lpf_peak = block.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(lpf_peak < 0.02, "8 kHz should be attenuated by 200 Hz LPF, got {lpf_peak}");

        let mut hpf = DjFilter::new(sr);
        hpf.set_params(FilterMode::HighPass, 2000.0, 0.707, 1.0);
        hpf.cutoff_hz.snap(2000.0);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 60.0 * i as f64 / sr as f64).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        hpf.process(&mut block);
        let hpf_peak = block.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(hpf_peak < 0.02, "60 Hz should be attenuated by 2 kHz HPF, got {hpf_peak}");

        hpf.reset();
        hpf.set_params(FilterMode::Bypass, 1000.0, 0.707, 1.0);
        block.left.fill(0.5);
        block.right.fill(0.5);
        hpf.process(&mut block);
        assert!((block.left[0] - 0.5).abs() < 1e-9);

        // Switching an active filter to Bypass ramps wet down instead of jumping to dry on sample 0.
        let mut ramp = DjFilter::new(sr);
        ramp.set_params(FilterMode::LowPass, 200.0, 0.707, 1.0);
        let mut settle = StereoBlock::new(4096);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 6000.0 * i as f64 / sr as f64).sin();
            settle.left[i] = s;
            settle.right[i] = s;
        }
        ramp.process(&mut settle);
        ramp.set_params(FilterMode::Bypass, 200.0, 0.707, 1.0);
        let mut dc_in = StereoBlock::new(4096);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 6000.0 * (4096 + i) as f64 / sr as f64).sin();
            dc_in.left[i] = s;
            dc_in.right[i] = s;
        }
        ramp.process(&mut dc_in);
        let head_peak = dc_in.left[..64].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        let tail_peak = dc_in.left[3000..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(head_peak < 0.25, "bypass should ramp smoothly rather than jump immediately: {head_peak}");
        assert!(tail_peak > 0.95, "after ramp-out, signal should be dry again: {tail_peak}");
    }

    fn peak_sine(sr: u32, freq: f64, mode: FilterMode, cutoff: f64, q: f64) -> f64 {
        let mut f = DjFilter::new(sr);
        f.set_params(mode, cutoff, q, 1.0);
        let mut block = StereoBlock::new(4096);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin();
            block.left[i] = s;
            block.right[i] = s;
        }
        f.process(&mut block);
        block.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()))
    }

    #[test]
    fn dj_filter_bandpass_notch_and_bipolar_color() {
        let sr = 48_000;
        let bp_pass = peak_sine(sr, 1000.0, FilterMode::BandPass, 1000.0, 1.5);
        let bp_low = peak_sine(sr, 80.0, FilterMode::BandPass, 1000.0, 1.5);
        let bp_high = peak_sine(sr, 10_000.0, FilterMode::BandPass, 1000.0, 1.5);
        assert!(bp_pass > 0.7, "bandpass should pass 1 kHz, got {bp_pass}");
        assert!(bp_low < 0.25 && bp_high < 0.25, "bandpass stopbands too loud: low={bp_low}, high={bp_high}");

        let notch_cut = peak_sine(sr, 1000.0, FilterMode::Notch, 1000.0, 2.0);
        let notch_pass = peak_sine(sr, 100.0, FilterMode::Notch, 1000.0, 2.0);
        assert!(notch_cut < 0.15, "notch should cut center frequency, got {notch_cut}");
        assert!(notch_pass > 0.85, "notch should pass far frequency, got {notch_pass}");

        // BipolarColorFilter: deadzone bypass, negative LPF, positive HPF
        let mut color = BipolarColorFilter::new(sr);
        let mut blk = StereoBlock::new(4096);
        blk.left.fill(0.25);
        blk.right.fill(-0.25);
        color.set_color(0.0);
        color.process(&mut blk);
        assert!((blk.left[0] - 0.25).abs() < 1e-9);

        color.reset();
        color.set_color(-0.9);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 10_000.0 * i as f64 / sr as f64).sin();
            blk.left[i] = s;
            blk.right[i] = s;
        }
        color.process(&mut blk);
        let lpf_high = blk.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(lpf_high < 0.1, "negative color should low-pass 10 kHz, got {lpf_high}");

        color.reset();
        color.set_color(0.9);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 50.0 * i as f64 / sr as f64).sin();
            blk.left[i] = s;
            blk.right[i] = s;
        }
        color.process(&mut blk);
        let hpf_low = blk.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(hpf_low < 0.1, "positive color should high-pass 50 Hz, got {hpf_low}");

        // SweepFilter dedicated LPF and HPF: bypass at 0%, attenuate stopbands when active
        let mut lpf = SweepFilter::low_pass(sr);
        let mut s_blk = StereoBlock::new(4096);
        s_blk.left.fill(0.3);
        s_blk.right.fill(0.3);
        lpf.set_params(0.0, 1.0);
        lpf.process(&mut s_blk);
        assert!((s_blk.left[0] - 0.3).abs() < 1e-9);

        lpf.reset();
        lpf.set_params(0.75, 1.0);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 2_000.0 * i as f64 / sr as f64).sin();
            s_blk.left[i] = s;
            s_blk.right[i] = s;
        }
        lpf.process(&mut s_blk);
        let lp_atten = s_blk.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(lp_atten < 0.015, "24 dB/oct SweepFilter LPF should strongly attenuate 2 kHz at 75%, got {lp_atten}");

        let mut hpf = SweepFilter::high_pass(sr);
        hpf.set_params(0.75, 1.0);
        for i in 0..4096 {
            let s = (2.0 * std::f64::consts::PI * 100.0 * i as f64 / sr as f64).sin();
            s_blk.left[i] = s;
            s_blk.right[i] = s;
        }
        hpf.process(&mut s_blk);
        let hp_atten = s_blk.left[2048..].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!(hp_atten < 0.015, "24 dB/oct SweepFilter HPF should strongly attenuate 100 Hz at 75%, got {hp_atten}");
    }
}
