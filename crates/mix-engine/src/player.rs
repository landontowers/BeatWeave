use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use cpal::SampleFormat;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use mix_dsp::{StreamResampler, resample_stereo};
use mix_types::{MixError, Relock};

use crate::renderer::{MixPlaybackEngine, RenderedAudio};

const STREAM_ERR_NONE: u8 = 0;
const STREAM_ERR_REBUILD: u8 = 1;
const STREAM_ERR_FATAL: u8 = 2;

/// Wait-free single-producer single-consumer stereo ring buffer (`AtomicU64` slots, zero `unsafe`).
struct SpscStereoRing {
    slots: Box<[AtomicU64]>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl SpscStereoRing {
    fn new(pow2_cap: usize) -> Self {
        assert!(pow2_cap.is_power_of_two() && pow2_cap >= 2);
        let slots = (0..pow2_cap).map(|_| AtomicU64::new(0)).collect();
        Self { slots, mask: pow2_cap - 1, head: AtomicUsize::new(0), tail: AtomicUsize::new(0) }
    }

    #[inline]
    fn len(&self) -> usize {
        self.head.load(Ordering::Acquire).wrapping_sub(self.tail.load(Ordering::Acquire))
    }

    #[inline]
    fn free(&self) -> usize {
        self.mask.saturating_sub(self.len())
    }

    /// Discards any buffered frames (used when rebuilding a stream at a different device rate).
    fn clear(&self) {
        let h = self.head.load(Ordering::Acquire);
        self.tail.store(h, Ordering::Release);
    }

    fn push_slice_checked(&self, left: &[f64], right: &[f64]) -> (usize, usize) {
        let mut h = self.head.load(Ordering::Relaxed);
        let t = self.tail.load(Ordering::Acquire);
        let free = self.mask - h.wrapping_sub(t);
        let n = left.len().min(right.len()).min(free);
        let mut nans = 0usize;
        for i in 0..n {
            let mut l32 = left[i] as f32;
            let mut r32 = right[i] as f32;
            if !l32.is_finite() {
                l32 = 0.0;
                nans += 1;
            }
            if !r32.is_finite() {
                r32 = 0.0;
                nans += 1;
            }
            let l = l32.to_bits() as u64;
            let r = r32.to_bits() as u64;
            self.slots[h & self.mask].store(l | (r << 32), Ordering::Relaxed);
            h = h.wrapping_add(1);
        }
        self.head.store(h, Ordering::Release);
        (n, nans)
    }

    #[cfg(test)]
    fn push_slice(&self, left: &[f64], right: &[f64]) -> usize {
        self.push_slice_checked(left, right).0
    }

    #[inline]
    fn pop(&self) -> Option<(f32, f32)> {
        let t = self.tail.load(Ordering::Relaxed);
        let h = self.head.load(Ordering::Acquire);
        if t == h {
            return None;
        }
        let packed = self.slots[t & self.mask].load(Ordering::Relaxed);
        self.tail.store(t.wrapping_add(1), Ordering::Release);
        let l = f32::from_bits(packed as u32);
        let r = f32::from_bits((packed >> 32) as u32);
        Some((l, r))
    }
}

/// Lock-free handle to a running [`PreviewTransport`] for cursor polling and pause/stop controls.
///
/// Cloning and reading this never blocks on device open, stream teardown, or producer thread join.
#[derive(Clone)]
pub struct TransportHandle {
    ring: Arc<SpscStereoRing>,
    cursor: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    loop_range: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    sample_rate: u32,
    error: Arc<Mutex<Option<String>>>,
    nan_samples: Arc<AtomicUsize>,
}

impl TransportHandle {
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub fn set_loop(&self, loop_range: bool) {
        self.loop_range.store(loop_range, Ordering::Relaxed);
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed) && !self.stopped.load(Ordering::Relaxed)
    }

    pub fn cursor_sample(&self) -> usize {
        self.cursor.load(Ordering::Relaxed)
    }

