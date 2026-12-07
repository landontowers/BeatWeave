use std::sync::atomic::{AtomicBool, Ordering};

use mix_types::MixError;
use rubato::{
    Resampler, SincFixedIn, SincFixedOut, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};

/// Vinyl-style variable-speed stereo resampler (pitch shifts proportionally with tempo).
pub struct VinylResampler {
    inner: SincFixedOut<f64>,
    scratch_in: [Vec<f64>; 2],
    scratch_out: [Vec<f64>; 2],
}

impl VinylResampler {
    pub fn new(initial_ratio: f64, output_block_size: usize) -> Result<Self, MixError> {
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Cubic,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let inner = SincFixedOut::<f64>::new(initial_ratio.clamp(0.25, 4.0), 4.0, params, output_block_size, 2)
            .map_err(|e| MixError::DspInit(format!("rubato init failed: {e}")))?;

        let max_in = inner.input_frames_max();
        Ok(Self {
            inner,
            scratch_in: [Vec::with_capacity(max_in), Vec::with_capacity(max_in)],
            scratch_out: [vec![0.0; output_block_size], vec![0.0; output_block_size]],
        })
    }

    pub fn input_frames_next(&self) -> usize {
        self.inner.input_frames_next()
    }

    pub fn output_delay(&self) -> usize {
        self.inner.output_delay()
    }

    pub fn set_resample_ratio(&mut self, ratio: f64) -> Result<(), MixError> {
        self.inner
            .set_resample_ratio(ratio.clamp(0.25, 4.0), true)
            .map_err(|e| MixError::DspProcess(format!("rubato ratio error: {e}")))
    }

    pub fn process_block(
        &mut self,
        in_left: &[f64],
        in_right: &[f64],
        out_left: &mut [f64],
        out_right: &mut [f64],
    ) -> Result<(), MixError> {
        self.scratch_in[0].clear();
        self.scratch_in[1].clear();
        self.scratch_in[0].extend_from_slice(in_left);
        self.scratch_in[1].extend_from_slice(in_right);

        let (_, out_frames) = self
            .inner
            .process_into_buffer(&self.scratch_in, &mut self.scratch_out, None)
            .map_err(|e| MixError::DspProcess(format!("rubato process error: {e}")))?;

        let n = out_frames.min(out_left.len()).min(out_right.len());
        out_left[..n].copy_from_slice(&self.scratch_out[0][..n]);
        out_right[..n].copy_from_slice(&self.scratch_out[1][..n]);
        Ok(())
    }

    pub fn reset(&mut self) {
        self.inner.reset();
    }
}

/// Fixed-ratio stereo sample-rate converter for a stream of blocks, e.g. from a mix's sample rate
/// to the audio device's. Each call converts one block of up to `chunk_size` frames; a shorter
/// final block is zero-padded.
pub struct StreamResampler {
    inner: SincFixedIn<f64>,
    chunk_size: usize,
    input: [Vec<f64>; 2],
    output: [Vec<f64>; 2],
}

impl StreamResampler {
    pub fn new(src_rate: u32, dst_rate: u32, chunk_size: usize) -> Result<Self, MixError> {
        if src_rate == 0 || dst_rate == 0 || chunk_size == 0 {
            return Err(MixError::DspInit("stream resampler needs non-zero rates and chunk size".into()));
        }
        let params = SincInterpolationParameters {
            sinc_len: 128,
            f_cutoff: 0.95,
            interpolation: SincInterpolationType::Cubic,
            oversampling_factor: 128,
            window: WindowFunction::BlackmanHarris2,
        };
        let inner = SincFixedIn::<f64>::new(dst_rate as f64 / src_rate as f64, 1.0, params, chunk_size, 2)
            .map_err(|e| MixError::DspInit(format!("rubato init failed: {e}")))?;
        let out_max = inner.output_frames_max();
        Ok(Self {
            inner,
            chunk_size,
            input: [vec![0.0; chunk_size], vec![0.0; chunk_size]],
            output: [vec![0.0; out_max], vec![0.0; out_max]],
        })
    }

