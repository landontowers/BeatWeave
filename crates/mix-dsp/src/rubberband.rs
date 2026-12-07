use std::os::raw::{c_double, c_float, c_int, c_uint};
use std::ptr::NonNull;

use mix_types::MixError;

#[repr(C)]
struct RubberBandStateOpaque {
    _private: [u8; 0],
}

type RubberBandState = *mut RubberBandStateOpaque;

const OPTION_PROCESS_REALTIME: c_int = 0x0000_0001;
const OPTION_TRANSIENTS_MIXED: c_int = 0x0000_0100;
const OPTION_FORMANT_PRESERVED: c_int = 0x0100_0000;
const OPTION_CHANNELS_TOGETHER: c_int = 0x1000_0000;
const OPTION_ENGINE_FINER: c_int = 0x2000_0000;

unsafe extern "C" {
    fn rubberband_new(
        sample_rate: c_uint,
        channels: c_uint,
        options: c_int,
        initial_time_ratio: c_double,
        initial_pitch_scale: c_double,
    ) -> RubberBandState;
    fn rubberband_delete(state: RubberBandState);
    fn rubberband_reset(state: RubberBandState);
    fn rubberband_set_time_ratio(state: RubberBandState, ratio: c_double);
    fn rubberband_set_pitch_scale(state: RubberBandState, scale: c_double);
    fn rubberband_get_start_delay(state: RubberBandState) -> c_uint;
    fn rubberband_get_preferred_start_pad(state: RubberBandState) -> c_uint;
    fn rubberband_get_samples_required(state: RubberBandState) -> c_uint;
    fn rubberband_process(state: RubberBandState, input: *const *const c_float, samples: c_uint, final_block: c_int);
    fn rubberband_available(state: RubberBandState) -> c_int;
    fn rubberband_retrieve(state: RubberBandState, output: *const *mut c_float, samples: c_uint) -> c_uint;
}

/// Safe wrapper around `librubberband` R3 ("Finer") real-time stereo time stretcher.
pub struct RubberBandStretcher {
    state: NonNull<RubberBandStateOpaque>,
    in_left: Vec<f32>,
    in_right: Vec<f32>,
    out_left: Vec<f32>,
    out_right: Vec<f32>,
}

// Safety: Each RubberBandState is independent and owned exclusively by this wrapper.
unsafe impl Send for RubberBandStretcher {}

impl RubberBandStretcher {
    pub fn new(sample_rate: u32, initial_time_ratio: f64) -> Result<Self, MixError> {
        let options = OPTION_PROCESS_REALTIME
            | OPTION_ENGINE_FINER
            | OPTION_CHANNELS_TOGETHER
            | OPTION_TRANSIENTS_MIXED
            | OPTION_FORMANT_PRESERVED;

        let raw = unsafe { rubberband_new(sample_rate, 2, options, initial_time_ratio, 1.0) };
        let state = NonNull::new(raw).ok_or_else(|| MixError::DspInit("rubberband_new returned null".into()))?;

        Ok(Self {
            state,
            in_left: Vec::with_capacity(2048),
            in_right: Vec::with_capacity(2048),
            out_left: Vec::with_capacity(2048),
            out_right: Vec::with_capacity(2048),
        })
    }

    pub fn reset(&mut self) {
        unsafe { rubberband_reset(self.state.as_ptr()) };
    }

    pub fn set_time_ratio(&mut self, ratio: f64) {
        unsafe { rubberband_set_time_ratio(self.state.as_ptr(), ratio.clamp(0.25, 4.0)) };
    }

    pub fn set_pitch_scale(&mut self, scale: f64) {
        unsafe { rubberband_set_pitch_scale(self.state.as_ptr(), scale.clamp(0.25, 4.0)) };
    }

    pub fn start_delay(&self) -> usize {
        unsafe { rubberband_get_start_delay(self.state.as_ptr()) as usize }
    }

    pub fn preferred_start_pad(&self) -> usize {
        unsafe { rubberband_get_preferred_start_pad(self.state.as_ptr()) as usize }
    }

    pub fn samples_required(&self) -> usize {
        unsafe { rubberband_get_samples_required(self.state.as_ptr()) as usize }
    }