    pub fn is_playing(&self) -> bool {
        if self.stopped.load(Ordering::Relaxed) || self.paused.load(Ordering::Relaxed) {
            return false;
        }
        !(self.finished.load(Ordering::Relaxed) && self.ring.len() == 0)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn error(&self) -> Option<String> {
        self.error.relock().clone()
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.relock().take()
    }

    pub fn nan_samples(&self) -> usize {
        self.nan_samples.load(Ordering::Relaxed)
    }
}

/// Non-blocking live-streaming audio preview transport for GUI/interactive playback.
pub struct PreviewTransport {
    handle: TransportHandle,
    stream: Arc<Mutex<Option<cpal::Stream>>>,
    _producer: Option<JoinHandle<()>>,
}

// Safety: cpal::Stream is kept inside an Arc<Mutex<_>> touched only at init/recovery/drop;
// all cursor and control state is atomic.
unsafe impl Send for PreviewTransport {}

/// Real-time callback mixer applying ~5 ms click-free gain ramps on pause, stop, and underrun recovery.
struct CallbackMixer {
    cb_gain: f32,
    gain_step: f32,
    in_underrun: bool,
    cursor_frac: f64,
}

struct CallbackCtrl<'a> {
    paused: bool,
    stopped: bool,
    mix_frames_per_device_frame: f64,
    total_frames: usize,
    looping: bool,
    cursor: &'a AtomicUsize,
}

impl CallbackMixer {
    fn new(device_rate: u32) -> Self {
        Self {
            cb_gain: 1.0,
            gain_step: 1.0 / (0.005 * device_rate.max(1) as f32).max(1.0),
            in_underrun: false,
            cursor_frac: 0.0,
        }
    }

    fn render_frames(
        &mut self,
        ring: &SpscStereoRing,
        frames_needed: usize,
        ctrl: CallbackCtrl<'_>,
        mut write: impl FnMut(usize, f32, f32),
    ) {
        let want_silence = ctrl.stopped || ctrl.paused;
        let target = if want_silence { 0.0 } else { 1.0 };
        let mut advanced = 0usize;

        for f in 0..frames_needed {
            if want_silence && self.cb_gain <= 0.0 {
                write(f, 0.0, 0.0);
                continue;
            }
            if let Some((l, r)) = ring.pop() {
                if self.in_underrun {
                    self.cb_gain = 0.0;
                    self.in_underrun = false;
                }
                if self.cb_gain < target {
                    self.cb_gain = (self.cb_gain + self.gain_step).min(target);
                } else if self.cb_gain > target {
                    self.cb_gain = (self.cb_gain - self.gain_step).max(target);
                }
                write(f, l * self.cb_gain, r * self.cb_gain);
                advanced += 1;
            } else {
                self.in_underrun = true;
                self.cb_gain = 0.0;
                write(f, 0.0, 0.0);
            }
        }

        if advanced > 0 {
            let exact = advanced as f64 * ctrl.mix_frames_per_device_frame + self.cursor_frac;
            let step = exact.floor();
            self.cursor_frac = exact - step;
            let step = step as usize;
            let prev = ctrl.cursor.load(Ordering::Relaxed);
            let next = if ctrl.looping && ctrl.total_frames > 0 {
                (prev + step) % ctrl.total_frames
            } else {
                (prev + step).min(ctrl.total_frames)
            };
            ctrl.cursor.store(next, Ordering::Relaxed);
        }
    }
}

struct StreamShared {
    ring: Arc<SpscStereoRing>,
    cursor: Arc<AtomicUsize>,
    paused: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    loop_flag: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    stream_error: Arc<AtomicU8>,
    mix_frames_per_device_frame_bits: Arc<AtomicU64>,
    total_frames: usize,
}

