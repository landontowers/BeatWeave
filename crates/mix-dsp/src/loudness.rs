use ebur128::{EbuR128, Mode};
use mix_types::MixError;

/// Measures EBU R128 integrated loudness (LUFS) for stereo `f64` samples.
pub fn measure_integrated_lufs(sample_rate: u32, left: &[f64], right: &[f64]) -> Result<f64, MixError> {
    if left.len() != right.len() {
        return Err(MixError::DspProcess("left and right channel lengths must match".into()));
    }

    let mut meter =
        EbuR128::new(2, sample_rate, Mode::I).map_err(|e| MixError::DspInit(format!("ebur128 init failed: {e}")))?;

    const CHUNK: usize = 4096;
    let mut interleaved = Vec::with_capacity(CHUNK * 2);
    for start in (0..left.len()).step_by(CHUNK) {
        let end = (start + CHUNK).min(left.len());
        interleaved.clear();
        for i in start..end {
            interleaved.push(left[i]);
            interleaved.push(right[i]);
        }
        meter
            .add_frames_f64(&interleaved)
            .map_err(|e| MixError::DspProcess(format!("ebur128 add_frames failed: {e}")))?;
    }

    meter.loudness_global().map_err(|e| MixError::DspProcess(format!("ebur128 loudness_global failed: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_lufs_and_rejects_mismatched_channels() {
        assert!(measure_integrated_lufs(48_000, &[0.0; 10], &[0.0; 5]).is_err());

        let sr = 48_000;
        let len = sr as usize * 2;
        let mut l = Vec::with_capacity(len);
        let mut r = Vec::with_capacity(len);
        for i in 0..len {
            let s = 0.25 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / sr as f64).sin();
            l.push(s);
            r.push(s);
        }
        let lufs = measure_integrated_lufs(sr, &l, &r).expect("lufs");
        assert!(lufs > -20.0 && lufs < -10.0, "unexpected LUFS: {lufs}");
    }
}