    /// Maximum number of output frames one [`Self::process`] call can emit.
    pub fn max_output_frames(&self) -> usize {
        self.output[0].len()
    }

    /// Converts one block (handling short trailing chunks without zero-padding),
    /// returning the resampled `(left, right)` frames.
    pub fn process(&mut self, left: &[f64], right: &[f64]) -> Result<(&[f64], &[f64]), MixError> {
        let n = left.len().min(right.len()).min(self.chunk_size);
        if n == 0 {
            return Ok((&self.output[0][..0], &self.output[1][..0]));
        }
        let written = if n < self.chunk_size {
            let (_, written) = self
                .inner
                .process_partial_into_buffer(Some(&[&left[..n], &right[..n]]), &mut self.output, None)
                .map_err(|e| MixError::DspProcess(format!("rubato partial process error: {e}")))?;
            written
        } else {
            for (buf, src) in self.input.iter_mut().zip([left, right]) {
                buf[..n].copy_from_slice(&src[..n]);
            }
            let (_, written) = self
                .inner
                .process_into_buffer(&self.input, &mut self.output, None)
                .map_err(|e| MixError::DspProcess(format!("rubato process error: {e}")))?;
            written
        };
        Ok((&self.output[0][..written], &self.output[1][..written]))
    }
}

/// Converts a stereo `f64` buffer from `src_rate` to `dst_rate` using windowed-sinc interpolation.
pub fn resample_stereo(
    src_rate: u32,
    dst_rate: u32,
    left: &[f64],
    right: &[f64],
) -> Result<(Vec<f64>, Vec<f64>), MixError> {
    resample_stereo_inner(src_rate, dst_rate, left, right, None, |v| v, |v| v)
}

/// Converts a stereo `f32` buffer from `src_rate` to `dst_rate`, aborting early if `cancel` is set.
pub fn resample_stereo_f32_cancellable(
    src_rate: u32,
    dst_rate: u32,
    left: &[f32],
    right: &[f32],
    cancel: Option<&AtomicBool>,
) -> Result<(Vec<f32>, Vec<f32>), MixError> {
    resample_stereo_inner(src_rate, dst_rate, left, right, cancel, f64::from, |v| v as f32)
}