impl PreviewTransport {
    /// Starts instantaneous live-streaming playback directly from `MixPlaybackEngine`.
    pub fn start_live(mut engine: MixPlaybackEngine, loop_range: bool) -> Result<Self, MixError> {
        let (device, config, format) = open_default_output()?;
        let sample_rate = engine.sample_rate();
        let mut device_rate = config.sample_rate;
        let total_frames = engine.total_samples();
        let block_size = engine.block_size();
        let mut feeder = RingFeeder::new(sample_rate, device_rate, block_size)?;
        let need = feeder.max_output_frames(block_size);
        let ring_cap =
            ((device_rate as f64 * 0.4).ceil() as usize).max(need.saturating_mul(4)).max(4096).next_power_of_two();
        let ring = Arc::new(SpscStereoRing::new(ring_cap));

        // Mix samples since the loop start (playback may begin partway into the loop).
        let cursor = Arc::new(AtomicUsize::new(engine.start_offset_samples()));
        let paused = Arc::new(AtomicBool::new(false));
        let stopped = Arc::new(AtomicBool::new(false));
        let loop_flag = Arc::new(AtomicBool::new(loop_range));
        let finished = Arc::new(AtomicBool::new(false));
        let error = Arc::new(Mutex::new(None));
        let stream_error = Arc::new(AtomicU8::new(STREAM_ERR_NONE));
        let nan_samples = Arc::new(AtomicUsize::new(0));
        let ratio_bits = Arc::new(AtomicU64::new((sample_rate as f64 / device_rate as f64).to_bits()));

        // Pre-fill 2 blocks (~23 ms) so audio starts instantaneously.
        for _ in 0..2 {
            if let Some((l, r, _)) = engine.next_block()? {
                let nans = feeder.push(&ring, l, r, &stopped)?;
                if nans > 0 {
                    nan_samples.fetch_add(nans, Ordering::Relaxed);
                }
            } else {
                finished.store(true, Ordering::Relaxed);
                break;
            }
        }

        let stream_shared = Arc::new(StreamShared {
            ring: Arc::clone(&ring),
            cursor: Arc::clone(&cursor),
            paused: Arc::clone(&paused),
            stopped: Arc::clone(&stopped),
            loop_flag: Arc::clone(&loop_flag),
            error: Arc::clone(&error),
            stream_error: Arc::clone(&stream_error),
            mix_frames_per_device_frame_bits: Arc::clone(&ratio_bits),
            total_frames,
        });

        let stream = build_output_stream(&device, &config, format, &stream_shared)?;
        stream.play().map_err(|e| MixError::DspProcess(format!("stream play failed: {e}")))?;
        let stream_slot = Arc::new(Mutex::new(Some(stream)));

        let handle = TransportHandle {
            ring: Arc::clone(&ring),
            cursor,
            paused,
            stopped: Arc::clone(&stopped),
            loop_range: Arc::clone(&loop_flag),
            finished: Arc::clone(&finished),
            sample_rate,
            error: Arc::clone(&error),
            nan_samples: Arc::clone(&nan_samples),
        };

        let stream_slot_prod = Arc::clone(&stream_slot);
        let producer = std::thread::Builder::new()
            .name("mix-live-audio".into())
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    let se = stream_error.swap(STREAM_ERR_NONE, Ordering::AcqRel);
                    if se == STREAM_ERR_REBUILD {
                        // Drop old stream before reopening the output device.
                        *stream_slot_prod.relock() = None;
                        match open_default_output() {
                            Ok((new_dev, new_cfg, new_fmt)) => {
                                if new_cfg.sample_rate != device_rate {
                                    match RingFeeder::new(sample_rate, new_cfg.sample_rate, block_size) {
                                        Ok(new_feeder) => {
                                            feeder = new_feeder;
                                            device_rate = new_cfg.sample_rate;
                                            ratio_bits.store(
                                                (sample_rate as f64 / device_rate as f64).to_bits(),
                                                Ordering::Relaxed,
                                            );
                                            ring.clear();
                                        }
                                        Err(e) => {
                                            *error.relock() = Some(e.to_string());
                                            finished.store(true, Ordering::Relaxed);
                                            break;
                                        }
                                    }
                                }
                                match build_output_stream(&new_dev, &new_cfg, new_fmt, &stream_shared).and_then(|s| {
                                    s.play().map_err(|e| MixError::DspProcess(format!("stream play failed: {e}")))?;
                                    Ok(s)
                                }) {
                                    Ok(new_stream) => {
                                        *stream_slot_prod.relock() = Some(new_stream);
                                    }
                                    Err(e) => {
                                        *error.relock() = Some(e.to_string());
                                        finished.store(true, Ordering::Relaxed);
                                        break;
                                    }
                                }
                            }
                            Err(e) => {
                                *error.relock() = Some(e.to_string());
                                finished.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                    } else if se == STREAM_ERR_FATAL {
                        finished.store(true, Ordering::Relaxed);
                        break;
                    }

                    let need = feeder.max_output_frames(block_size);
                    if ring.free() < need {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }

                    match engine.next_block() {
                        Ok(Some((l, r, _))) => match feeder.push(&ring, l, r, &stopped) {
                            Ok(nans) => {
                                if nans > 0 {
                                    nan_samples.fetch_add(nans, Ordering::Relaxed);
                                }
                            }
                            Err(e) => {
                                *error.relock() = Some(e.to_string());
                                finished.store(true, Ordering::Relaxed);
                                break;
                            }
                        },
                        Ok(None) => {
                            if loop_flag.load(Ordering::Relaxed) {
                                engine.reset_to_start();
                            } else {
                                if let Ok(nans) = feeder.flush(&ring, &stopped) {
                                    nan_samples.fetch_add(nans, Ordering::Relaxed);
                                }
                                finished.store(true, Ordering::Relaxed);
                                break;
                            }
                        }
                        Err(e) => {
                            *error.relock() = Some(e.to_string());
                            finished.store(true, Ordering::Relaxed);
                            break;
                        }
                    }
                }
            })
            .map_err(|e| MixError::DspInit(format!("failed to spawn audio producer: {e}")))?;