    pub fn process(&mut self, left: &[f64], right: &[f64], is_final: bool) {
        debug_assert_eq!(left.len(), right.len());
        self.in_left.clear();
        self.in_right.clear();
        self.in_left.extend(left.iter().map(|&x| x as f32));
        self.in_right.extend(right.iter().map(|&x| x as f32));

        let ptrs = [self.in_left.as_ptr(), self.in_right.as_ptr()];
        unsafe {
            rubberband_process(self.state.as_ptr(), ptrs.as_ptr(), left.len() as c_uint, if is_final { 1 } else { 0 });
        }
    }

    pub fn available(&self) -> usize {
        let avail = unsafe { rubberband_available(self.state.as_ptr()) };
        avail.max(0) as usize
    }

    pub fn retrieve(&mut self, out_l: &mut [f64], out_r: &mut [f64]) -> usize {
        let want = out_l.len().min(out_r.len());
        self.out_left.resize(want, 0.0);
        self.out_right.resize(want, 0.0);

        let mut ptrs = [self.out_left.as_mut_ptr(), self.out_right.as_mut_ptr()];
        let got = unsafe { rubberband_retrieve(self.state.as_ptr(), ptrs.as_mut_ptr(), want as c_uint) as usize };

        for i in 0..got {
            out_l[i] = self.out_left[i] as f64;
            out_r[i] = self.out_right[i] as f64;
        }
        got
    }
}

impl Drop for RubberBandStretcher {
    fn drop(&mut self) {
        unsafe { rubberband_delete(self.state.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rubberband_r3_stretches_stereo_sine() {
        let sr = 48_000;
        let mut rb = RubberBandStretcher::new(sr, 1.05).expect("rubberband init");
        let block = 512;
        let mut total_out = 0usize;
        let mut out_l = vec![0.0; block];
        let mut out_r = vec![0.0; block];

        for b in 0..20 {
            let mut in_l = Vec::with_capacity(block);
            let mut in_r = Vec::with_capacity(block);
            for i in 0..block {
                let n = b * block + i;
                let s = 0.5 * (2.0 * std::f64::consts::PI * 440.0 * n as f64 / sr as f64).sin();
                in_l.push(s);
                in_r.push(s);
            }
            rb.process(&in_l, &in_r, b == 19);
            while rb.available() > 0 {
                let want = rb.available().min(block);
                let got = rb.retrieve(&mut out_l[..want], &mut out_r[..want]);
                if got == 0 {
                    break;
                }
                total_out += got;
            }
        }
        assert!(total_out > block * 15, "expected stretched output, got {total_out}");
    }

    #[test]
    fn probe_rubberband_start_delay_alignment() {
        let sr = 48_000;
        for ratio in [0.85, 1.0, 1.15] {
            let mut rb = RubberBandStretcher::new(sr, ratio).expect("rb");
            let reported_delay = rb.start_delay();
            let start_pad = rb.preferred_start_pad();

            // Pre-pad `start_pad` zeros, then start a 1 kHz sine at sample index 0,
            // discarding `reported_delay` output samples.
            let mut pad_left = start_pad;
            let mut to_discard = reported_delay;
            let mut out = Vec::new();
            let mut s_idx = 0usize;
            for b in 0..60 {
                let mut in_l = vec![0.0_f64; 512];
                for v in &mut in_l {
                    if pad_left > 0 {
                        pad_left -= 1;
                    } else {
                        if s_idx < 24_000 {
                            *v = (2.0 * std::f64::consts::PI * 1000.0 * s_idx as f64 / sr as f64).sin();
                        }
                        s_idx += 1;
                    }
                }
                rb.process(&in_l, &in_l, b == 59);
                while rb.available() > 0 {
                    let want = rb.available().min(512);
                    let mut tmp_l = vec![0.0; want];
                    let mut tmp_r = vec![0.0; want];
                    let got = rb.retrieve(&mut tmp_l, &mut tmp_r);
                    let skip = to_discard.min(got);
                    to_discard -= skip;
                    out.extend_from_slice(&tmp_l[skip..got]);
                }
            }
            let first_nz = out.iter().position(|&x| x.abs() > 0.05).unwrap_or(99999);
            eprintln!("ratio={ratio}: start_delay={reported_delay}, start_pad={start_pad}, first_nz={first_nz}");
            assert!(first_nz < 48, "ratio={ratio}: sine should start near compensated sample 0, got {first_nz}");
        }
    }
}