fn resample_stereo_inner<T: Copy>(
    src_rate: u32,
    dst_rate: u32,
    left: &[T],
    right: &[T],
    cancel: Option<&AtomicBool>,
    to_f64: impl Fn(T) -> f64,
    from_f64: impl Fn(f64) -> T,
) -> Result<(Vec<T>, Vec<T>), MixError> {
    if left.len() != right.len() {
        return Err(MixError::DspProcess("left and right channel lengths must match for resampling".into()));
    }
    if src_rate == dst_rate || left.is_empty() {
        return Ok((left.to_vec(), right.to_vec()));
    }

    let ratio = dst_rate as f64 / src_rate as f64;
    let out_chunk = 1024_usize;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Cubic,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let mut resampler = SincFixedOut::<f64>::new(ratio, 1.0, params, out_chunk, 2)
        .map_err(|e| MixError::DspInit(format!("rubato src init failed: {e}")))?;

    let expected_out = (left.len() as f64 * ratio).round() as usize;
    let mut out_l = Vec::with_capacity(expected_out + out_chunk);
    let mut out_r = Vec::with_capacity(expected_out + out_chunk);

    let max_in = resampler.input_frames_max();
    let mut in_buf = [Vec::with_capacity(max_in), Vec::with_capacity(max_in)];
    let mut out_buf = [vec![0.0; out_chunk], vec![0.0; out_chunk]];
    let mut pos = 0_usize;

    while out_l.len() < expected_out {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MixError::DspProcess("resampling cancelled".into()));
        }
        let need = resampler.input_frames_next();
        in_buf[0].clear();
        in_buf[1].clear();

        let avail = left.len().saturating_sub(pos);
        let take = avail.min(need);
        in_buf[0].extend(left[pos..pos + take].iter().copied().map(&to_f64));
        in_buf[1].extend(right[pos..pos + take].iter().copied().map(&to_f64));
        if take < need {
            in_buf[0].resize(need, 0.0);
            in_buf[1].resize(need, 0.0);
        }
        pos = (pos + take).min(left.len());

        let (_, got) = resampler
            .process_into_buffer(&in_buf, &mut out_buf, None)
            .map_err(|e| MixError::DspProcess(format!("rubato src process failed: {e}")))?;

        out_l.extend(out_buf[0][..got].iter().copied().map(&from_f64));
        out_r.extend(out_buf[1][..got].iter().copied().map(&from_f64));
    }

    out_l.truncate(expected_out);
    out_r.truncate(expected_out);
    Ok((out_l, out_r))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vinyl_resampler_processes_and_updates_ratio() {
        let mut r = VinylResampler::new(1.05, 512).expect("resampler init");
        let need = r.input_frames_next();
        assert!(need > 0);
        let in_l = vec![0.25; need];
        let in_r = vec![-0.25; need];
        let mut out_l = vec![0.0; 512];
        let mut out_r = vec![0.0; 512];
        r.process_block(&in_l, &in_r, &mut out_l, &mut out_r).expect("process");
        let delay = r.output_delay();
        assert!(delay > 0 && delay < 256, "unexpected output_delay {delay}");
        r.set_resample_ratio(0.95).expect("set ratio");
        r.reset();
    }

    #[test]
    fn resample_stereo_converts_44100_to_48000_preserving_duration_and_tone() {
        let src_sr = 44_100;
        let dst_sr = 48_000;
        let in_l: Vec<f64> = (0..src_sr as usize)
            .map(|i| 0.5 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / src_sr as f64).sin())
            .collect();
        let in_r = in_l.clone();

        let (id_l, _) = resample_stereo(src_sr, src_sr, &in_l, &in_r).unwrap();
        assert_eq!(id_l.len(), src_sr as usize);

        let (out_l, out_r) = resample_stereo(src_sr, dst_sr, &in_l, &in_r).unwrap();
        assert_eq!(out_l.len(), dst_sr as usize);
        assert_eq!(out_r.len(), dst_sr as usize);

        // Verify 1 kHz tone amplitude is preserved in steady-state middle
        let peak = out_l[4000..44_000].iter().fold(0.0_f64, |m, &x| m.max(x.abs()));
        assert!((peak - 0.5).abs() < 0.02, "expected ~0.5 peak, got {peak}");
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;

    #[test]
    fn stream_resampler_converts_rate_and_keeps_pitch() {
        let (src, dst, chunk) = (44_100_u32, 48_000_u32, 512_usize);
        let mut rs = StreamResampler::new(src, dst, chunk).unwrap();
        let freq = 1_000.0;
        let blocks = 200;
        let mut out = Vec::new();
        for b in 0..blocks {
            let block: Vec<f64> = (0..chunk)
                .map(|i| (2.0 * std::f64::consts::PI * freq * (b * chunk + i) as f64 / src as f64).sin())
                .collect();
            let (l, _) = rs.process(&block, &block).unwrap();
            out.extend_from_slice(l);
        }
        let expected = (blocks * chunk) as f64 * dst as f64 / src as f64;
        assert!((out.len() as f64 - expected).abs() <= chunk as f64, "{} frames", out.len());

        // Count rising zero crossings over a steady 1 s stretch: should be ~1000 at the new rate.
        let steady = &out[dst as usize / 4..dst as usize / 4 + dst as usize];
        let crossings = steady.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
        assert!((crossings as f64 - freq).abs() <= 2.0, "{crossings} crossings");
    }

    #[test]
    fn stream_resampler_pads_short_final_block() {
        let mut rs = StreamResampler::new(48_000, 44_100, 256).unwrap();
        let (l, r) = rs.process(&[0.5; 100], &[0.5; 100]).unwrap();
        assert_eq!(l.len(), r.len());
        assert!(!l.is_empty() && l.len() <= 256);
    }
}