        Ok(Self { handle, stream: stream_slot, _producer: Some(producer) })
    }

    pub fn handle(&self) -> TransportHandle {
        self.handle.clone()
    }

    pub fn set_paused(&self, paused: bool) {
        self.handle.set_paused(paused);
    }

    pub fn set_loop(&self, loop_range: bool) {
        self.handle.set_loop(loop_range);
    }

    pub fn stop(&self) {
        self.handle.stop();
    }

    pub fn is_paused(&self) -> bool {
        self.handle.is_paused()
    }

    pub fn cursor_sample(&self) -> usize {
        self.handle.cursor_sample()
    }

    pub fn is_playing(&self) -> bool {
        self.handle.is_playing()
    }

    pub fn sample_rate(&self) -> u32 {
        self.handle.sample_rate()
    }

    pub fn error(&self) -> Option<String> {
        self.handle.error()
    }
}

impl Drop for PreviewTransport {
    fn drop(&mut self) {
        self.handle.stop();
        if let Some(handle) = self._producer.take() {
            let _ = handle.join();
        }
        *self.stream.relock() = None;
    }
}

fn build_output_stream(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    format: SampleFormat,
    shared: &Arc<StreamShared>,
) -> Result<cpal::Stream, MixError> {
    let channels = config.channels as usize;
    let device_rate = config.sample_rate;
    let mut mixer = CallbackMixer::new(device_rate);

    let err_shared = Arc::clone(&shared.error);
    let flag_shared = Arc::clone(&shared.stream_error);
    let err_cb = move |err: cpal::Error| match err.kind() {
        cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceNotAvailable => {
            flag_shared.store(STREAM_ERR_REBUILD, Ordering::Release);
        }
        _ => {
            *err_shared.relock() = Some(format!("audio output error: {err}"));
            flag_shared.store(STREAM_ERR_FATAL, Ordering::Release);
        }
    };

    let cb_shared = Arc::clone(shared);
    match format {
        SampleFormat::F32 => device.build_output_stream(
            *config,
            move |data: &mut [f32], _| {
                let frames_needed = data.len() / channels.max(1);
                let ctrl = CallbackCtrl {
                    paused: cb_shared.paused.load(Ordering::Relaxed),
                    stopped: cb_shared.stopped.load(Ordering::Relaxed),
                    mix_frames_per_device_frame: f64::from_bits(
                        cb_shared.mix_frames_per_device_frame_bits.load(Ordering::Relaxed),
                    ),
                    total_frames: cb_shared.total_frames,
                    looping: cb_shared.loop_flag.load(Ordering::Relaxed),
                    cursor: &cb_shared.cursor,
                };
                mixer.render_frames(&cb_shared.ring, frames_needed, ctrl, |f, l, r| {
                    write_frame_f32(data, f, channels, l, r);
                });
            },
            err_cb,
            None,
        ),
        SampleFormat::I16 => device.build_output_stream(
            *config,
            move |data: &mut [i16], _| {
                let frames_needed = data.len() / channels.max(1);
                let ctrl = CallbackCtrl {
                    paused: cb_shared.paused.load(Ordering::Relaxed),
                    stopped: cb_shared.stopped.load(Ordering::Relaxed),
                    mix_frames_per_device_frame: f64::from_bits(
                        cb_shared.mix_frames_per_device_frame_bits.load(Ordering::Relaxed),
                    ),
                    total_frames: cb_shared.total_frames,
                    looping: cb_shared.loop_flag.load(Ordering::Relaxed),
                    cursor: &cb_shared.cursor,
                };
                mixer.render_frames(&cb_shared.ring, frames_needed, ctrl, |f, l, r| {
                    write_frame_i16(data, f, channels, l, r);
                });
            },
            err_cb,
            None,
        ),
        other => {
            return Err(MixError::DspInit(format!("unsupported audio output sample format: {other:?}")));
        }
    }
    .map_err(|e| MixError::DspInit(format!("build_output_stream failed: {e}")))
}

