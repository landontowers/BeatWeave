use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mix_analysis::{DecodedFlacF32, decode_flac_stereo_f32_cancellable, fingerprint_file};
use mix_dsp::{
    AudioGraph, OnePoleSmoother, RubberBandStretcher, VinylResampler, db_to_lin, resample_stereo_f32_cancellable,
};
use mix_stems::StemCache;
use mix_types::{
    CompiledMix, EqBand, FilterMode, FilterParam, MixError, ParamTarget, PitchMode, PlacementId, StemKind, SyncMode,
    TempoMap, TrackAsset, TrackPlacement,
};

use crate::prefetch::{Prefetcher, WantedTrack};

/// Decoded stereo audio buffer kept resident at the mix sample rate (`f32` saves 50% RAM).
pub type DecodedAudio = DecodedFlacF32;
/// Aligned decoded stereo buffers for a track's 4 separated stems (`Vocals`, `Drums`, `Bass`, `Other`).
pub type DecodedTrackStems = [Arc<DecodedAudio>; 4];
pub type RenderedBlock<'a> = (&'a [f64], &'a [f64], usize);
type LiveStemsHandle = Arc<std::sync::RwLock<(u64, HashMap<String, DecodedTrackStems>)>>;
type SharedDecodedCache = Arc<std::sync::Mutex<HashMap<String, Arc<DecodedAudio>>>>;
/// Told `(song path, error)` when a song's cached stems can't be read, so the library can mark
/// them failed. The song then plays its full mix. Called off the audio threads.
pub type StemFailureHook = Arc<dyn Fn(&std::path::Path, &str) + Send + Sync>;

fn empty_decoded(sample_rate: u32) -> Arc<DecodedAudio> {
    Arc::new(DecodedAudio {
        info: mix_analysis::FlacInfo { sample_rate, channels: 2, bits_per_sample: 24, total_samples: Some(0) },
        left: Vec::new(),
        right: Vec::new(),
    })
}

fn equal_power_crossfade(dst_l: &mut [f64], dst_r: &mut [f64], old_l: &[f64], old_r: &[f64]) {
    let n = dst_l.len().min(dst_r.len()).min(old_l.len()).min(old_r.len());
    if n == 0 {
        return;
    }
    let denom = n.max(1) as f64;
    for i in 0..n {
        let phase = ((i + 1) as f64 / denom) * std::f64::consts::FRAC_PI_2;
        let fade_out = phase.cos();
        let fade_in = phase.sin();
        dst_l[i] = old_l[i] * fade_out + dst_l[i] * fade_in;
        dst_r[i] = old_r[i] * fade_out + dst_r[i] * fade_in;
    }
}

#[derive(Debug, Clone)]
pub struct RenderOptions {
    pub block_size: usize,
    pub click_track: bool,
    pub solo_deck: Option<String>,
    pub muted_decks: Vec<String>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self { block_size: 512, click_track: false, solo_deck: None, muted_decks: Vec::new() }
    }
}

#[derive(Debug, Clone)]
pub struct RenderedAudio {
    pub sample_rate: u32,
    pub left: Vec<f64>,
    pub right: Vec<f64>,
}

enum DeckStretcher {
    Passthrough,
    KeyLock(RubberBandStretcher),
    Vinyl(VinylResampler),
}

fn can_use_passthrough(mix: &CompiledMix, placement: &TrackPlacement, native_bpm: f64) -> bool {
    if placement.pitch_mode != PitchMode::KeyLock {
        return false;
    }
    if placement.sync_mode == SyncMode::Beatmatched {
        let end = placement.set_start_beat + placement.duration_beats;
        if !mix.tempo_map.is_constant_at(placement.set_start_beat, end, native_bpm, 1e-6) {
            return false;
        }
    }
    !mix.automations.iter().any(|a| {
        matches!(
            &a.target,
            ParamTarget::DeckInsertFx { deck, fx_id, .. } if deck == &placement.deck && fx_id == "pitch"
        )
    })
}

struct PreparedPlacement {
    idx: usize,
    id: u64,
    start_sample: u64,
    end_sample: u64,
    allow_passthrough: bool,
    asset: Option<Arc<TrackAsset>>,
}

fn prepare_placements(mix: &CompiledMix) -> Vec<PreparedPlacement> {
    let sr = mix.sample_rate;
    let mut out: Vec<PreparedPlacement> = mix
        .placements
        .iter()
        .enumerate()
        .map(|(idx, p)| {
            let start_sample = mix.tempo_map.beat_to_sample(p.set_start_beat, sr).round() as u64;
            let end_sample = mix.tempo_map.beat_to_sample(p.set_start_beat + p.duration_beats, sr).round() as u64;
            let asset = mix.tracks.get(&p.track_id).cloned().map(Arc::new);
            let allow_passthrough = asset.as_ref().is_some_and(|a| can_use_passthrough(mix, p, a.beatgrid.bpm));
            PreparedPlacement { idx, id: p.id, start_sample, end_sample, allow_passthrough, asset }
        })
        .collect();
    out.sort_by_key(|pp| (pp.start_sample, pp.id));
    out
}

struct ActivePlacement {
    track_id: String,
    source: Arc<DecodedAudio>,
    stems: Option<DecodedTrackStems>,
    stem_cur: [f64; 4],
    src_cursor: i64,
    stretcher: DeckStretcher,
    lufs_gain: f64,
    lufs_gain_smoother: OnePoleSmoother,
    pending_load: bool,
    fade_in_next: bool,
    last_ratio: f64,
    last_pitch_scale: f64,
    last_stem_gains: [f64; 4],
    block_size: usize,
    scratch_l: Vec<f64>,
    scratch_r: Vec<f64>,
    pending_l: Vec<f64>,
    pending_r: Vec<f64>,
    pending_pos: usize,
}

impl ActivePlacement {
    #[allow(clippy::too_many_arguments)]
    fn new(
        placement: &TrackPlacement,
        source: Arc<DecodedAudio>,
        stems: Option<DecodedTrackStems>,
        target_lufs: f64,
        track_lufs: f64,
        block_size: usize,
        initial_ratio: f64,
        allow_passthrough: bool,
        pending_load: bool,
    ) -> Result<Self, MixError> {
        let sr = source.info.sample_rate;
        let stretcher = match placement.pitch_mode {
            PitchMode::KeyLock if allow_passthrough => DeckStretcher::Passthrough,
            PitchMode::KeyLock => DeckStretcher::KeyLock(RubberBandStretcher::new(sr, initial_ratio)?),
            PitchMode::VinylWarp => DeckStretcher::Vinyl(VinylResampler::new(initial_ratio, block_size)?),
        };
        let gain_db = (target_lufs - track_lufs) + placement.gain_trim_db;
        let lin = db_to_lin(gain_db);
        Ok(Self {
            track_id: placement.track_id.clone(),
            source,
            stems,
            stem_cur: [1.0; 4],
            src_cursor: 0,
            stretcher,
            lufs_gain: lin,
            lufs_gain_smoother: OnePoleSmoother::new(lin, 8.0, sr),
            pending_load,
            fade_in_next: false,
            last_ratio: initial_ratio,
            last_pitch_scale: 1.0,
            last_stem_gains: [1.0; 4],
            block_size,
            scratch_l: vec![0.0_f64; block_size.max(2048)],
            scratch_r: vec![0.0_f64; block_size.max(2048)],
            pending_l: Vec::with_capacity(block_size * 2),
            pending_r: Vec::with_capacity(block_size * 2),
            pending_pos: 0,
        })
    }

    /// Seeks to `source_beat` and pre-primes / compensates internal stretcher group delay so the
    /// very next sample yielded by `pull_block` aligns with `source_beat` to < 1 ms.
    fn seek_to_source_beat(
        &mut self,
        source_beat: f64,
        native_bpm: f64,
        first_downbeat_sec: f64,
        ratio: f64,
        pitch_scale: f64,
    ) -> Result<(), MixError> {
        let sec = first_downbeat_sec + (source_beat * 60.0 / native_bpm.max(1.0));
        let target_sample = (sec * self.source.info.sample_rate as f64).round().max(0.0) as i64;
        self.pending_l.clear();
        self.pending_r.clear();
        self.pending_pos = 0;

        match &mut self.stretcher {
            DeckStretcher::Passthrough => {
                self.src_cursor = target_sample;
            }
            DeckStretcher::KeyLock(rb) => {
                rb.reset();
                rb.set_time_ratio(ratio);
                rb.set_pitch_scale(pitch_scale);
                let start_pad = rb.preferred_start_pad() as i64;
                let mut to_discard = rb.start_delay();
                // Pre-roll from `start_pad` samples before `target_sample` (zero-padded if < 0)
                // so the initial analysis window is centered cleanly at `target_sample`.
                self.src_cursor = target_sample - start_pad;

                while to_discard > 0 {
                    let req = rb.samples_required().clamp(64, 512);
                    if self.scratch_l.len() < req {
                        self.scratch_l.resize(req, 0.0);
                        self.scratch_r.resize(req, 0.0);
                    }
                    read_source_slice_signed(
                        &self.source,
                        &mut self.src_cursor,
                        &mut self.scratch_l[..req],
                        &mut self.scratch_r[..req],
                    );
                    rb.process(&self.scratch_l[..req], &self.scratch_r[..req], false);

                    while rb.available() > 0 {
                        let avail = rb.available();
                        if to_discard > 0 {
                            let discard_now = avail.min(to_discard).min(self.scratch_l.len());
                            let got =
                                rb.retrieve(&mut self.scratch_l[..discard_now], &mut self.scratch_r[..discard_now]);
                            if got == 0 {
                                break;
                            }
                            to_discard -= got;
                        } else {
                            let old_len = self.pending_l.len();
                            self.pending_l.resize(old_len + avail, 0.0);
                            self.pending_r.resize(old_len + avail, 0.0);
                            let got = rb.retrieve(&mut self.pending_l[old_len..], &mut self.pending_r[old_len..]);
                            self.pending_l.truncate(old_len + got);
                            self.pending_r.truncate(old_len + got);
                            if got == 0 {
                                break;
                            }
                        }
                    }
                }
            }
            DeckStretcher::Vinyl(resampler) => {
                resampler.reset();
                resampler.set_resample_ratio(ratio)?;
                let mut to_discard = resampler.output_delay();
                self.src_cursor = target_sample;

                while to_discard > 0 {
                    let need = resampler.input_frames_next();
                    if self.scratch_l.len() < need {
                        self.scratch_l.resize(need, 0.0);
                        self.scratch_r.resize(need, 0.0);
                    }
                    read_source_slice_signed(
                        &self.source,
                        &mut self.src_cursor,
                        &mut self.scratch_l[..need],
                        &mut self.scratch_r[..need],
                    );
                    let mut tmp_l = vec![0.0_f64; self.block_size];
                    let mut tmp_r = vec![0.0_f64; self.block_size];
                    resampler.process_block(
                        &self.scratch_l[..need],
                        &self.scratch_r[..need],
                        &mut tmp_l,
                        &mut tmp_r,
                    )?;
                    let skip = to_discard.min(self.block_size);
                    to_discard -= skip;
                    if skip < self.block_size {
                        self.pending_l.extend_from_slice(&tmp_l[skip..]);
                        self.pending_r.extend_from_slice(&tmp_r[skip..]);
                    }
                }
            }
        }
        Ok(())
    }

    fn drain_pending_slices(
        pending_l: &mut Vec<f64>,
        pending_r: &mut Vec<f64>,
        pending_pos: &mut usize,
        out_l: &mut [f64],
        out_r: &mut [f64],
        produced: &mut usize,
    ) {
        let avail = pending_l.len().saturating_sub(*pending_pos);
        if avail == 0 {
            return;
        }
        let want = out_l.len() - *produced;
        let take = avail.min(want);
        out_l[*produced..*produced + take].copy_from_slice(&pending_l[*pending_pos..*pending_pos + take]);
        out_r[*produced..*produced + take].copy_from_slice(&pending_r[*pending_pos..*pending_pos + take]);
        *pending_pos += take;
        *produced += take;
        if *pending_pos >= pending_l.len() {
            pending_l.clear();
            pending_r.clear();
            *pending_pos = 0;
        }
    }

    fn pull_block(
        &mut self,
        ratio: f64,
        pitch_scale: f64,
        stem_gains: [f64; 4],
        out_l: &mut [f64],
        out_r: &mut [f64],
    ) -> Result<(), MixError> {
        let frames = out_l.len().min(out_r.len());
        self.last_ratio = ratio;
        self.last_pitch_scale = pitch_scale;
        self.last_stem_gains = stem_gains;
        if self.pending_load {
            out_l[..frames].fill(0.0);
            out_r[..frames].fill(0.0);
            return Ok(());
        }
        let mut produced = 0usize;
        Self::drain_pending_slices(
            &mut self.pending_l,
            &mut self.pending_r,
            &mut self.pending_pos,
            out_l,
            out_r,
            &mut produced,
        );

        if matches!(self.stretcher, DeckStretcher::Passthrough)
            && ((ratio - 1.0).abs() > 1e-6 || (pitch_scale - 1.0).abs() > 1e-6)
        {
            let mut rb = RubberBandStretcher::new(self.source.info.sample_rate, ratio)?;
            rb.set_pitch_scale(pitch_scale);
            self.stretcher = DeckStretcher::KeyLock(rb);
        }

        match &mut self.stretcher {
            DeckStretcher::Passthrough => {
                read_source_with_stems_signed(
                    &self.source,
                    self.stems.as_ref(),
                    &mut self.stem_cur,
                    stem_gains,
                    &mut self.src_cursor,
                    &mut out_l[produced..frames],
                    &mut out_r[produced..frames],
                );
            }
            DeckStretcher::KeyLock(rb) => {
                rb.set_time_ratio(ratio);
                rb.set_pitch_scale(pitch_scale);

                while produced < frames {
                    let avail = rb.available();
                    if avail > 0 {
                        let want = avail.min(frames - produced);
                        let got =
                            rb.retrieve(&mut out_l[produced..produced + want], &mut out_r[produced..produced + want]);
                        produced += got;
                        if produced >= frames {
                            break;
                        }
                    }

                    let req = rb.samples_required().clamp(64, 512);
                    if self.scratch_l.len() < req {
                        self.scratch_l.resize(req, 0.0);
                        self.scratch_r.resize(req, 0.0);
                    }
                    read_source_with_stems_signed(
                        &self.source,
                        self.stems.as_ref(),
                        &mut self.stem_cur,
                        stem_gains,
                        &mut self.src_cursor,
                        &mut self.scratch_l[..req],
                        &mut self.scratch_r[..req],
                    );
                    rb.process(&self.scratch_l[..req], &self.scratch_r[..req], false);
                }
            }
            DeckStretcher::Vinyl(resampler) => {
                resampler.set_resample_ratio(ratio)?;
                while produced < frames {
                    let need = resampler.input_frames_next();
                    if self.scratch_l.len() < need {
                        self.scratch_l.resize(need, 0.0);
                        self.scratch_r.resize(need, 0.0);
                    }
                    read_source_with_stems_signed(
                        &self.source,
                        self.stems.as_ref(),
                        &mut self.stem_cur,
                        stem_gains,
                        &mut self.src_cursor,
                        &mut self.scratch_l[..need],
                        &mut self.scratch_r[..need],
                    );
                    if frames - produced >= self.block_size {
                        resampler.process_block(
                            &self.scratch_l[..need],
                            &self.scratch_r[..need],
                            &mut out_l[produced..produced + self.block_size],
                            &mut out_r[produced..produced + self.block_size],
                        )?;
                        produced += self.block_size;
                    } else {
                        self.pending_l.resize(self.block_size, 0.0);
                        self.pending_r.resize(self.block_size, 0.0);
                        self.pending_pos = 0;
                        resampler.process_block(
                            &self.scratch_l[..need],
                            &self.scratch_r[..need],
                            &mut self.pending_l,
                            &mut self.pending_r,
                        )?;
                        Self::drain_pending_slices(
                            &mut self.pending_l,
                            &mut self.pending_r,
                            &mut self.pending_pos,
                            out_l,
                            out_r,
                            &mut produced,
                        );
                    }
                }
            }
        }

        self.lufs_gain_smoother.set_target(self.lufs_gain);
        let fade_len = if self.fade_in_next {
            self.fade_in_next = false;
            frames.min(220)
        } else {
            0
        };
        for (i, (l, r)) in out_l[..frames].iter_mut().zip(out_r[..frames].iter_mut()).enumerate() {
            let g = self.lufs_gain_smoother.next();
            let fade = if i < fade_len {
                let phase = ((i + 1) as f64 / fade_len as f64) * std::f64::consts::FRAC_PI_2;
                phase.sin()
            } else {
                1.0
            };
            *l *= g * fade;
            *r *= g * fade;
        }
        Ok(())
    }
}

