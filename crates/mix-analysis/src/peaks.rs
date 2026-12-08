use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PeakBucket {
    pub min: f32,
    pub max: f32,
    pub rms: f32,
    #[serde(default)]
    pub low: f32,
    #[serde(default)]
    pub mid_high: f32,
}

/// Second-order Butterworth biquad (Direct Form II Transposed) for 250 Hz band-splitting.
#[derive(Debug, Clone, Copy, Default)]
struct Biquad2 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad2 {
    fn lowpass(freq_hz: f64, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f64;
        let f = freq_hz.clamp(20.0, sr * 0.45);
        let w0 = 2.0 * std::f64::consts::PI * f / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / std::f64::consts::SQRT_2;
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

    fn highpass(freq_hz: f64, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f64;
        let f = freq_hz.clamp(20.0, sr * 0.45);
        let w0 = 2.0 * std::f64::consts::PI * f / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / std::f64::consts::SQRT_2;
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

    #[inline]
    fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// Downsampled waveform peak representation (including `< 250 Hz` Low and `>= 250 Hz` Mid/High bands).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaveformPeaks {
    pub samples_per_bucket: usize,
    #[serde(default)]
    pub has_bands: bool,
    pub buckets: Vec<PeakBucket>,
}

impl WaveformPeaks {
    pub fn compute(left: &[f64], right: &[f64], samples_per_bucket: usize) -> Self {
        Self::compute_bands(left, right, 48_000, samples_per_bucket)
    }

    pub fn compute_bands(left: &[f64], right: &[f64], sample_rate: u32, samples_per_bucket: usize) -> Self {
        let step = samples_per_bucket.max(1);
        let len = left.len().min(right.len());
        let mut buckets = Vec::with_capacity(len.div_ceil(step));

        // 24 dB/oct Linkwitz-Riley crossover at 250 Hz (matching IsolatorEq3 Low/Mid split)
        const XOVER_HZ: f64 = 250.0;
        let mut lp1 = Biquad2::lowpass(XOVER_HZ, sample_rate);
        let mut lp2 = Biquad2::lowpass(XOVER_HZ, sample_rate);
        let mut hp1 = Biquad2::highpass(XOVER_HZ, sample_rate);
        let mut hp2 = Biquad2::highpass(XOVER_HZ, sample_rate);

        for start in (0..len).step_by(step) {
            let end = (start + step).min(len);
            let mut min_v = f32::MAX;
            let mut max_v = f32::MIN;
            let mut sum_sq = 0.0_f64;
            let mut low_peak = 0.0_f32;
            let mut mh_peak = 0.0_f32;

            for i in start..end {
                let mono = 0.5 * (left[i] + right[i]);
                let m32 = mono as f32;
                min_v = min_v.min(m32);
                max_v = max_v.max(m32);
                sum_sq += mono * mono;

                let low_s = lp2.tick(lp1.tick(mono)).abs() as f32;
                let mh_s = hp2.tick(hp1.tick(mono)).abs() as f32;
                low_peak = low_peak.max(low_s);
                mh_peak = mh_peak.max(mh_s);
            }

            let count = (end - start) as f64;
            let rms = (sum_sq / count).sqrt() as f32;
            buckets.push(PeakBucket { min: min_v, max: max_v, rms, low: low_peak, mid_high: mh_peak });
        }

        Self { samples_per_bucket: step, has_bands: true, buckets }
    }

    const BINARY_MAGIC: [u8; 4] = *b"DJPK";
    const BINARY_VERSION: u8 = 1;

    /// Encodes peaks in a compact binary layout (`<hash>.peaks`) so compiling mixes doesn't parse
    /// megabytes of JSON.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(22 + self.buckets.len() * 20);
        out.extend_from_slice(&Self::BINARY_MAGIC);
        out.push(Self::BINARY_VERSION);
        out.push(u8::from(self.has_bands));
        out.extend_from_slice(&(self.samples_per_bucket as u64).to_le_bytes());
        out.extend_from_slice(&(self.buckets.len() as u64).to_le_bytes());
        for b in &self.buckets {
            out.extend_from_slice(&b.min.to_le_bytes());
            out.extend_from_slice(&b.max.to_le_bytes());
            out.extend_from_slice(&b.rms.to_le_bytes());
            out.extend_from_slice(&b.low.to_le_bytes());
            out.extend_from_slice(&b.mid_high.to_le_bytes());
        }
        out
    }

    /// Decodes a binary `<hash>.peaks` payload; returns `None` if malformed or unsupported.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 22 || bytes[0..4] != Self::BINARY_MAGIC || bytes[4] != Self::BINARY_VERSION {
            return None;
        }
        let has_bands = match bytes[5] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let samples_per_bucket = u64::from_le_bytes(bytes[6..14].try_into().ok()?) as usize;
        let count = u64::from_le_bytes(bytes[14..22].try_into().ok()?) as usize;
        let expected_len = 22usize.checked_add(count.checked_mul(20)?)?;
        if bytes.len() != expected_len || samples_per_bucket == 0 {
            return None;
        }
        let mut buckets = Vec::with_capacity(count);
        for chunk in bytes[22..].as_chunks::<20>().0 {
            buckets.push(PeakBucket {
                min: f32::from_le_bytes(chunk[0..4].try_into().ok()?),
                max: f32::from_le_bytes(chunk[4..8].try_into().ok()?),
                rms: f32::from_le_bytes(chunk[8..12].try_into().ok()?),
                low: f32::from_le_bytes(chunk[12..16].try_into().ok()?),
                mid_high: f32::from_le_bytes(chunk[16..20].try_into().ok()?),
            });
        }
        Some(Self { samples_per_bucket, has_bands, buckets })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_peak_buckets_and_handles_empty() {
        let empty = WaveformPeaks::compute(&[], &[], 4);
        assert!(empty.buckets.is_empty());

        let l = [0.0, 0.5, -0.5, 1.0, 0.2];
        let r = [0.0, 0.5, -0.5, 1.0, 0.2];
        let peaks = WaveformPeaks::compute(&l, &r, 4);
        assert_eq!(peaks.buckets.len(), 2);
        assert!(peaks.has_bands);
        assert!((peaks.buckets[0].min + 0.5).abs() < 1e-6);
        assert!((peaks.buckets[0].max - 1.0).abs() < 1e-6);
        assert!((peaks.buckets[1].rms - 0.2).abs() < 1e-6);
    }