/// Opens the default output device at the rate it is already running at, selecting `F32` when
/// supported and falling back to `I16` (for devices such as ALSA `hw:` that only accept integers).
fn open_default_output() -> Result<(cpal::Device, cpal::StreamConfig, SampleFormat), MixError> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| MixError::DspInit("no default audio output device available".into()))?;
    let default = device.default_output_config().map_err(|e| MixError::DspInit(format!("output config error: {e}")))?;
    let default_fmt = default.sample_format();
    let config: cpal::StreamConfig = default.into();
    let mut format = match default_fmt {
        SampleFormat::F32 | SampleFormat::I16 => default_fmt,
        _ => SampleFormat::F32,
    };
    if !matches!(default_fmt, SampleFormat::F32)
        && let Ok(configs) = device.supported_output_configs()
    {
        let mut supports_f32 = false;
        let mut supports_i16 = false;
        for c in configs {
            if c.channels() == config.channels
                && c.min_sample_rate() <= config.sample_rate
                && config.sample_rate <= c.max_sample_rate()
            {
                match c.sample_format() {
                    SampleFormat::F32 => supports_f32 = true,
                    SampleFormat::I16 => supports_i16 = true,
                    _ => {}
                }
            }
        }
        if supports_f32 {
            format = SampleFormat::F32;
        } else if supports_i16 {
            format = SampleFormat::I16;
        }
    }
    Ok((device, config, format))
}

/// Pushes engine blocks into the device-rate playback ring, resampling when the rates differ.
struct RingFeeder {
    resampler: Option<StreamResampler>,
    scratch_l: Vec<f64>,
    scratch_r: Vec<f64>,
}

impl RingFeeder {
    fn new(mix_rate: u32, device_rate: u32, block_size: usize) -> Result<Self, MixError> {
        let resampler =
            if mix_rate == device_rate { None } else { Some(StreamResampler::new(mix_rate, device_rate, block_size)?) };
        Ok(Self { resampler, scratch_l: Vec::new(), scratch_r: Vec::new() })
    }

    fn max_output_frames(&self, block_size: usize) -> usize {
        self.resampler.as_ref().map_or(block_size, StreamResampler::max_output_frames)
    }

    fn push(
        &mut self,
        ring: &SpscStereoRing,
        left: &[f64],
        right: &[f64],
        stopped: &AtomicBool,
    ) -> Result<usize, MixError> {
        let mut total_nans = 0usize;
        let (left, right) = match &mut self.resampler {
            Some(rs) => {
                let n = left.len().min(right.len());
                self.scratch_l.clear();
                self.scratch_r.clear();
                for (&l, &r) in left[..n].iter().zip(right[..n].iter()) {
                    let lc = if l.is_finite() {
                        l
                    } else {
                        total_nans += 1;
                        0.0
                    };
                    let rc = if r.is_finite() {
                        r
                    } else {
                        total_nans += 1;
                        0.0
                    };
                    self.scratch_l.push(lc);
                    self.scratch_r.push(rc);
                }
                rs.process(&self.scratch_l, &self.scratch_r)?
            }
            None => (left, right),
        };
        Ok(total_nans + push_all(ring, left, right, stopped))
    }

    /// Pushes what the resampler still holds: only when the stream really ends (a loop
    /// carries it into the next pass instead).
    fn flush(&mut self, ring: &SpscStereoRing, stopped: &AtomicBool) -> Result<usize, MixError> {
        match &mut self.resampler {
            Some(rs) => {
                let (left, right) = rs.flush()?;
                Ok(push_all(ring, left, right, stopped))
            }
            None => Ok(0),
        }
    }
}