fn read_source_slice_signed(src: &DecodedAudio, cursor: &mut i64, out_l: &mut [f64], out_r: &mut [f64]) {
    let start = *cursor;
    let total = src.left.len() as i64;
    for i in 0..out_l.len() {
        let idx = start + i as i64;
        if idx >= 0 && idx < total {
            out_l[i] = f64::from(src.left[idx as usize]);
            out_r[i] = f64::from(src.right[idx as usize]);
        } else {
            out_l[i] = 0.0;
            out_r[i] = 0.0;
        }
    }
    *cursor += out_l.len() as i64;
}

fn read_source_with_stems_signed(
    src: &DecodedAudio,
    stems: Option<&DecodedTrackStems>,
    stem_cur: &mut [f64; 4],
    stem_target: [f64; 4],
    cursor: &mut i64,
    out_l: &mut [f64],
    out_r: &mut [f64],
) {
    let Some(stems) = stems else {
        *stem_cur = [1.0; 4];
        read_source_slice_signed(src, cursor, out_l, out_r);
        return;
    };

    let all_unity =
        stem_cur.iter().all(|&g| (g - 1.0).abs() < 1e-4) && stem_target.iter().all(|&g| (g - 1.0).abs() < 1e-4);
    if all_unity {
        *stem_cur = [1.0; 4];
        read_source_slice_signed(src, cursor, out_l, out_r);
        return;
    }

    let sr = src.info.sample_rate.max(1) as f64;
    // ~8ms one-pole smoother so toggling stem mute/solo mid-playback has zero clicks.
    let alpha = 1.0 - (-1.0 / (0.008 * sr)).exp();
    let start = *cursor;
    let total = src.left.len() as i64;

    for i in 0..out_l.len() {
        for k in 0..4 {
            stem_cur[k] += alpha * (stem_target[k] - stem_cur[k]);
        }
        let idx = start + i as i64;
        if idx >= 0 && idx < total {
            let ui = idx as usize;
            let orig_l = f64::from(src.left[ui]);
            let orig_r = f64::from(src.right[ui]);

            let vl = f64::from(stems[0].left.get(ui).copied().unwrap_or(0.0));
            let vr = f64::from(stems[0].right.get(ui).copied().unwrap_or(0.0));
            let dl = f64::from(stems[1].left.get(ui).copied().unwrap_or(0.0));
            let dr = f64::from(stems[1].right.get(ui).copied().unwrap_or(0.0));
            let bl = f64::from(stems[2].left.get(ui).copied().unwrap_or(0.0));
            let br = f64::from(stems[2].right.get(ui).copied().unwrap_or(0.0));
            let ol = f64::from(stems[3].left.get(ui).copied().unwrap_or(0.0));
            let or = f64::from(stems[3].right.get(ui).copied().unwrap_or(0.0));

            let res_l = orig_l - (vl + dl + bl + ol);
            let res_r = orig_r - (vr + dr + br + or);
            let min_g = stem_cur[0].min(stem_cur[1]).min(stem_cur[2]).min(stem_cur[3]).clamp(0.0, 1.0);

            out_l[i] = stem_cur[0] * vl + stem_cur[1] * dl + stem_cur[2] * bl + stem_cur[3] * ol + min_g * res_l;
            out_r[i] = stem_cur[0] * vr + stem_cur[1] * dr + stem_cur[2] * br + stem_cur[3] * or + min_g * res_r;
        } else {
            out_l[i] = 0.0;
            out_r[i] = 0.0;
        }
    }
    *cursor += out_l.len() as i64;
}

/// Computes the total duration in beats of a `CompiledMix`.
pub fn total_mix_beats(mix: &CompiledMix) -> f64 {
    mix.placements.iter().map(|p| p.set_start_beat + p.duration_beats).fold(0.0_f64, f64::max)
}

/// Maximum number of full decoded track stereo buffers kept resident in memory per engine.
pub const DEFAULT_MAX_CACHED_TRACKS: usize = 8;
/// Byte budget across decoded tracks and stems kept resident (~1.5 GiB).
pub const DEFAULT_AUDIO_CACHE_BYTES: usize = 1536 * 1024 * 1024;

/// Returns whether `mix` automates any stem level on any deck playing `track_id`.
pub fn mix_needs_stems_for_track(mix: &CompiledMix, track_id: &str) -> bool {
    mix.placements.iter().any(|p| {
        p.track_id == track_id
            && mix
                .automations
                .iter()
                .any(|a| matches!(&a.target, ParamTarget::DeckStem { deck, .. } if deck == &p.deck))
    })
}

pub(crate) fn decode_and_resample_track(path: &std::path::Path, target_sr: u32) -> Result<DecodedAudio, MixError> {
    decode_and_resample_track_cancellable(path, target_sr, None)
}

pub(crate) fn decode_and_resample_track_cancellable(
    path: &std::path::Path,
    target_sr: u32,
    cancel: Option<&AtomicBool>,
) -> Result<DecodedAudio, MixError> {
    let mut decoded = decode_flac_stereo_f32_cancellable(path, cancel)?;
    if decoded.info.sample_rate != target_sr {
        let (rl, rr) = resample_stereo_f32_cancellable(
            decoded.info.sample_rate,
            target_sr,
            &decoded.left,
            &decoded.right,
            cancel,
        )?;
        decoded.left = rl;
        decoded.right = rr;
        decoded.info.sample_rate = target_sr;
        decoded.info.total_samples = Some(decoded.left.len() as u64);
    }
    Ok(decoded)
}

pub(crate) fn decode_track_stems(
    asset_path: &std::path::Path,
    target_len: Option<usize>,
    target_sr: u32,
    stem_cache: &StemCache,
) -> Result<Option<DecodedTrackStems>, MixError> {
    decode_track_stems_cancellable(asset_path, target_len, target_sr, stem_cache, None)
}

pub(crate) fn decode_track_stems_cancellable(
    asset_path: &std::path::Path,
    target_len: Option<usize>,
    target_sr: u32,
    stem_cache: &StemCache,
    cancel: Option<&AtomicBool>,
) -> Result<Option<DecodedTrackStems>, MixError> {
    if !asset_path.exists() {
        return Ok(None);
    }
    let hash = fingerprint_file(asset_path)?;
    let Some(cached) = stem_cache.get_cached(&hash) else {
        return Ok(None);
    };
    let mut arr: Vec<Arc<DecodedAudio>> = Vec::with_capacity(4);
    for stem in StemKind::ALL {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MixError::DspProcess("stem decode cancelled".into()));
        }
        let stem_path = cached.file_for(stem).ok_or_else(|| {
            MixError::DspProcess(format!("stem cache incomplete for '{}' (missing {stem:?})", asset_path.display()))
        })?;
        let mut decoded = decode_flac_stereo_f32_cancellable(stem_path, cancel)
            .map_err(|e| MixError::DspProcess(format!("stem cache unreadable at '{}': {e}", stem_path.display())))?;
        if decoded.info.sample_rate != target_sr {
            let (rl, rr) = resample_stereo_f32_cancellable(
                decoded.info.sample_rate,
                target_sr,
                &decoded.left,
                &decoded.right,
                cancel,
            )?;
            decoded.left = rl;
            decoded.right = rr;
            decoded.info.sample_rate = target_sr;
        }
        if let Some(len) = target_len {
            decoded.left.resize(len, 0.0);
            decoded.right.resize(len, 0.0);
            decoded.info.total_samples = Some(len as u64);
        }
        arr.push(Arc::new(decoded));
    }
    let [v, d, b, o]: [Arc<DecodedAudio>; 4] = arr.try_into().unwrap();
    Ok(Some([v, d, b, o]))
}

/// Decodes and sample-rate converts tracks referenced by placements in `mix` into
/// `mix.sample_rate`, reusing any tracks already cached in `cache`.
pub fn ensure_placed_tracks_decoded(
    mix: &CompiledMix,
    cache: &mut HashMap<String, Arc<DecodedAudio>>,
) -> Result<(), MixError> {
    let sr = mix.sample_rate;
    let mut needed: Vec<String> = Vec::new();
    for p in &mix.placements {
        if !cache.contains_key(&p.track_id) && !needed.contains(&p.track_id) {
            needed.push(p.track_id.clone());
        }
    }
    for id in needed {
        let asset = mix.tracks.get(&id).ok_or_else(|| MixError::DspProcess(format!("missing track '{id}'")))?;
        let decoded = decode_and_resample_track(&asset.path, sr)?;
        cache.insert(id, Arc::new(decoded));
    }
    Ok(())
}