    #[test]
    fn separates_low_and_mid_high_bands() {
        let sr = 48_000;
        let n = 4_800; // 100 ms
        let sub_bass: Vec<f64> =
            (0..n).map(|i| (2.0 * std::f64::consts::PI * 60.0 * i as f64 / sr as f64).sin()).collect();
        let hi_tone: Vec<f64> =
            (0..n).map(|i| (2.0 * std::f64::consts::PI * 3_000.0 * i as f64 / sr as f64).sin()).collect();

        let low_peaks = WaveformPeaks::compute_bands(&sub_bass, &sub_bass, sr, 256);
        let hi_peaks = WaveformPeaks::compute_bands(&hi_tone, &hi_tone, sr, 256);

        let last_low = low_peaks.buckets.last().unwrap();
        assert!(last_low.low > 0.8 && last_low.mid_high < 0.1);

        let last_hi = hi_peaks.buckets.last().unwrap();
        assert!(last_hi.mid_high > 0.8 && last_hi.low < 0.1);
    }

    #[test]
    fn compute_bands_handles_empty_and_partial_final_bucket() {
        let empty = WaveformPeaks::compute_bands(&[], &[], 48_000, 128);
        assert!(empty.buckets.is_empty());
        assert!(empty.has_bands);

        let l = vec![0.4; 25];
        let r = vec![0.4; 25];
        let peaks = WaveformPeaks::compute_bands(&l, &r, 48_000, 10);
        assert_eq!(peaks.samples_per_bucket, 10);
        assert_eq!(peaks.buckets.len(), 3);
        assert!((peaks.buckets[2].rms - 0.4).abs() < 1e-6);
    }

    #[test]
    fn binary_peaks_round_trip_and_rejects_corrupt_data() {
        let peaks = WaveformPeaks {
            samples_per_bucket: 256,
            has_bands: true,
            buckets: vec![
                PeakBucket { min: -0.5, max: 0.75, rms: 0.3, low: 0.2, mid_high: 0.4 },
                PeakBucket { min: -0.1, max: 0.2, rms: 0.05, low: 0.01, mid_high: 0.08 },
            ],
        };
        let bytes = peaks.to_bytes();
        assert_eq!(WaveformPeaks::from_bytes(&bytes), Some(peaks));
        assert_eq!(WaveformPeaks::from_bytes(&bytes[..bytes.len() - 1]), None);
        assert_eq!(WaveformPeaks::from_bytes(b"NOPE"), None);
    }
}