/// Pushes every frame into `ring`, waiting for room, unless playback stops. Returns the count of
/// non-finite samples replaced by silence.
fn push_all(ring: &SpscStereoRing, left: &[f64], right: &[f64], stopped: &AtomicBool) -> usize {
    let mut total_nans = 0usize;
    {
        let mut offset = 0usize;
        while offset < left.len() && !stopped.load(Ordering::Relaxed) {
            let (pushed, nans) = ring.push_slice_checked(&left[offset..], &right[offset..]);
            offset += pushed;
            total_nans += nans;
            if offset < left.len() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
    total_nans
}

#[inline]
fn write_frame_f32(data: &mut [f32], frame: usize, channels: usize, l: f32, r: f32) {
    if channels == 1 {
        data[frame] = 0.5 * (l + r);
    } else if channels >= 2 {
        data[frame * channels] = l;
        data[frame * channels + 1] = r;
        for c in 2..channels {
            data[frame * channels + c] = 0.0;
        }
    }
}

#[inline]
fn write_frame_i16(data: &mut [i16], frame: usize, channels: usize, l: f32, r: f32) {
    let to_i16 = |v: f32| -> i16 { (v.clamp(-1.0, 1.0) * 32767.0).round() as i16 };
    if channels == 1 {
        data[frame] = to_i16(0.5 * (l + r));
    } else if channels >= 2 {
        data[frame * channels] = to_i16(l);
        data[frame * channels + 1] = to_i16(r);
        for c in 2..channels {
            data[frame * channels + c] = 0;
        }
    }
}

/// Streams `RenderedAudio` directly to the OS default audio output device via `cpal`.
pub fn play_audio_blocking(audio: &RenderedAudio) -> Result<(), MixError> {
    let (device, config, _) = open_default_output()?;
    let channels = config.channels as usize;
    let (left, right) = resample_stereo(audio.sample_rate, config.sample_rate, &audio.left, &audio.right)?;
    let total_frames = left.len();
    let cursor = Arc::new(AtomicUsize::new(0));
    let cursor_cb = Arc::clone(&cursor);

    let left = Arc::new(left);
    let right = Arc::new(right);

    let stream = device
        .build_output_stream(
            config,
            move |data: &mut [f32], _| {
                let pos = cursor_cb.load(Ordering::Relaxed);
                let frames_needed = data.len() / channels.max(1);
                for f in 0..frames_needed {
                    let idx = pos + f;
                    let (l, r) = if idx < total_frames { (left[idx] as f32, right[idx] as f32) } else { (0.0, 0.0) };
                    write_frame_f32(data, f, channels, l, r);
                }
                cursor_cb.store((pos + frames_needed).min(total_frames), Ordering::Relaxed);
            },
            |err| eprintln!("cpal stream error: {err}"),
            None,
        )
        .map_err(|e| MixError::DspInit(format!("build_output_stream failed: {e}")))?;

    stream.play().map_err(|e| MixError::DspProcess(format!("stream play failed: {e}")))?;

    while cursor.load(Ordering::Relaxed) < total_frames {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(100));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spsc_ring_handles_wraparound_and_backpressure() {
        let ring = SpscStereoRing::new(8); // holds 7 items
        assert_eq!(ring.pop(), None);

        let l = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        let r = [-1.0, -2.0, -3.0, -4.0, -5.0, -6.0, -7.0, -8.0];
        assert_eq!(ring.push_slice(&l, &r), 7);
        assert_eq!(ring.len(), 7);
        for i in 0..5 {
            assert_eq!(ring.pop(), Some((l[i] as f32, r[i] as f32)));
        }

        // Push across index wraparound
        assert_eq!(ring.push_slice(&[9.0, 10.0, 11.0], &[-9.0, -10.0, -11.0]), 3);
        let mut out = Vec::new();
        while let Some(v) = ring.pop() {
            out.push(v);
        }
        assert_eq!(out, vec![(6.0, -6.0), (7.0, -7.0), (9.0, -9.0), (10.0, -10.0), (11.0, -11.0)]);
    }

    #[test]
    fn ring_feeder_drops_zero_frames_at_high_device_rates_and_sanitizes_nans() {
        for (mix_sr, dev_sr) in [(44_100, 96_000), (48_000, 192_000)] {
            let mut feeder = RingFeeder::new(mix_sr, dev_sr, 512).unwrap();
            let need = feeder.max_output_frames(512);
            assert!(need > 1024, "expected >1024 frames for {mix_sr}->{dev_sr}, got {need}");
            let ring = SpscStereoRing::new((need * 4).next_power_of_two());
            let mut l = vec![0.5_f64; 512];
            let mut r = vec![-0.5_f64; 512];
            l[10] = f64::NAN;
            r[20] = f64::INFINITY;
            let stopped = AtomicBool::new(false);
            let nans0 = feeder.push(&ring, &l, &r, &stopped).unwrap();
            assert_eq!(nans0, 2);
            // Push a second clean block so the SincFixedIn resampler pipeline reaches steady output (>1024 frames/block).
            let clean_l = vec![0.5_f64; 512];
            let clean_r = vec![-0.5_f64; 512];
            let nans1 = feeder.push(&ring, &clean_l, &clean_r, &stopped).unwrap();
            assert_eq!(nans1, 0);
            let mut popped = 0;
            while let Some((pl, pr)) = ring.pop() {
                assert!(pl.is_finite() && pr.is_finite());
                popped += 1;
            }
            assert!(popped > 2000, "all resampled frames must fit without truncation: {popped}");
        }
    }

    #[test]
    fn callback_ramps_pause_stop_and_underrun_without_skipping_samples() {
        let ring = SpscStereoRing::new(4096);
        let samples = vec![1.0_f64; 1000];
        ring.push_slice(&samples, &samples);
        let cursor = AtomicUsize::new(0);
        let mut mixer = CallbackMixer::new(48_000);

        // Pause triggers a smooth ramp down to 0, then stops consuming from the ring.
        let mut out = Vec::new();
        mixer.render_frames(
            &ring,
            512,
            CallbackCtrl {
                paused: true,
                stopped: false,
                mix_frames_per_device_frame: 1.0,
                total_frames: 2000,
                looping: false,
                cursor: &cursor,
            },
            |_, l, _| out.push(l),
        );
        assert!(out[0] < 1.0 && out[0] > 0.9, "ramps down instead of jumping to 0: {}", out[0]);
        assert_eq!(*out.last().unwrap(), 0.0);
        let remaining_while_paused = ring.len();
        mixer.render_frames(
            &ring,
            256,
            CallbackCtrl {
                paused: true,
                stopped: false,
                mix_frames_per_device_frame: 1.0,
                total_frames: 2000,
                looping: false,
                cursor: &cursor,
            },
            |_, _, _| {},
        );
        assert_eq!(ring.len(), remaining_while_paused, "paused callback must not drain ring once muted");

        // Drain the rest to simulate an underrun, then push new samples and verify smooth fade-in.
        while ring.pop().is_some() {}
        mixer.render_frames(
            &ring,
            64,
            CallbackCtrl {
                paused: false,
                stopped: false,
                mix_frames_per_device_frame: 1.0,
                total_frames: 2000,
                looping: false,
                cursor: &cursor,
            },
            |_, _, _| {},
        );
        assert!(mixer.in_underrun);
        ring.push_slice(&[1.0; 256], &[1.0; 256]);
        let mut recovered = Vec::new();
        mixer.render_frames(
            &ring,
            64,
            CallbackCtrl {
                paused: false,
                stopped: false,
                mix_frames_per_device_frame: 1.0,
                total_frames: 2000,
                looping: false,
                cursor: &cursor,
            },
            |_, l, _| recovered.push(l),
        );
        assert!(recovered[0] < 0.05 && recovered[63] > recovered[0], "underrun recovery fades back in");
    }

    #[test]
    fn is_playing_becomes_false_once_finished_and_ring_drains() {
        let ring = Arc::new(SpscStereoRing::new(64));
        ring.push_slice(&[0.5; 4], &[0.5; 4]);
        let handle = TransportHandle {
            ring: Arc::clone(&ring),
            cursor: Arc::new(AtomicUsize::new(0)),
            paused: Arc::new(AtomicBool::new(false)),
            stopped: Arc::new(AtomicBool::new(false)),
            loop_range: Arc::new(AtomicBool::new(false)),
            finished: Arc::new(AtomicBool::new(true)),
            sample_rate: 48_000,
            error: Arc::new(Mutex::new(Some("decode boom".into()))),
            nan_samples: Arc::new(AtomicUsize::new(0)),
        };
        assert!(handle.is_playing(), "still drains buffered audio");
        while ring.pop().is_some() {}
        assert!(!handle.is_playing(), "stops once finished and ring is empty");
        assert_eq!(handle.take_error().as_deref(), Some("decode boom"));
        assert_eq!(handle.take_error(), None);
    }
}