/// Decodes tracks referenced by placements overlapping `[from_sec, to_sec]`, evicting oldest
/// non-overlapping entries when `cache` exceeds `max_entries`. When `allow_missing` is `true`,
/// missing/unreadable files cache a silent placeholder and record a warning instead of failing.
#[allow(clippy::too_many_arguments)]
pub fn ensure_window_tracks_decoded(
    mix: &CompiledMix,
    from_sec: f64,
    to_sec: f64,
    max_entries: usize,
    cache: &mut HashMap<String, Arc<DecodedAudio>>,
    stems_cache: Option<(&StemCache, &mut HashMap<String, DecodedTrackStems>)>,
    allow_missing: bool,
    warnings: &mut Vec<String>,
) -> Result<(), MixError> {
    let sr = mix.sample_rate;
    let mut window_ids: Vec<String> = Vec::new();
    for p in &mix.placements {
        let s0 = mix.tempo_map.beat_to_seconds(p.set_start_beat);
        let s1 = mix.tempo_map.beat_to_seconds(p.set_start_beat + p.duration_beats);
        if s1 >= from_sec && s0 <= to_sec && !window_ids.contains(&p.track_id) {
            window_ids.push(p.track_id.clone());
        }
    }
    if cache.len() > max_entries.max(window_ids.len()) {
        cache.retain(|id, _| window_ids.contains(id));
    }
    let mut sc_pair = stems_cache;
    for id in window_ids {
        let mut usable = true;
        if !cache.contains_key(&id) {
            match mix.tracks.get(&id) {
                Some(asset) => match decode_and_resample_track(&asset.path, sr) {
                    Ok(decoded) => {
                        cache.insert(id.clone(), Arc::new(decoded));
                    }
                    Err(e) if allow_missing => {
                        warnings.push(format!("track '{id}' unreadable ({e}); playing silence"));
                        cache.insert(id.clone(), empty_decoded(sr));
                        usable = false;
                    }
                    Err(e) => return Err(e),
                },
                None if allow_missing => {
                    warnings.push(format!("missing track '{id}'; playing silence"));
                    cache.insert(id.clone(), empty_decoded(sr));
                    usable = false;
                }
                None => return Err(MixError::DspProcess(format!("missing track '{id}'"))),
            }
        }
        if usable
            && mix_needs_stems_for_track(mix, &id)
            && let Some((sc, stems_map)) = sc_pair.as_mut()
            && !stems_map.contains_key(&id)
            && let Some(asset) = mix.tracks.get(&id)
        {
            let target_len = cache.get(&id).map(|d| d.left.len());
            match decode_track_stems(&asset.path, target_len, sr, sc) {
                Ok(Some(stems)) => {
                    stems_map.insert(id.clone(), stems);
                }
                Ok(None) => {}
                Err(e) if allow_missing => {
                    warnings.push(format!("stems unavailable for '{id}' ({e}); using full mix"));
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// Decodes cached separated stem FLACs for tracks referenced in `mix` that have stem automations.
pub fn ensure_placed_tracks_stems_decoded(
    mix: &CompiledMix,
    stem_cache: &StemCache,
    decoded_cache: &HashMap<String, Arc<DecodedAudio>>,
    stems_cache: &mut HashMap<String, DecodedTrackStems>,
) -> Result<(), MixError> {
    let sr = mix.sample_rate;
    let mut needed: Vec<String> = Vec::new();
    for p in &mix.placements {
        if mix_needs_stems_for_track(mix, &p.track_id)
            && !stems_cache.contains_key(&p.track_id)
            && !needed.contains(&p.track_id)
        {
            needed.push(p.track_id.clone());
        }
    }
    for id in needed {
        let Some(asset) = mix.tracks.get(&id) else {
            continue;
        };
        let target_len = decoded_cache.get(&id).map(|d| d.left.len());
        if let Some(stems) = decode_track_stems(&asset.path, target_len, sr, stem_cache)? {
            stems_cache.insert(id, stems);
        }
    }
    Ok(())
}

/// Decodes and sample-rate converts placed tracks in `mix` into `mix.sample_rate`.
pub fn decode_mix_tracks(mix: &CompiledMix) -> Result<HashMap<String, Arc<DecodedAudio>>, MixError> {
    let mut cache = HashMap::new();
    ensure_placed_tracks_decoded(mix, &mut cache)?;
    Ok(cache)
}

/// Block-by-block streaming mix engine used by both offline rendering and live preview.
pub struct MixPlaybackEngine {
    mix: CompiledMix,
    mix_rev: u64,
    live_mix: Option<Arc<std::sync::RwLock<(u64, CompiledMix)>>>,
    explicit_end_sec: Option<f64>,
    decoded_cache: HashMap<String, Arc<DecodedAudio>>,
    shared_decoded: Option<SharedDecodedCache>,
    lru_order: Vec<String>,
    max_cached_tracks: usize,
    max_cache_bytes: usize,
    stems_cache: HashMap<String, DecodedTrackStems>,
    no_stems: HashSet<String>,
    stem_cache: Option<StemCache>,
    stems_rev: u64,
    live_stems: Option<LiveStemsHandle>,
    graph: AudioGraph,
    prepared: Vec<PreparedPlacement>,
    scan_cursor: usize,
    prev_scan_sample: u64,
    active: HashMap<u64, ActivePlacement>,
    dying_active: Vec<(String, ActivePlacement)>,
    replaced_decks: HashSet<String>,
    scratch_l: Vec<f64>,
    scratch_r: Vec<f64>,
    loop_tail_l: Vec<f64>,
    loop_tail_r: Vec<f64>,
    start_sample: u64,
    /// Where a loop goes back to (`start_sample` unless playback starts inside the loop).
    loop_start_sample: u64,
    end_sample: u64,
    cursor_sample: u64,
    block_size: usize,
    opts: RenderOptions,
    prev_click_beat: i64,
    prefetch: Option<Prefetcher>,
    prefetch_lookahead_sec: f64,
    nonblocking_prefetch: bool,
    allow_missing_sources: bool,
    warnings: Vec<String>,
    /// When to next tell the prefetcher what is coming (0: on the next block).
    next_prefetch_sample: u64,
    on_stem_failure: Option<StemFailureHook>,
}

impl MixPlaybackEngine {
    pub fn new(
        mix: CompiledMix,
        decoded_cache: HashMap<String, Arc<DecodedAudio>>,
        start_sec: f64,
        end_sec: Option<f64>,
        opts: RenderOptions,
    ) -> Result<Self, MixError> {
        let sr = mix.sample_rate;
        let block_size = opts.block_size.max(64);
        let end_beat = total_mix_beats(&mix);
        let full_end_sec = mix.tempo_map.beat_to_seconds(end_beat);
        let target_end_sec = end_sec.unwrap_or(full_end_sec).max(start_sec);

        let start_sample = (start_sec.max(0.0) * sr as f64).round() as u64;
        let end_sample = (target_end_sec * sr as f64).round() as u64;
        let graph = AudioGraph::new(sr, block_size, &mix.decks, mix.true_peak_ceiling_db)?;
        let mut lru_order: Vec<String> = decoded_cache.keys().cloned().collect();
        lru_order.sort();
        let prepared = prepare_placements(&mix);

        Ok(Self {
            mix,
            mix_rev: 0,
            live_mix: None,
            explicit_end_sec: end_sec,
            decoded_cache,
            shared_decoded: None,
            lru_order,
            max_cached_tracks: DEFAULT_MAX_CACHED_TRACKS,
            max_cache_bytes: DEFAULT_AUDIO_CACHE_BYTES,
            stems_cache: HashMap::new(),
            no_stems: HashSet::new(),
            stem_cache: None,
            stems_rev: 0,
            live_stems: None,
            graph,
            prepared,
            scan_cursor: 0,
            prev_scan_sample: start_sample,
            active: HashMap::new(),
            dying_active: Vec::new(),
            replaced_decks: HashSet::new(),
            scratch_l: vec![0.0_f64; block_size],
            scratch_r: vec![0.0_f64; block_size],
            loop_tail_l: Vec::new(),
            loop_tail_r: Vec::new(),
            start_sample,
            loop_start_sample: start_sample,
            end_sample,
            cursor_sample: start_sample,
            block_size,
            opts,
            prev_click_beat: -1,
            prefetch: None,
            prefetch_lookahead_sec: 0.0,
            nonblocking_prefetch: false,
            allow_missing_sources: false,
            warnings: Vec::new(),
            next_prefetch_sample: 0,
            on_stem_failure: None,
        })
    }

    pub fn with_live_mix(mut self, rev: u64, live_mix: Arc<std::sync::RwLock<(u64, CompiledMix)>>) -> Self {
        self.mix_rev = rev;
        self.live_mix = Some(live_mix);
        self
    }

    pub fn with_shared_decoded(mut self, shared: SharedDecodedCache) -> Self {
        self.shared_decoded = Some(shared);
        self
    }

    pub fn with_stems(mut self, stems_cache: HashMap<String, DecodedTrackStems>) -> Self {
        self.stems_cache = stems_cache;
        self
    }

    pub fn with_stem_cache(mut self, stem_cache: StemCache) -> Self {
        self.stem_cache = Some(stem_cache);
        self
    }

    /// Reports songs whose cached stems are unreadable. Call before `try_with_prefetch`.
    pub fn with_stem_failure_hook(mut self, hook: Option<StemFailureHook>) -> Self {
        self.on_stem_failure = hook;
        self
    }

    /// Decodes tracks that start within `lookahead_sec` of the playhead on a background thread.
    /// Call after `with_stem_cache`, so stems are decoded there too.
    pub fn try_with_prefetch(mut self, lookahead_sec: f64) -> Result<Self, MixError> {
        self.prefetch =
            Some(Prefetcher::start(self.mix.sample_rate, self.stem_cache.clone(), self.on_stem_failure.clone())?);
        self.prefetch_lookahead_sec = lookahead_sec.max(1.0);
        Ok(self)
    }

    /// Convenience wrapper around [`Self::try_with_prefetch`] for callers and tests that expect spawn to succeed.
    pub fn with_prefetch(self, lookahead_sec: f64) -> Self {
        self.try_with_prefetch(lookahead_sec).expect("spawn prefetch thread")
    }

    /// When enabled, the playback thread never blocks on audio/stem decoding; tracks not yet
    /// prefetched output silence until the background prefetcher completes.
    pub fn with_nonblocking_prefetch(mut self, enabled: bool) -> Self {
        self.nonblocking_prefetch = enabled;
        self
    }

    /// When enabled, missing or corrupted track/stem files output silence and emit warnings
    /// instead of terminating playback.
    pub fn with_silent_missing_sources(mut self, enabled: bool) -> Self {
        self.allow_missing_sources = enabled;
        self
    }

    pub fn with_max_cache_bytes(mut self, bytes: usize) -> Self {
        self.max_cache_bytes = bytes.max(1);
        self
    }

    pub fn with_warnings(mut self, warnings: Vec<String>) -> Self {
        for w in warnings {
            self.record_missing_warning(w);
        }
        self
    }

    pub fn drain_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// Whether the prefetcher has decoded `track_id` (tests and diagnostics).
    pub fn is_prefetched(&self, track_id: &str) -> bool {
        self.decoded_cache.contains_key(track_id) || self.prefetch.as_ref().is_some_and(|p| p.is_ready(track_id))
    }

    /// Tells the prefetcher which tracks not yet resident start soon, nearest first.
    fn update_prefetch(&mut self) {
        let Some(prefetch) = self.prefetch.as_ref() else { return };
        if self.cursor_sample < self.next_prefetch_sample {
            return;
        }
        let sr = self.mix.sample_rate;
        self.next_prefetch_sample = self.cursor_sample + sr as u64 / 2;
        let horizon = self.cursor_sample + (self.prefetch_lookahead_sec * sr as f64) as u64;
        let mut soon: Vec<(u64, String, bool)> = Vec::new();
        for p in &self.mix.placements {
            let start = self.mix.tempo_map.beat_to_sample(p.set_start_beat, sr).round() as u64;
            let end = self.mix.tempo_map.beat_to_sample(p.set_start_beat + p.duration_beats, sr).round() as u64;
            let need_stems = self.stem_cache.is_some()
                && mix_needs_stems_for_track(&self.mix, &p.track_id)
                && !self.stems_cache.contains_key(&p.track_id)
                && !self.no_stems.contains(&p.track_id);
            let need_audio = !self.decoded_cache.contains_key(&p.track_id);
            if end <= self.cursor_sample || start > horizon || (!need_audio && !need_stems) {
                continue;
            }
            match soon.iter_mut().find(|(_, id, _)| *id == p.track_id) {
                Some(entry) => {
                    entry.0 = entry.0.min(start);
                    entry.2 |= need_stems;
                }
                None => soon.push((start, p.track_id.clone(), need_stems)),
            }
        }
        soon.sort_by_key(|(start, id, _)| (*start, id.clone()));
        let wanted = soon
            .into_iter()
            .filter_map(|(_, id, need_stems)| {
                self.mix.tracks.get(&id).map(|t| WantedTrack { id, path: t.path.clone(), need_stems })
            })
            .collect();
        prefetch.want(wanted);
    }

    pub fn with_max_cached_tracks(mut self, max: usize) -> Self {
        self.max_cached_tracks = max.max(1);
        self
    }

    fn cached_bytes(&self) -> usize {
        let main_bytes: usize = self.decoded_cache.values().map(|d| d.byte_len()).sum();
        let stem_bytes: usize = self.stems_cache.values().flat_map(|s| s.iter()).map(|d| d.byte_len()).sum();
        main_bytes + stem_bytes
    }

    fn touch_lru(&mut self, track_id: &str) {
        if let Some(pos) = self.lru_order.iter().position(|id| id == track_id) {
            self.lru_order.remove(pos);
        }
        self.lru_order.push(track_id.to_string());
    }

    fn evict_lru_if_needed(&mut self, max_entries: usize, protect: Option<&str>) {
        let before = self.decoded_cache.len();
        self.evict_lru(max_entries, protect);
        if self.decoded_cache.len() < before {
            self.drop_evicted_from_shared();
        }
    }

    /// Hands a song this engine decoded to the service's cache, so playback started again
    /// nearby (a seek) finds it decoded.
    fn share_decoded(&self, track_id: &str, source: &Arc<DecodedAudio>) {
        if let Some(shared) = &self.shared_decoded
            && let Ok(mut guard) = shared.try_lock()
        {
            guard.retain(|id, _| self.decoded_cache.contains_key(id));
            guard.insert(track_id.to_string(), Arc::clone(source));
        }
    }

    /// The service's cache keeps no song this engine let go of: it would hold every song played
    /// since playback started (tens of MB each) for as long as the set plays.
    fn drop_evicted_from_shared(&self) {
        if let Some(shared) = &self.shared_decoded
            && let Ok(mut guard) = shared.try_lock()
        {
            guard.retain(|id, _| self.decoded_cache.contains_key(id));
        }
    }

    fn evict_lru(&mut self, max_entries: usize, protect: Option<&str>) {
        while self.decoded_cache.len() > max_entries || self.cached_bytes() > self.max_cache_bytes {
            let victim_idx = self.lru_order.iter().position(|id| {
                protect != Some(id.as_str())
                    && !self.active.values().any(|ap| ap.track_id == *id)
                    && !self.dying_active.iter().any(|(_, ap)| ap.track_id == *id)
            });
            let Some(idx) = victim_idx else {
                break;
            };
            let victim = self.lru_order.remove(idx);
            self.decoded_cache.remove(&victim);
            self.stems_cache.remove(&victim);
        }
    }

    /// Keeps the stems a prefetch brought for `track_id`, or remembers it has none (unreadable
    /// stems are reported and the song plays its full mix).
    fn absorb_prefetched_stems(&mut self, track_id: &str, got: &mut crate::prefetch::Prefetched) {
        if let Some(stems) = got.stems.take() {
            self.stems_cache.insert(track_id.to_string(), stems);
        } else if got.checked_stems {
            self.no_stems.insert(track_id.to_string());
        }
        if let Some(err) = got.stem_error.take() {
            self.record_missing_warning(format!("stems unavailable for '{track_id}' ({err}); using full mix"));
        }
    }

    /// A stem decode failed on this thread: the song plays its full mix.
    fn stem_decode_failed(&mut self, track_id: &str, path: &std::path::Path, e: &MixError) {
        self.no_stems.insert(track_id.to_string());
        if let Some(hook) = &self.on_stem_failure {
            hook(path, &e.to_string());
        }
        self.record_missing_warning(format!("stems unavailable for '{track_id}' ({e}); using full mix"));
    }

    fn record_missing_warning(&mut self, msg: String) {
        if !self.warnings.contains(&msg) {
            self.warnings.push(msg);
        }
    }

    fn ensure_track_sources(
        &mut self,
        track_id: &str,
    ) -> Result<(Arc<DecodedAudio>, Option<DecodedTrackStems>, bool), MixError> {
        let need_stems = self.stem_cache.is_some()
            && mix_needs_stems_for_track(&self.mix, track_id)
            && !self.no_stems.contains(track_id);

        if let Some(src) = self.decoded_cache.get(track_id).cloned() {
            self.touch_lru(track_id);
            if need_stems && !self.stems_cache.contains_key(track_id) && !src.left.is_empty() {
                if self.nonblocking_prefetch {
                    if let Some(prefetch) = self.prefetch.as_ref() {
                        if let Some(mut got) = prefetch.try_take(track_id) {
                            self.absorb_prefetched_stems(track_id, &mut got);
                        } else if let Some(asset) = self.mix.tracks.get(track_id) {
                            prefetch.want_now(track_id.to_string(), asset.path.clone(), true);
                        }
                    }
                } else if let (Some(sc), Some(path)) =
                    (self.stem_cache.as_ref(), self.mix.tracks.get(track_id).map(|a| a.path.clone()))
                {
                    match decode_track_stems(&path, Some(src.left.len()), self.mix.sample_rate, sc) {
                        Ok(Some(stems)) => {
                            self.stems_cache.insert(track_id.to_string(), stems);
                            self.evict_lru_if_needed(self.max_cached_tracks, Some(track_id));
                        }
                        Ok(None) => {
                            self.no_stems.insert(track_id.to_string());
                        }
                        Err(e) => self.stem_decode_failed(track_id, &path, &e),
                    }
                }
            }
            return Ok((src, self.stems_cache.get(track_id).cloned(), false));
        }

        if let Some(mut got) = self.prefetch.as_ref().and_then(|p| p.try_take(track_id)) {
            self.evict_lru_if_needed(self.max_cached_tracks.saturating_sub(1), Some(track_id));
            self.decoded_cache.insert(track_id.to_string(), Arc::clone(&got.source));
            self.share_decoded(track_id, &got.source);
            self.touch_lru(track_id);
            self.absorb_prefetched_stems(track_id, &mut got);
            self.evict_lru_if_needed(self.max_cached_tracks, Some(track_id));
            return Ok((got.source, self.stems_cache.get(track_id).cloned(), false));
        }

        if let Some(err) = self.prefetch.as_ref().and_then(|p| p.take_failed(track_id)) {
            if self.allow_missing_sources {
                self.record_missing_warning(format!("track '{track_id}' failed to load ({err}); playing silence"));
                let silent = empty_decoded(self.mix.sample_rate);
                self.evict_lru_if_needed(self.max_cached_tracks.saturating_sub(1), Some(track_id));
                self.decoded_cache.insert(track_id.to_string(), Arc::clone(&silent));
                self.touch_lru(track_id);
                return Ok((silent, None, false));
            }
            return Err(MixError::DspProcess(err));
        }

        let Some(asset_path) = self.mix.tracks.get(track_id).map(|a| a.path.clone()) else {
            if self.allow_missing_sources {
                self.record_missing_warning(format!("missing track '{track_id}'; playing silence"));
                let silent = empty_decoded(self.mix.sample_rate);
                self.decoded_cache.insert(track_id.to_string(), Arc::clone(&silent));
                self.touch_lru(track_id);
                return Ok((silent, None, false));
            }
            return Err(MixError::DspProcess(format!("missing track '{track_id}'")));
        };

        if self.nonblocking_prefetch
            && let Some(prefetch) = self.prefetch.as_ref()
        {
            prefetch.want_now(track_id.to_string(), asset_path, need_stems);
            return Ok((empty_decoded(self.mix.sample_rate), None, true));
        }

        self.evict_lru_if_needed(self.max_cached_tracks.saturating_sub(1), Some(track_id));
        let decoded = match decode_and_resample_track(&asset_path, self.mix.sample_rate) {
            Ok(d) => Arc::new(d),
            Err(e) if self.allow_missing_sources => {
                self.record_missing_warning(format!("track '{track_id}' unreadable ({e}); playing silence"));
                empty_decoded(self.mix.sample_rate)
            }
            Err(e) => return Err(e),
        };
        self.decoded_cache.insert(track_id.to_string(), Arc::clone(&decoded));
        self.touch_lru(track_id);

        if need_stems
            && !decoded.left.is_empty()
            && let Some(sc) = self.stem_cache.as_ref()
        {
            match decode_track_stems(&asset_path, Some(decoded.left.len()), self.mix.sample_rate, sc) {
                Ok(Some(stems)) => {
                    self.stems_cache.insert(track_id.to_string(), stems);
                }
                Ok(None) => {
                    self.no_stems.insert(track_id.to_string());
                }
                Err(e) => self.stem_decode_failed(track_id, &asset_path, &e),
            }
        }
        self.evict_lru_if_needed(self.max_cached_tracks, Some(track_id));
        Ok((decoded, self.stems_cache.get(track_id).cloned(), false))
    }

    pub fn with_live_stems(
        mut self,
        rev: u64,
        live_stems: Arc<std::sync::RwLock<(u64, HashMap<String, DecodedTrackStems>)>>,
    ) -> Self {
        self.stems_rev = rev;
        self.live_stems = Some(live_stems);
        self
    }

    pub fn sample_rate(&self) -> u32 {
        self.mix.sample_rate
    }

    pub fn block_size(&self) -> usize {
        self.block_size
    }

    /// Samples from the loop start (the playback start, unless `with_loop_start` set an earlier
    /// one) to the end.
    pub fn total_samples(&self) -> usize {
        self.end_sample.saturating_sub(self.loop_start_sample) as usize
    }

    /// Plays from the start given to `new`, but loops back to `sec` (clamped to that start), so
    /// playback can begin partway through a loop.
    pub fn with_loop_start(mut self, sec: f64) -> Self {
        let s = (sec.max(0.0) * self.mix.sample_rate as f64).round() as u64;
        self.loop_start_sample = s.min(self.start_sample);
        self
    }

    /// How far playback starts past the loop start, in samples.
    pub fn start_offset_samples(&self) -> usize {
        self.start_sample.saturating_sub(self.loop_start_sample) as usize
    }

    fn loop_tail_cap(&self) -> usize {
        (self.mix.sample_rate as usize / 200).clamp(64, 220).min(self.block_size)
    }

    pub fn reset_to_start(&mut self) {
        let tail_cap = self.loop_tail_cap();
        if self.loop_tail_l.len() < tail_cap && !self.active.is_empty() {
            let saved_end = self.end_sample;
            self.end_sample = self.cursor_sample + tail_cap as u64;
            let existing = self.loop_tail_l.len();
            if let Ok(Some((_, _, n))) = self.render_block_inner(false) {
                let take = n.min(tail_cap - existing);
                self.loop_tail_l.extend_from_slice(&self.graph.master_block.left[..take]);
                self.loop_tail_r.extend_from_slice(&self.graph.master_block.right[..take]);
            }
            self.end_sample = saved_end;
        }
        self.cursor_sample = self.loop_start_sample;
        self.active.clear();
        self.dying_active.clear();
        self.replaced_decks.clear();
        self.prev_click_beat = -1;
    }

    /// Renders the next block, returning `(left, right, valid_frames)` or `None` at EOF.
    pub fn next_block(&mut self) -> Result<Option<RenderedBlock<'_>>, MixError> {
        self.render_block_inner(true)
    }

    fn render_block_inner(&mut self, check_live: bool) -> Result<Option<RenderedBlock<'_>>, MixError> {
        if check_live {
            if let Some(live) = &self.live_mix
                && let Ok(guard) = live.try_read()
                && guard.0 != self.mix_rev
                && guard.1.sample_rate == self.mix.sample_rate
            {
                self.mix_rev = guard.0;
                let new_mix = &guard.1;
                let sr = self.mix.sample_rate;
                let old_decks: HashMap<u64, String> =
                    self.mix.placements.iter().map(|p| (p.id, p.deck.clone())).collect();
                if !tempo_continues(&self.mix.tempo_map, &new_mix.tempo_map, self.cursor_sample, sr) {
                    for (id, ap) in std::mem::take(&mut self.active) {
                        if let Some(deck) = old_decks.get(&id) {
                            self.replaced_decks.insert(deck.clone());
                            self.dying_active.push((deck.clone(), ap));
                        }
                    }
                } else {
                    // Keep each playing placement whose audio is unchanged, under its new id:
                    // ids are given in script order, so an edit before it renumbers it.
                    let mut kept: HashMap<u64, ActivePlacement> = HashMap::new();
                    for (id, ap) in std::mem::take(&mut self.active) {
                        let Some(old_p) = self.mix.placements.iter().find(|p| p.id == id) else {
                            continue;
                        };
                        let old_grid = self.mix.tracks.get(&old_p.track_id).map(|t| &t.beatgrid);
                        let same = new_mix.placements.iter().find(|p| {
                            !kept.contains_key(&p.id)
                                && plays_the_same(old_p, p)
                                && new_mix.tracks.get(&p.track_id).map(|t| &t.beatgrid) == old_grid
                        });
                        if let Some(new_p) = same {
                            kept.insert(new_p.id, ap);
                        } else {
                            self.replaced_decks.insert(old_p.deck.clone());
                            self.dying_active.push((old_p.deck.clone(), ap));
                        }
                    }
                    self.active = kept;
                }
                self.mix = new_mix.clone();
                self.prepared = prepare_placements(&self.mix);
                self.scan_cursor = 0;
                self.next_prefetch_sample = 0;
                if self.explicit_end_sec.is_none() {
                    let end_beat = total_mix_beats(&self.mix);
                    let full_end_sec = self.mix.tempo_map.beat_to_seconds(end_beat);
                    self.end_sample = (full_end_sec * self.mix.sample_rate as f64).round() as u64;
                }
                // Reset per-deck params & sends to neutral defaults before re-applying automations
                for deck in self.graph.decks.values_mut() {
                    deck.params = mix_dsp::DeckParams::default();
                    deck.sends.clear();
                }
            }
            if let Some(live_s) = &self.live_stems
                && let Ok(guard) = live_s.try_read()
                && guard.0 != self.stems_rev
            {
                self.stems_rev = guard.0;
                self.no_stems.clear();
                // Merged, never replaced: the service's map holds only what it decoded,
                // while this engine may have decoded more for songs that came in since.
                for (id, stems) in &guard.1 {
                    self.stems_cache.insert(id.clone(), stems.clone());
                }
                for ap in self.active.values_mut() {
                    if let Some(stems) = self.stems_cache.get(&ap.track_id) {
                        ap.stems = Some(stems.clone());
                    }
                }
            }
        }

        if self.cursor_sample >= self.end_sample {
            return Ok(None);
        }
        if check_live {
            self.update_prefetch();
        }

        let sr = self.mix.sample_rate;
        let block_end_sample = self.cursor_sample + self.block_size as u64;
        let b0 = self.mix.tempo_map.sample_to_beat(self.cursor_sample as f64, sr);
        let mid_sample = self.cursor_sample + (self.block_size as u64 / 2);
        let mid_beat = self.mix.tempo_map.sample_to_beat(mid_sample as f64, sr);
        let inst_bpm = self.mix.tempo_map.bpm_at_beat(mid_beat);
        self.graph.bpm = inst_bpm;
        self.graph.block_start_beat = b0;
        let fx = &self.mix.fx_defaults;
        self.graph.echo_beats = fx.echo_beats;
        self.graph.echo_feedback = fx.echo_feedback;
        self.graph.echo_damping = fx.echo_damping;
        self.graph.reverb_size = fx.reverb_size;
        self.graph.reverb_damping = fx.reverb_damping;
        self.graph.shimmer_beats = fx.shimmer_beats;
        self.graph.shimmer_feedback = fx.shimmer_feedback;
        for deck in self.graph.decks.values_mut() {
            deck.params.gate_rate_beats = fx.gate_rate_beats;
            deck.params.gate_duty = fx.gate_duty;
            deck.params.roll_beats = fx.roll_beats;
            deck.params.crush_bits = fx.crush_bits;
            deck.params.crush_downsample = fx.crush_downsample.round().clamp(1.0, 32.0) as usize;
            deck.params.drive_amount = fx.drive_amount;
            deck.params.flanger_rate_hz = fx.flanger_rate_hz;
            deck.params.flanger_feedback = fx.flanger_feedback;
            deck.params.pitch_semitones = 0.0;
            deck.params.phaser_rate_hz = fx.phaser_rate_hz;
            deck.params.phaser_feedback = fx.phaser_feedback;
            deck.params.chorus_rate_hz = fx.chorus_rate_hz;
            deck.params.chorus_depth_ms = fx.chorus_depth_ms;
            deck.params.duck_rate_beats = fx.duck_rate_beats;
            deck.params.duck_release = fx.duck_release;
            deck.params.autopan_rate_beats = fx.autopan_rate_beats;
            deck.params.tremolo_rate_beats = fx.tremolo_rate_beats;
            deck.params.riser_res = fx.riser_res;
            deck.params.riser_style = fx.riser_style;
            deck.params.riser_pitch = fx.riser_pitch;
            deck.params.riser_range = fx.riser_range;
            deck.params.lpf_res = fx.lpf_res;
            deck.params.hpf_res = fx.hpf_res;
            deck.params.stems = [1.0; 4];
            deck.params.echo_time_beats = None;
            deck.params.echo_feedback = None;
            deck.params.echo_damping = None;
            deck.params.shimmer_beats = None;
            deck.params.shimmer_feedback = None;
        }

        apply_automations(&self.mix, mid_sample, &mut self.graph);

        for deck in self.graph.decks.values_mut() {
            deck.work_block.clear();
        }

        // Crossfade out any placements replaced during a live edit (`AUD-18`).
        for (deck_name, mut old_ap) in std::mem::take(&mut self.dying_active) {
            if let Some(solo) = &self.opts.solo_deck
                && &deck_name != solo
            {
                continue;
            }
            if self.opts.muted_decks.iter().any(|m| m == &deck_name) {
                continue;
            }
            let frames = self.block_size;
            old_ap.pull_block(
                old_ap.last_ratio,
                old_ap.last_pitch_scale,
                old_ap.last_stem_gains,
                &mut self.scratch_l[..frames],
                &mut self.scratch_r[..frames],
            )?;
            if let Some(deck) = self.graph.decks.get_mut(&deck_name) {
                let denom = frames.max(1) as f64;
                for i in 0..frames {
                    let phase = ((i + 1) as f64 / denom) * std::f64::consts::FRAC_PI_2;
                    let fade_out = phase.cos();
                    deck.work_block.left[i] += self.scratch_l[i] * fade_out;
                    deck.work_block.right[i] += self.scratch_r[i] * fade_out;
                }
            }
        }

        if self.cursor_sample < self.prev_scan_sample {
            self.scan_cursor = 0;
        }
        self.prev_scan_sample = self.cursor_sample;
        while self.scan_cursor < self.prepared.len() && self.prepared[self.scan_cursor].end_sample <= self.cursor_sample
        {
            self.active.remove(&self.prepared[self.scan_cursor].id);
            self.scan_cursor += 1;
        }

        for pp_idx in self.scan_cursor..self.prepared.len() {
            let pp = &self.prepared[pp_idx];
            if pp.start_sample >= block_end_sample {
                break;
            }
            let p_id = pp.id;
            let exact_start_sample = pp.start_sample;
            let exact_end_sample = pp.end_sample;
            let allow_passthrough = pp.allow_passthrough;
            let p_idx = pp.idx;
            let p_ref = &self.mix.placements[p_idx];
            let p_deck = p_ref.deck.clone();
            let p_track_id = p_ref.track_id.clone();
            let p_start_beat = p_ref.set_start_beat;
            let p_cue_in_beat = p_ref.track_cue_in_beat;
            let p_sync = p_ref.sync_mode;
            if let Some(solo) = &self.opts.solo_deck
                && &p_deck != solo
            {
                continue;
            }
            if self.opts.muted_decks.iter().any(|m| m == &p_deck) {
                continue;
            }
            if block_end_sample <= exact_start_sample || self.cursor_sample >= exact_end_sample {
                self.active.remove(&p_id);
                continue;
            }
            let start_offset = exact_start_sample.saturating_sub(self.cursor_sample) as usize;
            let end_offset = (exact_end_sample.saturating_sub(self.cursor_sample) as usize).min(self.block_size);
            let valid_frames = end_offset.saturating_sub(start_offset);
            if valid_frames == 0 {
                continue;
            }

            let asset = match pp.asset.as_ref() {
                Some(a) => a.clone(),
                None if self.allow_missing_sources => {
                    self.record_missing_warning(format!("missing track asset '{p_track_id}'; playing silence"));
                    continue;
                }
                None => return Err(MixError::DspProcess(format!("missing track '{p_track_id}'"))),
            };

            let ratio = match p_sync {
                SyncMode::Beatmatched => asset.beatgrid.bpm / inst_bpm.max(1.0),
                SyncMode::FreeRun => 1.0,
            };
            let pitch_scale = self
                .graph
                .decks
                .get(&p_deck)
                .map(|d| 2.0_f64.powf(d.params.pitch_semitones.clamp(-12.0, 12.0) / 12.0))
                .unwrap_or(1.0);

            if !self.active.contains_key(&p_id) {
                let p_clone = self.mix.placements[p_idx].clone();
                let target_lufs = self.mix.target_lufs;
                let block_size = self.block_size;
                let (src, stems, pending_load) = self.ensure_track_sources(&p_track_id)?;
                let mut ap = ActivePlacement::new(
                    &p_clone,
                    src,
                    stems,
                    target_lufs,
                    asset.integrated_lufs,
                    block_size,
                    ratio,
                    allow_passthrough,
                    pending_load,
                )?;
                if self.replaced_decks.remove(&p_deck) {
                    ap.fade_in_next = true;
                }
                if !pending_load {
                    let elapsed_beats =
                        if exact_start_sample > self.cursor_sample { 0.0 } else { (b0 - p_start_beat).max(0.0) };
                    ap.seek_to_source_beat(
                        p_cue_in_beat + elapsed_beats,
                        asset.beatgrid.bpm,
                        asset.beatgrid.first_downbeat_sec,
                        ratio,
                        pitch_scale,
                    )?;
                }
                self.active.insert(p_id, ap);
            } else if let Some(ap) = self.active.get(&p_id)
                && ap.pending_load
                && let Some(prefetch) = self.prefetch.as_ref()
            {
                if let Some(mut got) = prefetch.try_take(&p_track_id) {
                    self.evict_lru_if_needed(self.max_cached_tracks.saturating_sub(1), Some(&p_track_id));
                    self.decoded_cache.insert(p_track_id.clone(), Arc::clone(&got.source));
                    self.share_decoded(&p_track_id, &got.source);
                    self.touch_lru(&p_track_id);
                    self.absorb_prefetched_stems(&p_track_id, &mut got);
                    self.evict_lru_if_needed(self.max_cached_tracks, Some(&p_track_id));

                    let ap = self.active.get_mut(&p_id).unwrap();
                    ap.source = got.source;
                    ap.stems = self.stems_cache.get(&p_track_id).cloned();
                    ap.pending_load = false;
                    ap.fade_in_next = true;
                    let elapsed_beats =
                        if exact_start_sample > self.cursor_sample { 0.0 } else { (b0 - p_start_beat).max(0.0) };
                    ap.seek_to_source_beat(
                        p_cue_in_beat + elapsed_beats,
                        asset.beatgrid.bpm,
                        asset.beatgrid.first_downbeat_sec,
                        ratio,
                        pitch_scale,
                    )?;
                } else if let Some(err) = prefetch.take_failed(&p_track_id) {
                    if self.allow_missing_sources {
                        self.record_missing_warning(format!(
                            "track '{p_track_id}' failed to load ({err}); playing silence"
                        ));
                        let silent = empty_decoded(sr);
                        self.decoded_cache.insert(p_track_id.clone(), Arc::clone(&silent));
                        self.touch_lru(&p_track_id);
                        let ap = self.active.get_mut(&p_id).unwrap();
                        ap.source = silent;
                        ap.pending_load = false;
                    } else {
                        return Err(MixError::DspProcess(err));
                    }
                }
            } else if self.nonblocking_prefetch
                && let Some(ap) = self.active.get_mut(&p_id)
                && ap.stems.is_none()
                && mix_needs_stems_for_track(&self.mix, &p_track_id)
                && !self.no_stems.contains(&p_track_id)
            {
                if let Some(stems) = self.stems_cache.get(&p_track_id) {
                    ap.stems = Some(stems.clone());
                } else if let Some(mut got) = self.prefetch.as_ref().and_then(|p| p.try_take(&p_track_id)) {
                    self.absorb_prefetched_stems(&p_track_id, &mut got);
                    let stems = self.stems_cache.get(&p_track_id).cloned();
                    if let Some(ap) = self.active.get_mut(&p_id) {
                        ap.stems = stems;
                    }
                }
            }

            let stem_gains = self.graph.decks.get(&p_deck).map(|d| d.params.stems).unwrap_or([1.0; 4]);
            let ap = self.active.get_mut(&p_id).unwrap();
            ap.pull_block(
                ratio,
                pitch_scale,
                stem_gains,
                &mut self.scratch_l[..valid_frames],
                &mut self.scratch_r[..valid_frames],
            )?;

            if let Some(deck) = self.graph.decks.get_mut(&p_deck) {
                for i in 0..valid_frames {
                    deck.work_block.left[start_offset + i] += self.scratch_l[i];
                    deck.work_block.right[start_offset + i] += self.scratch_r[i];
                }
            }
        }
        self.replaced_decks.clear();

        self.graph.process_mix_only();

        if self.opts.click_track {
            let beat_idx = b0.ceil().max(0.0) as i64;
            let beat_sample = self.mix.tempo_map.beat_to_sample(beat_idx as f64, sr).round() as u64;
            if beat_sample >= self.cursor_sample && beat_sample < block_end_sample && beat_idx != self.prev_click_beat {
                self.prev_click_beat = beat_idx;
                let offset = (beat_sample - self.cursor_sample) as usize;
                let is_downbeat = beat_idx.rem_euclid(4) == 0;
                let freq = if is_downbeat { 1400.0 } else { 900.0 };
                let click_len = 360.min(self.block_size.saturating_sub(offset));
                for i in 0..click_len {
                    let env = (-(i as f64) / 90.0).exp();
                    let s = 0.25 * env * (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin();
                    self.graph.master_block.left[offset + i] += s;
                    self.graph.master_block.right[offset + i] += s;
                }
            }
        }

        self.graph.limit_master();

        if check_live && !self.loop_tail_l.is_empty() {
            equal_power_crossfade(
                &mut self.graph.master_block.left,
                &mut self.graph.master_block.right,
                &self.loop_tail_l,
                &self.loop_tail_r,
            );
            let ceiling = db_to_lin(self.mix.true_peak_ceiling_db);
            let fade_n = self.loop_tail_l.len().min(self.block_size);
            for i in 0..fade_n {
                self.graph.master_block.left[i] = self.graph.master_block.left[i].clamp(-ceiling, ceiling);
                self.graph.master_block.right[i] = self.graph.master_block.right[i].clamp(-ceiling, ceiling);
            }
            self.loop_tail_l.clear();
            self.loop_tail_r.clear();
        }

        let take = (self.end_sample - self.cursor_sample).min(self.block_size as u64) as usize;
        if check_live && take < self.block_size && self.end_sample <= block_end_sample {
            let tail_cap = self.loop_tail_cap();
            let leftover = (self.block_size - take).min(tail_cap);
            self.loop_tail_l.clear();
            self.loop_tail_r.clear();
            self.loop_tail_l.extend_from_slice(&self.graph.master_block.left[take..take + leftover]);
            self.loop_tail_r.extend_from_slice(&self.graph.master_block.right[take..take + leftover]);
        }
        self.cursor_sample = block_end_sample;

        Ok(Some((&self.graph.master_block.left[..take], &self.graph.master_block.right[..take], take)))
    }
}

fn same_placement_source(old: &TrackPlacement, new: &TrackPlacement) -> bool {
    match (&old.key, &new.key) {
        (Some(a), Some(b)) => a == b,
        _ => old.track_id == new.track_id,
    }
}

/// Whether a placement playing under `old` plays the same audio under `new`. Its length may
/// differ: a changed transition out of a playing song moves only where it ends.
fn plays_the_same(old: &TrackPlacement, new: &TrackPlacement) -> bool {
    same_placement_source(old, new)
        && (old.set_start_beat - new.set_start_beat).abs() <= 1e-6
        && (old.track_cue_in_beat - new.track_cue_in_beat).abs() <= 1e-6
        && (old.gain_trim_db - new.gain_trim_db).abs() <= 1e-9
        && old.pitch_mode == new.pitch_mode
        && old.sync_mode == new.sync_mode
}

/// Whether playback at `cursor` carries on unchanged from tempo map `old` into `new`: the same
/// beat and tempo there. What changes later is picked up as it comes.
fn tempo_continues(old: &TempoMap, new: &TempoMap, cursor: u64, sr: u32) -> bool {
    if old == new {
        return true;
    }
    let b_old = old.sample_to_beat(cursor as f64, sr);
    let b_new = new.sample_to_beat(cursor as f64, sr);
    (b_old - b_new).abs() <= 1e-6 && (old.bpm_at_beat(b_old) - new.bpm_at_beat(b_new)).abs() <= 1e-6
}

/// The error a cancelled render ends with.
pub const RENDER_CANCELLED: &str = "the export was cancelled";

/// Renders a `[start_sec, end_sec]` window (or full mix if `end_sec` is `None`) to `RenderedAudio`.
pub fn render_mix_range(
    mix: &CompiledMix,
    start_sec: f64,
    end_sec: Option<f64>,
    opts: &RenderOptions,
    on_progress: Option<&mut dyn FnMut(f64)>,
) -> Result<RenderedAudio, MixError> {
    render_mix_range_with_stems(mix, start_sec, end_sec, opts, None, on_progress)
}

pub fn render_mix_range_with_stems(
    mix: &CompiledMix,
    start_sec: f64,
    end_sec: Option<f64>,
    opts: &RenderOptions,
    stem_cache: Option<&StemCache>,
    mut on_progress: Option<&mut dyn FnMut(f64)>,
) -> Result<RenderedAudio, MixError> {
    let mut engine = MixPlaybackEngine::new(mix.clone(), HashMap::new(), start_sec, end_sec, opts.clone())?;
    if let Some(sc) = stem_cache {
        engine = engine.with_stem_cache(sc.clone());
    }

    let total_out_samples = engine.total_samples();
    let mut out_l = Vec::with_capacity(total_out_samples);
    let mut out_r = Vec::with_capacity(total_out_samples);

    while let Some((l, r, _take)) = engine.next_block()? {
        out_l.extend_from_slice(l);
        out_r.extend_from_slice(r);
        if let Some(cb) = on_progress.as_deref_mut() {
            let progress = (out_l.len() as f64 / total_out_samples.max(1) as f64).clamp(0.0, 1.0);
            cb(progress);
        }
    }

    Ok(RenderedAudio { sample_rate: engine.sample_rate(), left: out_l, right: out_r })
}

/// Renders the mix from `start_sec` (to `end_sec`, or its end) straight into a 24-bit FLAC
/// file, block by block: the whole recording is never held in memory. `on_progress` gets the
/// fraction done. Setting `cancel` stops the render with an error and leaves no file behind.
#[allow(clippy::too_many_arguments)]
pub fn render_mix_to_flac(
    mix: &CompiledMix,
    start_sec: f64,
    end_sec: Option<f64>,
    opts: &RenderOptions,
    stem_cache: Option<&StemCache>,
    output_flac: &std::path::Path,
    on_progress: Option<&mut dyn FnMut(f64)>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(), MixError> {
    render_mix_to_audio(
        mix,
        start_sec,
        end_sec,
        opts,
        stem_cache,
        output_flac,
        mix_analysis::ExportFormat::Flac,
        on_progress,
        cancel,
    )
}

/// Renders the mix from `start_sec` (to `end_sec`, or its end) straight into a 24-bit FLAC or
/// 320 kbps MP3 file, block by block.
#[allow(clippy::too_many_arguments)]
pub fn render_mix_to_audio(
    mix: &CompiledMix,
    start_sec: f64,
    end_sec: Option<f64>,
    opts: &RenderOptions,
    stem_cache: Option<&StemCache>,
    output_path: &std::path::Path,
    format: mix_analysis::ExportFormat,
    mut on_progress: Option<&mut dyn FnMut(f64)>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<(), MixError> {
    let mut engine = MixPlaybackEngine::new(mix.clone(), HashMap::new(), start_sec, end_sec, opts.clone())?;
    if let Some(sc) = stem_cache {
        engine = engine.with_stem_cache(sc.clone());
    }
    let total = engine.total_samples().max(1);
    let sample_rate = engine.sample_rate();
    let mut done = 0usize;
    let pull = |left: &mut Vec<f64>, right: &mut Vec<f64>| -> Result<bool, MixError> {
        if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
            return Err(MixError::DspProcess(RENDER_CANCELLED.into()));
        }
        let Some((l, r, _)) = engine.next_block()? else { return Ok(false) };
        left.extend_from_slice(l);
        right.extend_from_slice(r);
        done += l.len();
        if let Some(cb) = on_progress.as_deref_mut() {
            cb((done as f64 / total as f64).clamp(0.0, 1.0));
        }
        Ok(true)
    };
    match format {
        mix_analysis::ExportFormat::Flac => {
            mix_analysis::encode_flac_24bit_streaming(output_path, sample_rate, Some(total as u64), pull)
        }
        mix_analysis::ExportFormat::Mp3 => mix_analysis::encode_mp3_320_streaming(output_path, sample_rate, pull),
    }
}

/// Renders only the songs `placement_ids`, exactly as they sound in the mix (their decks' effects,
/// sends, crossfader and the master limiter), over `[start_sec, end_sec)`. The master limiter's
/// lookahead delay is removed, so sample 0 is `start_sec` on the mix grid: a file of the result,
/// played back at `start_sec`, lines up with the songs it replaces.
pub fn render_placements_aligned(
    mix: &CompiledMix,
    placement_ids: &[PlacementId],
    start_sec: f64,
    end_sec: f64,
    stem_cache: Option<&StemCache>,
) -> Result<RenderedAudio, MixError> {
    render_placements_aligned_from(mix, placement_ids, start_sec, end_sec, HashMap::new(), stem_cache)
}

fn render_placements_aligned_from(
    mix: &CompiledMix,
    placement_ids: &[PlacementId],
    start_sec: f64,
    end_sec: f64,
    decoded: HashMap<String, Arc<DecodedAudio>>,
    stem_cache: Option<&StemCache>,
) -> Result<RenderedAudio, MixError> {
    let mut sub = mix.clone();
    sub.placements.retain(|p| placement_ids.contains(&p.id));
    let mut engine = MixPlaybackEngine::new(sub, decoded, start_sec, Some(end_sec), RenderOptions::default())?;
    if let Some(sc) = stem_cache {
        engine = engine.with_stem_cache(sc.clone());
    }
    let latency = engine.graph.limiter.latency_samples();
    engine.end_sample += latency as u64;

    let mut left = Vec::with_capacity(engine.total_samples());
    let mut right = Vec::with_capacity(engine.total_samples());
    while let Some((l, r, _)) = engine.next_block()? {
        left.extend_from_slice(l);
        right.extend_from_slice(r);
    }
    let skip = latency.min(left.len());
    left.drain(..skip);
    right.drain(..skip);
    Ok(RenderedAudio { sample_rate: engine.sample_rate(), left, right })
}

fn apply_automations(mix: &CompiledMix, sample: u64, graph: &mut AudioGraph) {
    for auto in &mix.automations {
        let val = auto.evaluate_at_sample(sample);
        match &auto.target {
            ParamTarget::Crossfader => graph.crossfader = val,
            ParamTarget::DeckGain { deck } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    ch.params.gain_db = val;
                }
            }
            ParamTarget::DeckFader { deck } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    ch.params.fader = val;
                }
            }
            ParamTarget::DeckEq { deck, band } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    match band {
                        EqBand::Low => ch.params.eq_low = val,
                        EqBand::Mid => ch.params.eq_mid = val,
                        EqBand::High => ch.params.eq_high = val,
                    }
                }
            }
            ParamTarget::DeckFilter { deck, param } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    match param {
                        FilterParam::CutoffHz => ch.params.filter_cutoff_hz = val,
                        FilterParam::ResonanceQ => ch.params.filter_q = val,
                        FilterParam::Mix => ch.params.filter_mix = val,
                    }
                }
            }
            ParamTarget::DeckFilterMode { deck } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    ch.params.filter_mode = match val.round() as u8 {
                        1 => FilterMode::LowPass,
                        2 => FilterMode::HighPass,
                        3 => FilterMode::BandPass,
                        4 => FilterMode::Notch,
                        _ => FilterMode::Bypass,
                    };
                }
            }
            ParamTarget::DeckStem { deck, stem } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    ch.params.stems[*stem as usize] = val.clamp(0.0, 2.0);
                }
            }
            ParamTarget::DeckSend { deck, bus } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    if let Some(slot) = ch.sends.get_mut(bus) {
                        *slot = val;
                    } else {
                        ch.sends.insert(bus.clone(), val);
                    }
                }
            }
            ParamTarget::DeckInsertFx { deck, fx_id, param } => {
                if let Some(ch) = graph.decks.get_mut(deck) {
                    match (fx_id.as_str(), param.as_str()) {
                        ("color_filter", _) => ch.params.color_filter = val,
                        ("pan", _) => ch.params.pan = val,
                        ("gate", "rate") => ch.params.gate_rate_beats = val.clamp(0.0625, 4.0),
                        ("gate", "duty") => ch.params.gate_duty = val.clamp(0.1, 0.9),
                        ("gate", _) => ch.params.gate_mix = val,
                        ("crush", "bits") => ch.params.crush_bits = val.clamp(2.0, 24.0),
                        ("crush", "downsample") => ch.params.crush_downsample = val.round().clamp(1.0, 32.0) as usize,
                        ("crush", _) => ch.params.crush_mix = val,
                        ("drive", "amount") => ch.params.drive_amount = val.clamp(1.0, 10.0),
                        ("drive", _) => ch.params.drive_mix = val,
                        ("flanger", "rate") => ch.params.flanger_rate_hz = val.clamp(0.05, 5.0),
                        ("flanger", "feedback") => ch.params.flanger_feedback = val.clamp(-0.85, 0.85),
                        ("flanger", _) => ch.params.flanger_mix = val,
                        ("pitch", _) => ch.params.pitch_semitones = val.clamp(-12.0, 12.0),
                        ("phaser", "rate") => ch.params.phaser_rate_hz = val.clamp(0.05, 5.0),
                        ("phaser", "feedback") => ch.params.phaser_feedback = val.clamp(-0.85, 0.85),
                        ("phaser", _) => ch.params.phaser_mix = val,
                        ("chorus", "rate") => ch.params.chorus_rate_hz = val.clamp(0.05, 5.0),
                        ("chorus", "depth") => ch.params.chorus_depth_ms = val.clamp(0.5, 12.0),
                        ("chorus", _) => ch.params.chorus_mix = val,
                        ("duck", "rate") => ch.params.duck_rate_beats = val.clamp(0.25, 4.0),
                        ("duck", "release") => ch.params.duck_release = val.clamp(0.15, 0.95),
                        ("duck", _) => ch.params.duck_mix = val,
                        ("autopan", "rate") => ch.params.autopan_rate_beats = val.clamp(0.25, 8.0),
                        ("autopan", _) => ch.params.autopan_mix = val,
                        ("tremolo", "rate") => ch.params.tremolo_rate_beats = val.clamp(0.125, 4.0),
                        ("tremolo", _) => ch.params.tremolo_mix = val,
                        ("riser", "res") => ch.params.riser_res = val.clamp(0.5, 8.0),
                        ("riser", "style") => ch.params.riser_style = val.round().clamp(0.0, 5.0),
                        ("riser", "pitch") => ch.params.riser_pitch = val.clamp(-24.0, 24.0),
                        ("riser", "range") => ch.params.riser_range = val.clamp(0.0, 48.0),
                        ("riser", _) => ch.params.riser_mix = val,
                        ("lpf", "res") => ch.params.lpf_res = val.clamp(0.5, 8.0),
                        ("lpf", _) => ch.params.lpf_mix = val.clamp(0.0, 1.0),
                        ("hpf", "res") => ch.params.hpf_res = val.clamp(0.5, 8.0),
                        ("hpf", _) => ch.params.hpf_mix = val.clamp(0.0, 1.0),
                        ("shimmer", "beats") => ch.params.shimmer_beats = Some(val.clamp(0.0625, 4.0)),
                        ("shimmer", "feedback") => ch.params.shimmer_feedback = Some(val.clamp(0.0, 0.95)),
                        ("roll", "beats") => ch.params.roll_beats = val.clamp(0.0625, 4.0),
                        ("roll", _) => ch.params.roll_active = val >= 0.5,
                        ("echo", "feedback") => ch.params.echo_feedback = Some(val.clamp(0.0, 0.95)),
                        ("echo", "damping") => ch.params.echo_damping = Some(val.clamp(0.0, 0.95)),
                        ("echo", _) => ch.params.echo_time_beats = Some(val.clamp(0.0625, 4.0)),
                        _ => {}
                    }
                }
            }
            ParamTarget::BusParam { bus, param } => match (bus.as_str(), param.as_str()) {
                ("echo", "time" | "beats") => graph.echo_beats = val.clamp(0.0625, 4.0),
                ("echo", "feedback") => graph.echo_feedback = val.clamp(0.0, 0.95),
                ("echo", "damping") => graph.echo_damping = val.clamp(0.0, 0.95),
                ("reverb", "size") => graph.reverb_size = val.clamp(0.1, 0.96),
                ("reverb", "damping") => graph.reverb_damping = val.clamp(0.0, 0.95),
                ("shimmer", "beats" | "time") => graph.shimmer_beats = val.clamp(0.0625, 4.0),
                ("shimmer", "feedback") => graph.shimmer_feedback = val.clamp(0.0, 0.95),
                _ => {}
            },
            ParamTarget::MasterTempoBpm => {}
        }
    }

    // The filter type is a setting that holds, but the filter is an effect: it runs only while
    // a cutoff curve is between its first and last point. Otherwise, once a sweep ended, the
    // held type would go on filtering at the default cutoff.
    for (deck, ch) in graph.decks.iter_mut() {
        if ch.params.filter_mode == FilterMode::Bypass {
            continue;
        }
        let sweeping = mix.automations.iter().any(|a| {
            matches!(&a.target, ParamTarget::DeckFilter { deck: d, param: FilterParam::CutoffHz } if d == deck)
                && a.spans_sample(sample)
        });
        if !sweeping {
            ch.params.filter_mode = FilterMode::Bypass;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_mix_beats_computes_max_end() {
        let mut mix = CompiledMix::default();
        assert_eq!(total_mix_beats(&mix), 0.0);
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "t1".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 32.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });
        mix.placements.push(TrackPlacement {
            id: 2,
            key: None,
            track_id: "t2".into(),
            deck: "B".into(),
            set_start_beat: 16.0,
            track_cue_in_beat: 0.0,
            duration_beats: 48.0,
            target_bpm: None,
            pitch_mode: PitchMode::VinylWarp,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });
        assert_eq!(total_mix_beats(&mix), 64.0);
    }
    /// Points are contained: after an effect's last point the deck is back to no effect, and
    /// the filter (whose type is a setting) runs only while its cutoff curve is in force.
    #[test]
    fn effects_stop_at_their_last_point_and_the_filter_with_its_cutoff() {
        use mix_types::{AutomationTrack, CurveType, Keyframe, TimelineTime};
        let mut mix = CompiledMix::default(); // 124 BPM, 48 kHz
        let sr = mix.sample_rate;
        let tm = mix.tempo_map.clone();
        let at = |beat: f64| TimelineTime::from_beat(beat, &tm, sr);
        let kf = |beat: f64, value: f64| Keyframe::connected(at(beat), value, CurveType::Linear, None);
        let deck = || "A".to_string();

        let mut mode = AutomationTrack::new(ParamTarget::DeckFilterMode { deck: deck() }, 0.0);
        mode.keyframes = vec![kf(0.0, FilterMode::HighPass as u8 as f64)];
        let mut cutoff =
            AutomationTrack::new(ParamTarget::DeckFilter { deck: deck(), param: FilterParam::CutoffHz }, 1_000.0);
        cutoff.keyframes = vec![kf(4.0, 20.0), kf(8.0, 2_000.0)];
        let mut fader = AutomationTrack::new(ParamTarget::DeckFader { deck: deck() }, 1.0);
        fader.keyframes = vec![kf(4.0, 1.0), kf(8.0, 0.0)];
        mix.automations = vec![mode, cutoff, fader];

        let mut graph = AudioGraph::new(sr, 512, &mix.decks, mix.true_peak_ceiling_db).unwrap();
        let state = |graph: &mut AudioGraph, beat: f64| {
            apply_automations(&mix, at(beat).sample, graph);
            let p = &graph.decks["A"].params;
            // Beat times round to whole samples, so compare the fader to 4 decimals.
            (p.filter_mode, (p.fader * 1e4).round() / 1e4)
        };
        assert_eq!(state(&mut graph, 2.0), (FilterMode::Bypass, 1.0));
        assert_eq!(state(&mut graph, 6.0), (FilterMode::HighPass, 0.5));
        assert_eq!(state(&mut graph, 8.0), (FilterMode::HighPass, 0.0));
        assert_eq!(state(&mut graph, 8.5), (FilterMode::Bypass, 1.0));
    }

    #[test]
    fn songs_playback_lets_go_of_leave_the_shared_cache_too() {
        let song = |n: usize| {
            Arc::new(DecodedAudio {
                info: mix_analysis::FlacInfo {
                    sample_rate: 48_000,
                    channels: 2,
                    bits_per_sample: 24,
                    total_samples: Some(n as u64),
                },
                left: vec![0.0; n],
                right: vec![0.0; n],
            })
        };
        let decoded: HashMap<String, Arc<DecodedAudio>> =
            ["t1", "t2", "t3"].into_iter().map(|id| (id.to_string(), song(1024))).collect();
        let shared: SharedDecodedCache = Arc::new(std::sync::Mutex::new(decoded.clone()));
        let mix = CompiledMix { tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        let mut eng = MixPlaybackEngine::new(mix, decoded, 0.0, None, RenderOptions::default())
            .unwrap()
            .with_shared_decoded(Arc::clone(&shared));

        // A song comes in from the prefetcher: the engine keeps it and room for one more.
        let t4 = song(1024);
        eng.evict_lru_if_needed(1, None);
        eng.decoded_cache.insert("t4".into(), Arc::clone(&t4));
        eng.touch_lru("t4");
        eng.share_decoded("t4", &t4);
        let mut held: Vec<String> = shared.lock().unwrap().keys().cloned().collect();
        held.sort();
        let mut kept: Vec<String> = eng.decoded_cache.keys().cloned().collect();
        kept.sort();
        assert_eq!(held, kept);
        assert_eq!(held.len(), 2, "{held:?}");
        assert!(held.contains(&"t4".to_string()));
    }

    #[test]
    fn solo_mute_click_track_and_live_mix_hot_reload() {
        let sr = 48_000;
        let len = sr as usize * 4;
        let sine: Vec<f32> = (0..len)
            .map(|i| (0.4 * (2.0 * std::f64::consts::PI * 220.0 * i as f64 / sr as f64).sin()) as f32)
            .collect();
        let flac = Arc::new(DecodedAudio {
            info: mix_analysis::FlacInfo {
                sample_rate: sr,
                channels: 2,
                bits_per_sample: 24,
                total_samples: Some(len as u64),
            },
            left: sine.clone(),
            right: sine,
        });
        let mut decoded = HashMap::new();
        decoded.insert("t1".to_string(), flac);

        let mut mix = CompiledMix { tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        mix.tracks.insert(
            "t1".into(),
            mix_types::TrackAsset {
                id: "t1".into(),
                path: std::path::PathBuf::from("mem.flac"),
                title: None,
                artist: None,
                duration_samples: len as u64,
                sample_rate: sr,
                integrated_lufs: -14.0,
                beatgrid: mix_types::BeatGrid {
                    bpm: 120.0,
                    first_downbeat_sec: 0.0,
                    time_signature: (4, 4),
                    key: None,
                    custom_beats_sec: None,
                },
            },
        );
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "t1".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 4.0,
            target_bpm: None,
            pitch_mode: PitchMode::VinylWarp,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });

        let peak_of = |eng: &mut MixPlaybackEngine, blocks: usize| -> f64 {
            let mut peak = 0.0_f64;
            for _ in 0..blocks {
                if let Some((l, _r, n)) = eng.next_block().unwrap() {
                    for &s in &l[..n] {
                        peak = peak.max(s.abs());
                    }
                }
            }
            peak
        };

        // 1) Normal unmuted deck A produces audio; muted_decks=["A"] and solo_deck="B" silence it.
        let mut normal =
            MixPlaybackEngine::new(mix.clone(), decoded.clone(), 0.0, Some(0.5), RenderOptions::default()).unwrap();
        assert!(peak_of(&mut normal, 10) > 0.05, "deck A should produce signal");

        let mut muted = MixPlaybackEngine::new(
            mix.clone(),
            decoded.clone(),
            0.0,
            Some(0.5),
            RenderOptions { muted_decks: vec!["A".into()], ..Default::default() },
        )
        .unwrap();
        assert!(peak_of(&mut muted, 10) < 1e-6, "muted deck A should be silent");

        let mut solo_b = MixPlaybackEngine::new(
            mix.clone(),
            decoded.clone(),
            0.0,
            Some(0.5),
            RenderOptions { solo_deck: Some("B".into()), ..Default::default() },
        )
        .unwrap();
        assert!(peak_of(&mut solo_b, 10) < 1e-6, "soloing deck B should mute deck A");

        // 2) Click track on empty mix still emits periodic metronome pulses.
        let click_mix = CompiledMix { tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        let mut click_eng = MixPlaybackEngine::new(
            click_mix,
            HashMap::new(),
            0.0,
            Some(0.6),
            RenderOptions { click_track: true, ..Default::default() },
        )
        .unwrap();
        assert!(peak_of(&mut click_eng, 20) > 0.01, "click track should be audible");

        // 3) Live mix hot-reload picks up updated automation mid-playback.
        let mut muted_mix = mix.clone();
        muted_mix.automations.push(mix_types::AutomationTrack {
            target: ParamTarget::DeckFader { deck: "A".into() },
            default_value: 0.0,
            keyframes: vec![],
        });
        let shared = Arc::new(std::sync::RwLock::new((0_u64, mix.clone())));
        let mut live_eng = MixPlaybackEngine::new(mix, decoded, 0.0, Some(1.0), RenderOptions::default())
            .unwrap()
            .with_live_mix(0, Arc::clone(&shared));
        assert!(peak_of(&mut live_eng, 10) > 0.05);
        {
            let mut g = shared.write().unwrap();
            g.0 = 1;
            g.1 = muted_mix;
        }
        // Let smoother settle after live reload.
        let _ = peak_of(&mut live_eng, 15);
        assert!(peak_of(&mut live_eng, 10) < 0.01, "live mix reload should mute deck A fader");
    }

    #[test]
    fn beatmatched_decks_and_downbeats_align_to_measures() {
        let sr = 48_000;
        let pulse_track = |bpm: f64, downbeat_sec: f64, beats: usize| -> Arc<DecodedAudio> {
            let total_sec = downbeat_sec + beats as f64 * 60.0 / bpm + 0.5;
            let n = (total_sec * sr as f64).ceil() as usize;
            let mut audio = vec![0.0_f32; n];
            for b in 0..beats {
                let s = ((downbeat_sec + b as f64 * 60.0 / bpm) * sr as f64).round() as usize;
                for k in 0..2400 {
                    if s + k < n {
                        audio[s + k] += (0.6
                            * (-(k as f64) / 400.0).exp()
                            * (2.0 * std::f64::consts::PI * 500.0 * k as f64 / sr as f64).sin())
                            as f32;
                    }
                }
            }
            Arc::new(DecodedAudio {
                info: mix_analysis::FlacInfo {
                    sample_rate: sr,
                    channels: 2,
                    bits_per_sample: 24,
                    total_samples: Some(n as u64),
                },
                left: audio.clone(),
                right: audio,
            })
        };

        // Deck A: 120 BPM with pre-downbeat intro, placed at beat 0 in KeyLock
        // Deck B: 132 BPM with different pre-downbeat, placed mid-block at beat 8.125 (or 8.0) in KeyLock
        let mut decoded = HashMap::new();
        decoded.insert("t1".into(), pulse_track(120.0, 0.35, 32));
        decoded.insert("t2".into(), pulse_track(132.0, 0.20, 24));

        let mut mix = CompiledMix { tempo_map: mix_types::TempoMap::constant(128.0), ..Default::default() };
        for (id, bpm, db) in [("t1", 120.0, 0.35), ("t2", 132.0, 0.20)] {
            let n = decoded[id].left.len() as u64;
            mix.tracks.insert(
                id.into(),
                mix_types::TrackAsset {
                    id: id.into(),
                    path: std::path::PathBuf::from(format!("{id}.flac")),
                    title: None,
                    artist: None,
                    duration_samples: n,
                    sample_rate: sr,
                    integrated_lufs: -14.0,
                    beatgrid: mix_types::BeatGrid {
                        bpm,
                        first_downbeat_sec: db,
                        time_signature: (4, 4),
                        key: None,
                        custom_beats_sec: None,
                    },
                },
            );
        }
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "t1".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 16.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });
        mix.placements.push(TrackPlacement {
            id: 2,
            key: None,
            track_id: "t2".into(),
            deck: "B".into(),
            set_start_beat: 8.125, // intentionally mid-block!
            track_cue_in_beat: 0.0,
            duration_beats: 8.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });

        let render_deck = |solo: &str| -> Vec<f64> {
            let mut eng = MixPlaybackEngine::new(
                mix.clone(),
                decoded.clone(),
                0.0,
                Some(8.0),
                RenderOptions { solo_deck: Some(solo.into()), ..Default::default() },
            )
            .unwrap();
            let mut out = Vec::new();
            while let Some((l, _, n)) = eng.next_block().unwrap() {
                out.extend_from_slice(&l[..n]);
            }
            out
        };

        let out_a = render_deck("A");
        let out_b = render_deck("B");
        let limiter_lookahead = (sr as f64 * 0.005).round() as usize; // 240 samples on master bus

        // Compare true beat onset (first sample > 0.05 inside +/- 30ms window around expected beat)
        let find_onset_near = |buf: &[f64], expected: usize| -> usize {
            let lo = expected.saturating_sub(sr as usize / 33);
            let hi = (expected + sr as usize / 33).min(buf.len());
            (lo..hi).find(|&i| buf[i].abs() > 0.05).unwrap_or_else(|| panic!("no beat onset near sample {expected}"))
        };

        // Measure 1..4 on Deck A (120 BPM stretched to 128 BPM) must align within < 1 ms of beat_to_sample + limiter
        for beat in [0.0, 4.0, 8.0, 12.0] {
            let exp = mix.tempo_map.beat_to_sample(beat, sr).round() as usize + limiter_lookahead;
            let got = find_onset_near(&out_a, exp);
            let err = (got as isize - exp as isize).abs();
            assert!(err < 48, "Deck A beat {beat} misaligned: expected {exp}, got {got} (err={err})");
        }

        // Deck B starting mid-block at 8.125 (132 BPM stretched to 128 BPM) must align to < 1 ms
        for b_off in [0.0, 4.0] {
            let exp = mix.tempo_map.beat_to_sample(8.125 + b_off, sr).round() as usize + limiter_lookahead;
            let got = find_onset_near(&out_b, exp);
            let err = (got as isize - exp as isize).abs();
            assert!(err < 48, "Deck B beat {} misaligned: expected {exp}, got {got} (err={err})", 8.125 + b_off);
        }

        // Rendering only song 2 for a bounce: deck A's song is left out, and with the limiter's
        // lookahead removed the beats sit exactly on the grid, measured from the window's start.
        let start_sec = mix.tempo_map.beat_to_seconds(4.0);
        let bounce = render_placements_aligned_from(&mix, &[2], start_sec, 8.0, decoded.clone(), None).unwrap();
        let start_sample = mix.tempo_map.beat_to_sample(4.0, sr).round() as usize;
        assert_eq!(bounce.left.len(), (8.0 * sr as f64).round() as usize - start_sample);
        let song2_start = mix.tempo_map.beat_to_sample(8.125, sr).round() as usize - start_sample;
        assert!(bounce.left[..song2_start - 48].iter().all(|v| v.abs() < 1e-6), "song 1 must not be in the bounce");
        for b_off in [0.0, 4.0] {
            let exp = mix.tempo_map.beat_to_sample(8.125 + b_off, sr).round() as usize - start_sample;
            let got = find_onset_near(&bounce.left, exp);
            let err = (got as isize - exp as isize).abs();
            assert!(err < 48, "bounced beat {} misaligned: expected {exp}, got {got} (err={err})", 8.125 + b_off);
        }
    }

    #[test]
    fn tempo_ramp_and_live_bpm_updates_preserve_deck_alignment() {
        let sr = 44_100;
        let pulse_track = |bpm: f64, downbeat_sec: f64, beats: usize| -> Arc<DecodedAudio> {
            let total_sec = downbeat_sec + beats as f64 * 60.0 / bpm + 0.5;
            let n = (total_sec * sr as f64).ceil() as usize;
            let mut audio = vec![0.0_f32; n];
            for b in 0..beats {
                let s = ((downbeat_sec + b as f64 * 60.0 / bpm) * sr as f64).round() as usize;
                for k in 0..1200 {
                    if s + k < n {
                        audio[s + k] += (0.6
                            * (-(k as f64) / 250.0).exp()
                            * (2.0 * std::f64::consts::PI * 500.0 * k as f64 / sr as f64).sin())
                            as f32;
                    }
                }
            }
            Arc::new(DecodedAudio {
                info: mix_analysis::FlacInfo {
                    sample_rate: sr,
                    channels: 2,
                    bits_per_sample: 24,
                    total_samples: Some(n as u64),
                },
                left: audio.clone(),
                right: audio,
            })
        };

        let mut decoded = HashMap::new();
        decoded.insert("t1".into(), pulse_track(132.0, 0.25, 96));
        decoded.insert("t2".into(), pulse_track(136.0, 0.50, 96));

        let mut mix = CompiledMix {
            sample_rate: sr,
            tempo_map: mix_types::TempoMap::from_segments(vec![
                mix_types::TempoSegment {
                    start_beat: 0.0,
                    end_beat: Some(16.0),
                    start_bpm: 140.0,
                    end_bpm: 140.0,
                    curve: mix_types::TempoCurveKind::Linear,
                },
                mix_types::TempoSegment {
                    start_beat: 16.0,
                    end_beat: Some(32.0),
                    start_bpm: 140.0,
                    end_bpm: 130.0,
                    curve: mix_types::TempoCurveKind::SCurve,
                },
                mix_types::TempoSegment {
                    start_beat: 32.0,
                    end_beat: None,
                    start_bpm: 130.0,
                    end_bpm: 130.0,
                    curve: mix_types::TempoCurveKind::Linear,
                },
            ])
            .unwrap(),
            ..Default::default()
        };

        for (id, bpm, db) in [("t1", 132.0, 0.25), ("t2", 136.0, 0.50)] {
            mix.tracks.insert(
                id.into(),
                mix_types::TrackAsset {
                    id: id.into(),
                    path: std::path::PathBuf::from(format!("{id}.flac")),
                    title: None,
                    artist: None,
                    duration_samples: decoded[id].left.len() as u64,
                    sample_rate: sr,
                    integrated_lufs: -14.0,
                    beatgrid: mix_types::BeatGrid {
                        bpm,
                        first_downbeat_sec: db,
                        time_signature: (4, 4),
                        key: None,
                        custom_beats_sec: None,
                    },
                },
            );
        }
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "t1".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 64.0,
            target_bpm: Some(140.0),
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });
        mix.placements.push(TrackPlacement {
            id: 2,
            key: None,
            track_id: "t2".into(),
            deck: "B".into(),
            set_start_beat: 16.0,
            track_cue_in_beat: 0.0,
            duration_beats: 48.0,
            target_bpm: Some(130.0),
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });

        let render_deck = |solo: &str| -> Vec<f64> {
            let mut eng = MixPlaybackEngine::new(
                mix.clone(),
                decoded.clone(),
                0.0,
                None,
                RenderOptions { solo_deck: Some(solo.into()), ..Default::default() },
            )
            .unwrap();
            let mut out = Vec::new();
            while let Some((l, _, n)) = eng.next_block().unwrap() {
                out.extend_from_slice(&l[..n]);
            }
            out
        };

        let out_a = render_deck("A");
        let out_b = render_deck("B");
        let limiter_lookahead = (sr as f64 * 0.005).round() as usize;
        let find_onset_near = |buf: &[f64], expected: usize| -> usize {
            let lo = expected.saturating_sub(sr as usize / 20);
            let hi = (expected + sr as usize / 20).min(buf.len());
            (lo..hi).find(|&i| buf[i].abs() > 0.05).unwrap_or_else(|| panic!("no beat onset near sample {expected}"))
        };

        for beat in [0, 16, 24, 32, 48, 60] {
            let exp = mix.tempo_map.beat_to_sample(beat as f64, sr).round() as usize + limiter_lookahead;
            let got_a = find_onset_near(&out_a, exp);
            assert!(
                (got_a as isize - exp as isize).abs() < 260,
                "Deck A beat {beat} drifted: expected {exp}, got {got_a}"
            );
            if beat >= 16 {
                let got_b = find_onset_near(&out_b, exp);
                assert!(
                    (got_b as isize - got_a as isize).abs() < 88,
                    "Decks drifted apart at beat {beat}: A={got_a}, B={got_b}"
                );
            }
        }

        // Live hot-reload invalidates active placements when tempo_map or track BPM changes,
        // keeping already-playing decks synced to the updated timeline.
        let live = Arc::new(std::sync::RwLock::new((1_u64, mix.clone())));
        let mut live_eng = MixPlaybackEngine::new(mix.clone(), decoded, 0.0, None, RenderOptions::default())
            .unwrap()
            .with_live_mix(1, Arc::clone(&live));
        let _ = live_eng.next_block().unwrap();
        assert!(live_eng.active.contains_key(&1));

        let mut updated = mix.clone();
        updated.tempo_map = mix_types::TempoMap::constant(120.0);
        *live.write().unwrap() = (2, updated);
        let _ = live_eng.next_block().unwrap();
        assert_eq!(live_eng.mix_rev, 2);
        // After tempo_map swap, active entry 1 was re-created & re-seeked cleanly.
        assert!(live_eng.active.contains_key(&1));
    }

    #[test]
    fn dedicated_lpf_and_hpf_ramps_filter_rendered_mix_strongly() {
        let sr = 48_000_u32;
        let len = sr as usize * 6; // 12 beats at 120 BPM
        let mut bass_audio = Vec::with_capacity(len);
        let mut treble_audio = Vec::with_capacity(len);
        for i in 0..len {
            let t = i as f64 / sr as f64;
            bass_audio.push((0.45 * (2.0 * std::f64::consts::PI * 70.0 * t).sin()) as f32);
            treble_audio.push((0.45 * (2.0 * std::f64::consts::PI * 5_000.0 * t).sin()) as f32);
        }
        let mk_decoded = |buf: Vec<f32>| {
            Arc::new(DecodedAudio {
                info: mix_analysis::FlacInfo {
                    sample_rate: sr,
                    channels: 2,
                    bits_per_sample: 24,
                    total_samples: Some(len as u64),
                },
                left: buf.clone(),
                right: buf,
            })
        };
        let mut decoded = HashMap::new();
        decoded.insert("bass".into(), mk_decoded(bass_audio));
        decoded.insert("treble".into(), mk_decoded(treble_audio));

        let mut mix =
            CompiledMix { sample_rate: sr, tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        for id in ["bass", "treble"] {
            mix.tracks.insert(
                id.into(),
                mix_types::TrackAsset {
                    id: id.into(),
                    path: std::path::PathBuf::from(format!("{id}.flac")),
                    title: None,
                    artist: None,
                    duration_samples: len as u64,
                    sample_rate: sr,
                    integrated_lufs: -14.0,
                    beatgrid: mix_types::BeatGrid {
                        bpm: 120.0,
                        first_downbeat_sec: 0.0,
                        time_signature: (4, 4),
                        key: None,
                        custom_beats_sec: None,
                    },
                },
            );
        }
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "treble".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 12.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });
        mix.placements.push(TrackPlacement {
            id: 2,
            key: None,
            track_id: "bass".into(),
            deck: "B".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 12.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });

        let tm = mix.tempo_map.clone();
        let mut lpf_track = mix_types::AutomationTrack::new(
            ParamTarget::DeckInsertFx { deck: "A".into(), fx_id: "lpf".into(), param: "mix".into() },
            0.0,
        );
        lpf_track.keyframes = vec![
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(0.0, &tm, sr),
                0.0,
                mix_types::CurveType::Linear,
                None,
            ),
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(4.0, &tm, sr),
                0.85,
                mix_types::CurveType::Linear,
                None,
            ),
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(6.0, &tm, sr),
                0.85,
                mix_types::CurveType::Linear,
                None,
            ),
        ];
        let mut hpf_track = mix_types::AutomationTrack::new(
            ParamTarget::DeckInsertFx { deck: "B".into(), fx_id: "hpf".into(), param: "mix".into() },
            0.0,
        );
        hpf_track.keyframes = vec![
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(0.0, &tm, sr),
                0.0,
                mix_types::CurveType::Linear,
                None,
            ),
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(4.0, &tm, sr),
                0.85,
                mix_types::CurveType::Linear,
                None,
            ),
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(6.0, &tm, sr),
                0.85,
                mix_types::CurveType::Linear,
                None,
            ),
        ];
        mix.automations.push(lpf_track);
        mix.automations.push(hpf_track);

        let render_solo = |deck: &str| {
            let mut eng = MixPlaybackEngine::new(
                mix.clone(),
                decoded.clone(),
                0.0,
                None,
                RenderOptions { solo_deck: Some(deck.into()), ..Default::default() },
            )
            .unwrap();
            let mut out = Vec::new();
            while let Some((l, _, n)) = eng.next_block().unwrap() {
                out.extend_from_slice(&l[..n]);
            }
            out
        };

        let out_a = render_solo("A");
        let out_b = render_solo("B");
        let rms = |s: &[f64]| (s.iter().map(|x| x * x).sum::<f64>() / s.len() as f64).sqrt();

        // Near beat 0 (open) vs beat 5 (85% LPF): 5 kHz treble drops by > 30 dB
        let dry_treble = rms(&out_a[1000..8000]);
        let wet_treble = rms(&out_a[sr as usize * 2..sr as usize * 2 + 12000]);
        assert!(
            wet_treble < dry_treble * 0.02,
            "expected 24 dB/oct LPF kill on 5 kHz: dry={dry_treble}, wet={wet_treble}"
        );

        // Near beat 0 (open) vs beat 5 (85% HPF): 70 Hz bass drops by > 30 dB
        let dry_bass = rms(&out_b[1000..8000]);
        let wet_bass = rms(&out_b[sr as usize * 2..sr as usize * 2 + 12000]);
        assert!(wet_bass < dry_bass * 0.02, "expected 24 dB/oct HPF kill on 70 Hz: dry={dry_bass}, wet={wet_bass}");
    }

    #[test]
    fn stem_isolation_and_unity_residual_mixing() {
        let sr = 44_100;
        let n = sr as usize * 3;
        let mk = |samples: Vec<f32>| -> Arc<DecodedAudio> {
            Arc::new(DecodedAudio {
                info: mix_analysis::FlacInfo {
                    sample_rate: sr,
                    channels: 2,
                    bits_per_sample: 24,
                    total_samples: Some(n as u64),
                },
                left: samples.clone(),
                right: samples,
            })
        };
        let vocals: Vec<f32> =
            (0..n).map(|i| (0.3 * (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / sr as f64).sin()) as f32).collect();
        let drums: Vec<f32> =
            (0..n).map(|i| (0.3 * (2.0 * std::f64::consts::PI * 120.0 * i as f64 / sr as f64).sin()) as f32).collect();
        let zero = vec![0.0_f32; n];
        let orig: Vec<f32> = vocals.iter().zip(&drums).map(|(a, b)| a + b).collect();

        let mut decoded = HashMap::new();
        decoded.insert("t".into(), mk(orig));
        let mut stems = HashMap::new();
        stems.insert("t".into(), [mk(vocals), mk(drums), mk(zero.clone()), mk(zero)]);

        let mut mix =
            CompiledMix { sample_rate: sr, tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        mix.tracks.insert(
            "t".into(),
            mix_types::TrackAsset {
                id: "t".into(),
                path: std::path::PathBuf::from("t.flac"),
                title: None,
                artist: None,
                duration_samples: n as u64,
                sample_rate: sr,
                integrated_lufs: -14.0,
                beatgrid: mix_types::BeatGrid {
                    bpm: 120.0,
                    first_downbeat_sec: 0.0,
                    time_signature: (4, 4),
                    key: None,
                    custom_beats_sec: None,
                },
            },
        );
        mix.placements.push(TrackPlacement {
            id: 1,
            key: None,
            track_id: "t".into(),
            deck: "A".into(),
            set_start_beat: 0.0,
            track_cue_in_beat: 0.0,
            duration_beats: 4.0,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        });

        let tm = mix.tempo_map.clone();
        // Mute drums on beat 0..4, keep vocals at 100%
        let mut mute_drums =
            mix_types::AutomationTrack::new(ParamTarget::DeckStem { deck: "A".into(), stem: StemKind::Drums }, 1.0);
        mute_drums.keyframes = vec![
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(0.0, &tm, sr),
                0.0,
                mix_types::CurveType::Linear,
                None,
            ),
            mix_types::Keyframe::connected(
                mix_types::TimelineTime::from_beat(4.0, &tm, sr),
                0.0,
                mix_types::CurveType::Linear,
                None,
            ),
        ];
        mix.automations.push(mute_drums);

        let mut eng = MixPlaybackEngine::new(
            mix,
            decoded,
            0.0,
            None,
            RenderOptions { solo_deck: Some("A".into()), ..Default::default() },
        )
        .unwrap()
        .with_stems(stems);

        let mut out = Vec::new();
        while let Some((l, _, count)) = eng.next_block().unwrap() {
            out.extend_from_slice(&l[..count]);
        }
        // Check mid-clip (after 8ms smoother settles): 1000Hz vocals energy stays strong, 120Hz drums killed.
        let seg = &out[sr as usize / 2..sr as usize];
        let goertzel = |freq: f64| -> f64 {
            let mut re = 0.0;
            let mut im = 0.0;
            for (i, &s) in seg.iter().enumerate() {
                let ph = 2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64;
                re += s * ph.cos();
                im -= s * ph.sin();
            }
            (re * re + im * im).sqrt() / seg.len() as f64
        };
        assert!(goertzel(1000.0) > 0.05, "vocals should remain intact");
        assert!(goertzel(120.0) < 0.005, "muted drums should be eliminated");
    }

    #[test]
    fn lazy_playback_evicts_lru_tracks_beyond_cache_limit() {
        let tmp = tempfile::Builder::new().prefix("djmix-lru-").tempdir().unwrap();
        let dir = tmp.path();

        let sr = 44_100_u32;
        let len = sr as usize; // 1s = 2 beats at 120 BPM
        let tone = vec![0.2_f64; len];
        let mut mix =
            CompiledMix { sample_rate: sr, tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };

        for idx in 0..4 {
            let id = format!("t{idx}");
            let path = dir.join(format!("{id}.flac"));
            mix_analysis::encode_flac_24bit(&path, sr, &tone, &tone).unwrap();
            mix.tracks.insert(
                id.clone(),
                mix_types::TrackAsset {
                    id: id.clone(),
                    path,
                    title: None,
                    artist: None,
                    duration_samples: len as u64,
                    sample_rate: sr,
                    integrated_lufs: -14.0,
                    beatgrid: mix_types::BeatGrid {
                        bpm: 120.0,
                        first_downbeat_sec: 0.0,
                        time_signature: (4, 4),
                        key: None,
                        custom_beats_sec: None,
                    },
                },
            );
            mix.placements.push(TrackPlacement {
                id: (idx + 1) as u64,
                key: None,
                track_id: id,
                deck: "A".into(),
                set_start_beat: idx as f64 * 2.0,
                track_cue_in_beat: 0.0,
                duration_beats: 2.0,
                target_bpm: None,
                pitch_mode: PitchMode::KeyLock,
                sync_mode: SyncMode::Beatmatched,
                gain_trim_db: 0.0,
                origin: None,
            });
        }

        let mut eng = MixPlaybackEngine::new(
            mix,
            HashMap::new(),
            0.0,
            None,
            RenderOptions { solo_deck: Some("A".into()), ..Default::default() },
        )
        .unwrap()
        .with_max_cached_tracks(2);

        let mut frames = 0usize;
        while let Some((_, _, count)) = eng.next_block().unwrap() {
            frames += count;
            assert!(
                eng.decoded_cache.len() <= 2,
                "resident track count {} exceeded LRU cap 2",
                eng.decoded_cache.len()
            );
        }
        assert_eq!(frames, sr as usize * 4);
    }

    /// Tone tracks `t0..t{n}` of `beats` beats at 120 BPM, written as FLACs in a fresh folder.
    fn tone_mix(tag: &str, n: usize, beats: f64) -> (CompiledMix, tempfile::TempDir) {
        let tmp = tempfile::Builder::new().prefix(&format!("djmix-{tag}-")).tempdir().unwrap();
        let dir = tmp.path();
        let sr = 44_100_u32;
        let len = (beats * 0.5 * sr as f64) as usize;
        let mut mix =
            CompiledMix { sample_rate: sr, tempo_map: mix_types::TempoMap::constant(120.0), ..Default::default() };
        for idx in 0..n {
            let id = format!("t{idx}");
            let path = dir.join(format!("{id}.flac"));
            let amp = 0.1 + 0.05 * idx as f64;
            let tone: Vec<f64> = (0..len).map(|i| amp * (i as f64 * 0.03 * (idx + 1) as f64).sin()).collect();
            mix_analysis::encode_flac_24bit(&path, sr, &tone, &tone).unwrap();
            mix.tracks.insert(
                id.clone(),
                mix_types::TrackAsset {
                    id: id.clone(),
                    path,
                    title: None,
                    artist: None,
                    duration_samples: len as u64,
                    sample_rate: sr,
                    integrated_lufs: -14.0,
                    beatgrid: mix_types::BeatGrid {
                        bpm: 120.0,
                        first_downbeat_sec: 0.0,
                        time_signature: (4, 4),
                        key: None,
                        custom_beats_sec: None,
                    },
                },
            );
        }
        (mix, tmp)
    }

    fn place(id: u64, track: &str, deck: &str, start: f64, dur: f64) -> TrackPlacement {
        TrackPlacement {
            id,
            key: None,
            track_id: track.into(),
            deck: deck.into(),
            set_start_beat: start,
            track_cue_in_beat: 0.0,
            duration_beats: dur,
            target_bpm: None,
            pitch_mode: PitchMode::KeyLock,
            sync_mode: SyncMode::Beatmatched,
            gain_trim_db: 0.0,
            origin: None,
        }
    }

    #[test]
    fn a_playing_song_keeps_playing_when_the_mix_changes_around_it() {
        let (mut mix, _dir) = tone_mix("live_keep", 3, 32.0);
        mix.placements = vec![place(1, "t0", "A", 0.0, 32.0), place(2, "t1", "B", 24.0, 8.0)];
        let live = Arc::new(std::sync::RwLock::new((1_u64, mix.clone())));
        let mut eng = MixPlaybackEngine::new(mix.clone(), HashMap::new(), 0.0, None, RenderOptions::default())
            .unwrap()
            .with_live_mix(1, Arc::clone(&live));
        for _ in 0..8 {
            eng.next_block().unwrap();
        }
        // Mark the playing placement: a re-created one would not carry the mark.
        eng.active.get_mut(&1).unwrap().lufs_gain = 0.123;

        // A song added before it renumbers it, the next song is replaced and starts later, and
        // the playing song now ends later.
        let mut edited = mix.clone();
        edited.placements = vec![
            place(1, "t2", "B", 40.0, 8.0),
            TrackPlacement { duration_beats: 40.0, ..place(2, "t0", "A", 0.0, 32.0) },
        ];
        *live.write().unwrap() = (2, edited.clone());
        eng.next_block().unwrap();
        assert_eq!(eng.active.get(&2).map(|ap| ap.lufs_gain), Some(0.123), "the playing song restarted");
        assert!(!eng.active.contains_key(&1));

        // A tempo change still ahead of the playhead keeps it too.
        let mut later_tempo = edited.clone();
        later_tempo.tempo_map = mix_types::TempoMap::from_segments(vec![
            mix_types::TempoSegment {
                start_beat: 0.0,
                end_beat: Some(16.0),
                start_bpm: 120.0,
                end_bpm: 120.0,
                curve: mix_types::TempoCurveKind::Linear,
            },
            mix_types::TempoSegment {
                start_beat: 16.0,
                end_beat: None,
                start_bpm: 126.0,
                end_bpm: 126.0,
                curve: mix_types::TempoCurveKind::Linear,
            },
        ])
        .unwrap();
        *live.write().unwrap() = (3, later_tempo.clone());
        eng.next_block().unwrap();
        assert_eq!(eng.active.get(&2).map(|ap| ap.lufs_gain), Some(0.123), "a later tempo change restarted it");

        // A tempo change at the playhead re-seeks it.
        let mut now_tempo = later_tempo;
        now_tempo.tempo_map = mix_types::TempoMap::constant(124.0);
        *live.write().unwrap() = (4, now_tempo);
        eng.next_block().unwrap();
        assert_ne!(eng.active.get(&2).map(|ap| ap.lufs_gain), Some(0.123));
    }

    #[test]
    fn stable_placement_key_keeps_playing_song_when_track_id_changes() {
        let (mut mix, _dir) = tone_mix("live_key", 2, 32.0);
        mix.placements = vec![TrackPlacement { key: Some("song:1".into()), ..place(1, "t0", "A", 0.0, 32.0) }];
        let live = Arc::new(std::sync::RwLock::new((1_u64, mix.clone())));
        let mut eng = MixPlaybackEngine::new(mix.clone(), HashMap::new(), 0.0, None, RenderOptions::default())
            .unwrap()
            .with_live_mix(1, Arc::clone(&live));
        for _ in 0..4 {
            eng.next_block().unwrap();
        }
        eng.active.get_mut(&1).unwrap().lufs_gain = 0.456;

        let mut edited = mix.clone();
        let asset = edited.tracks["t0"].clone();
        edited.tracks.insert("t0_renamed".into(), asset);
        edited.placements =
            vec![TrackPlacement { key: Some("song:1".into()), ..place(9, "t0_renamed", "A", 0.0, 32.0) }];
        *live.write().unwrap() = (2, edited);
        eng.next_block().unwrap();
        assert_eq!(eng.active.get(&9).map(|ap| ap.lufs_gain), Some(0.456));
        assert!(!eng.active.contains_key(&1));
    }

    #[test]
    fn upcoming_songs_are_decoded_in_the_background() {
        let (mut mix, _dir) = tone_mix("prefetch", 2, 16.0);
        mix.placements = vec![place(1, "t0", "A", 0.0, 16.0), place(2, "t1", "B", 12.0, 16.0)];
        let render = |prefetch: bool| -> Vec<f64> {
            let mut eng =
                MixPlaybackEngine::new(mix.clone(), HashMap::new(), 0.0, None, RenderOptions::default()).unwrap();
            if prefetch {
                eng = eng.with_prefetch(30.0);
            }
            let mut out = Vec::new();
            let first = eng.next_block().unwrap().unwrap();
            out.extend_from_slice(&first.0[..first.2]);
            if prefetch {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                while !eng.is_prefetched("t1") {
                    assert!(std::time::Instant::now() < deadline, "t1 was never prefetched");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                assert!(!eng.decoded_cache.contains_key("t1"), "decoded before it started");
            }
            while let Some((l, _, n)) = eng.next_block().unwrap() {
                out.extend_from_slice(&l[..n]);
            }
            assert!(eng.decoded_cache.contains_key("t1"));
            out
        };
        let plain = render(false);
        let fetched = render(true);
        assert_eq!(plain.len(), fetched.len());
        assert!(plain.iter().zip(&fetched).all(|(a, b)| a == b), "prefetching changed the audio");
    }

    /// Edits to a setlist ahead of the playhead, compiled to v1 mixes, leave every placement
    /// playing at the playhead matchable and the tempo continuous there.
    #[test]
    fn setlist_edits_ahead_keep_what_is_playing() {
        use mix_set::{JointChoice, Setlist, SongInfo, TransitionStore, compile_setlist};
        let songs: HashMap<String, SongInfo> = [("a", 120.0), ("b", 124.0), ("c", 126.0), ("d", 122.0), ("e", 128.0)]
            .into_iter()
            .map(|(h, bpm)| {
                (
                    h.to_string(),
                    SongInfo {
                        path: std::path::PathBuf::from(format!("/music/{h}.flac")),
                        bpm,
                        downbeat_sec: 0.0,
                        duration_sec: 256.0 * 60.0 / bpm,
                    },
                )
            })
            .collect();
        let store = TransitionStore::in_memory(Vec::new());
        let mut set = Setlist::new("t");
        for h in ["a", "b", "c", "d"] {
            set.insert(usize::MAX, h, &format!("{h}.flac"));
        }
        let mix_of = |set: &Setlist| -> CompiledMix {
            let script = compile_setlist(set, &store, &songs).unwrap().script;
            let ast = mix_dsl::parse_script(&script).unwrap();
            mix_dsl::compile_script(&ast, &HashMap::new()).unwrap()
        };
        let sr = 44_100;
        let old = mix_of(&set);
        let uids: Vec<u64> = set.entries.iter().map(|e| e.uid).collect();

        let mut edits: Vec<(&str, Setlist)> = Vec::new();
        let mut replaced = set.clone();
        replaced.replace(uids[3], "e", "e.flac").unwrap();
        edits.push(("replace the last song", replaced));
        let mut moved = set.clone();
        moved.move_range(uids[3], uids[3], Some(uids[2])).unwrap();
        edits.push(("swap the last two", moved));
        let mut cut = set.clone();
        cut.set_joint(uids[2], JointChoice::Auto).unwrap();
        cut.entries[3].bpm = Some(130.0);
        edits.push(("retempo the last song", cut));

        // During song a, and during the a→b transition (both playing).
        let b_start = old.placements[1].set_start_beat;
        for playhead in [100.0, b_start + 4.0] {
            let cursor = old.tempo_map.beat_to_sample(playhead, sr).round() as u64;
            for (what, edited) in &edits {
                let new = mix_of(edited);
                assert!(
                    tempo_continues(&old.tempo_map, &new.tempo_map, cursor, sr),
                    "{what} at {playhead}: tempo jumps"
                );
                for p in old
                    .placements
                    .iter()
                    .filter(|p| p.set_start_beat <= playhead && playhead < p.set_start_beat + p.duration_beats)
                {
                    assert!(
                        new.placements.iter().any(|n| plays_the_same(p, n)),
                        "{what} at {playhead}: {} would restart",
                        p.track_id
                    );
                }
            }
        }
    }

    #[test]
    fn a_loop_entered_partway_wraps_back_to_its_start() {
        let (mut mix, _dir) = tone_mix("loop_start", 1, 16.0);
        mix.placements = vec![place(1, "t0", "A", 0.0, 16.0)];
        // Loop 1 s – 3 s, starting playback at 2 s.
        let mut eng = MixPlaybackEngine::new(mix.clone(), HashMap::new(), 2.0, Some(3.0), RenderOptions::default())
            .unwrap()
            .with_loop_start(1.0);
        assert_eq!(eng.total_samples(), 88_200);
        assert_eq!(eng.start_offset_samples(), 44_100);
        let mut played = 0;
        while let Some((_, _, n)) = eng.next_block().unwrap() {
            played += n;
        }
        assert_eq!(played, 44_100, "plays from 2 s to the end");
        eng.reset_to_start();
        let mut fresh = MixPlaybackEngine::new(mix, HashMap::new(), 1.0, Some(3.0), RenderOptions::default()).unwrap();
        let (a, _, _) = eng.next_block().unwrap().unwrap();
        let a = a.to_vec();
        let (b, _, _) = fresh.next_block().unwrap().unwrap();
        // After the limiter's 5 ms look-ahead (220 samples) + ~5 ms EQ LR4 settling (deck DSP stays
        // uninterrupted across the wrap per AUD-15), both converge to the 1 s waveform.
        let skip = 460;
        let (max_idx, max_diff) = a[skip..]
            .iter()
            .zip(&b[skip..])
            .enumerate()
            .map(|(i, (x, y))| (skip + i, (x - y).abs()))
            .max_by(|u, v| u.1.total_cmp(&v.1))
            .unwrap();
        assert!(max_diff < 2e-3, "after the wrap it should play from 1 s cleanly (max_diff={max_diff} at {max_idx})");
    }

    #[test]
    fn nonblocking_prefetch_and_missing_sources_stay_nonfatal_and_silent() {
        let (mut mix, _dir) = tone_mix("nonblock", 1, 8.0);
        // Point t1 to a missing file to verify silent fallback + warning (`AUD-3`).
        mix.tracks.insert(
            "missing".into(),
            mix_types::TrackAsset {
                id: "missing".into(),
                path: std::path::PathBuf::from("/nonexistent/missing_track.flac"),
                title: None,
                artist: None,
                duration_samples: 44_100 * 4,
                sample_rate: 44_100,
                integrated_lufs: -14.0,
                beatgrid: mix_types::BeatGrid {
                    bpm: 120.0,
                    first_downbeat_sec: 0.0,
                    time_signature: (4, 4),
                    key: None,
                    custom_beats_sec: None,
                },
            },
        );
        mix.placements = vec![place(1, "t0", "A", 0.0, 4.0), place(2, "missing", "B", 2.0, 4.0)];

        let mut eng = MixPlaybackEngine::new(mix, HashMap::new(), 0.0, Some(3.0), RenderOptions::default())
            .unwrap()
            .with_prefetch(10.0)
            .with_nonblocking_prefetch(true)
            .with_silent_missing_sources(true);

        // First block must not block on decoding `t0`: returns finite zeros immediately.
        let (l0, _, n0) = eng.next_block().unwrap().unwrap();
        assert_eq!(n0, 512);
        assert!(l0.iter().all(|s| s.is_finite() && s.abs() < 1e-12));

        // Wait until `t0` finishes background decode, then pull further blocks and verify audio plays
        // cleanly alongside silent missing track `missing` + recorded warning.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !eng.is_prefetched("t0") {
            assert!(std::time::Instant::now() < deadline, "t0 did not finish prefetch");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut peak = 0.0_f64;
        while let Some((l, _, n)) = eng.next_block().unwrap() {
            for &s in &l[..n] {
                assert!(s.is_finite());
                peak = peak.max(s.abs());
            }
        }
        assert!(peak > 0.03, "expected prefetched audio after load, got peak={peak}");
        let warnings = eng.drain_warnings();
        assert!(warnings.iter().any(|w| w.contains("missing")), "expected warning for missing track, got {warnings:?}");
    }

    /// Writes a stem cache entry for `song` whose four stem files are not FLAC (`AUD-20`).
    fn plant_unreadable_stems(cache_root: &std::path::Path, song: &std::path::Path) -> StemCache {
        let sc = StemCache::new(cache_root).unwrap();
        let hash = fingerprint_file(song).unwrap();
        let dir = sc.entry_dir(&hash).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let meta = mix_stems::CachedStemMetadata {
            content_hash: hash.clone(),
            model: "test".into(),
            provider: mix_stems::ExecutionProviderKind::CpuSimd,
            sample_rate: 44_100,
            frames: 1,
            elapsed_ms: 0,
        };
        std::fs::write(dir.join("stems.json"), serde_json::to_string(&meta).unwrap()).unwrap();
        for stem in StemKind::ALL {
            std::fs::write(dir.join(format!("{}.flac", stem.as_str())), b"not a flac").unwrap();
        }
        assert!(sc.get_cached(&hash).is_some());
        sc
    }

    /// A song with stem lanes whose stem cache is unreadable plays its full mix (not silence),
    /// with a warning and a report to the library (`AUD-20`).
    #[test]
    fn unreadable_stems_play_the_full_mix_and_are_reported() {
        let (mut mix, dir) = tone_mix("bad_stems", 1, 8.0);
        mix.placements = vec![place(1, "t0", "A", 0.0, 8.0)];
        let mut lane =
            mix_types::AutomationTrack::new(ParamTarget::DeckStem { deck: "A".into(), stem: StemKind::Vocals }, 1.0);
        lane.keyframes.push(mix_types::Keyframe {
            time: mix_types::TimelineTime { beat: 0.0, sample: 0 },
            value: 0.0,
            curve: mix_types::CurveType::Linear,
            origin: None,
            connect_prev: false,
            connect_next: false,
        });
        mix.automations.push(lane);
        let song = mix.tracks["t0"].path.clone();
        let sc = plant_unreadable_stems(&dir.path().join("cache"), &song);

        for nonblocking in [false, true] {
            let reported: Arc<std::sync::Mutex<Vec<(std::path::PathBuf, String)>>> = Arc::default();
            let sink = Arc::clone(&reported);
            let hook: StemFailureHook = Arc::new(move |p: &std::path::Path, e: &str| {
                sink.lock().unwrap().push((p.to_path_buf(), e.to_string()));
            });
            let mut eng = MixPlaybackEngine::new(mix.clone(), HashMap::new(), 0.0, None, RenderOptions::default())
                .unwrap()
                .with_stem_cache(sc.clone())
                .with_stem_failure_hook(Some(hook))
                .with_silent_missing_sources(true);
            if nonblocking {
                eng = eng.with_prefetch(30.0).with_nonblocking_prefetch(true);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                while !eng.is_prefetched("t0") {
                    eng.update_prefetch();
                    assert!(std::time::Instant::now() < deadline, "t0 was never prefetched");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            let mut peak = 0.0_f64;
            while let Some((l, _, n)) = eng.next_block().unwrap() {
                peak = l[..n].iter().fold(peak, |m, s| m.max(s.abs()));
            }
            assert!(peak > 0.05, "nonblocking={nonblocking}: the song went silent (peak {peak})");
            let warnings = eng.drain_warnings();
            assert!(warnings.iter().any(|w| w.contains("stems unavailable")), "{warnings:?}");
            let reported = reported.lock().unwrap();
            assert!(reported.iter().any(|(p, _)| *p == song), "not reported: {reported:?}");
        }
    }

    #[test]
    fn byte_budget_and_stem_need_predicate_work() {
        let (mut mix, _dir) = tone_mix("bytes", 3, 4.0);
        mix.placements =
            vec![place(1, "t0", "A", 0.0, 1.5), place(2, "t1", "A", 2.0, 2.0), place(3, "t2", "B", 2.5, 1.5)];
        assert!(!mix_needs_stems_for_track(&mix, "t0"));
        let mut stem_auto =
            mix_types::AutomationTrack::new(ParamTarget::DeckStem { deck: "B".into(), stem: StemKind::Vocals }, 1.0);
        stem_auto.keyframes.push(mix_types::Keyframe {
            time: mix_types::TimelineTime { beat: 2.0, sample: 44_100 },
            value: 0.0,
            curve: mix_types::CurveType::Linear,
            origin: None,
            connect_prev: false,
            connect_next: false,
        });
        mix.automations.push(stem_auto);
        assert!(!mix_needs_stems_for_track(&mix, "t0"));
        assert!(mix_needs_stems_for_track(&mix, "t2"));

        // Small byte budget evicts finished `t0` when `t2` enters at beat 2.5 (`705 KB` per track).
        let mut eng = MixPlaybackEngine::new(mix, HashMap::new(), 0.0, None, RenderOptions::default())
            .unwrap()
            .with_max_cached_tracks(8)
            .with_max_cache_bytes(1_500_000);
        while let Some((_, _, _)) = eng.next_block().unwrap() {}
        assert!(eng.decoded_cache.len() <= 2, "expected byte budget eviction, got {}", eng.decoded_cache.len());
    }
}
