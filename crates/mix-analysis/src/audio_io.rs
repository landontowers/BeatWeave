use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use mix_types::MixError;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTag, StandardVisualKey};

use crate::flac_io::{FlacInfo, FlacMetadata, FlacPicture};

/// All audio file extensions accepted as track/clip inputs.
pub const SUPPORTED_INPUT_EXTENSIONS: &[&str] =
    &["flac", "wav", "wave", "mp3", "m4a", "aac", "alac", "ogg", "oga", "aiff", "aif", "aifc", "caf", "mka", "webm"];

pub fn is_supported_audio_path(path: &Path) -> bool {
    path.is_file()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| SUPPORTED_INPUT_EXTENSIONS.iter().any(|&s| ext.eq_ignore_ascii_case(s)))
}

pub fn is_flac_extension(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("flac"))
}

/// Export formats supported by DjMixScripter (strictly FLAC or MP3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Flac,
    Mp3,
}

impl ExportFormat {
    pub fn parse(s: &str) -> Result<Self, MixError> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "flac" => Ok(Self::Flac),
            "mp3" => Ok(Self::Mp3),
            other => Err(MixError::DspInit(format!("unsupported export format `{other}` (expected `flac` or `mp3`)"))),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    pub fn cue_file_type(self) -> &'static str {
        match self {
            Self::Flac => "WAVE",
            Self::Mp3 => "MP3",
        }
    }
}

struct ProbedAudio {
    format: Box<dyn FormatReader>,
    track_id: u32,
    codec_params: symphonia::core::codecs::audio::AudioCodecParameters,
    info: FlacInfo,
}

fn open_symphonia(path: &Path) -> Result<ProbedAudio, MixError> {
    let file = File::open(path).map_err(|e| MixError::DspInit(format!("failed to open {}: {e}", path.display())))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| MixError::DspInit(format!("failed to open audio {}: {e}", path.display())))?;

    let track = format
        .tracks()
        .iter()
        .find(|t| matches!(t.codec_params.as_ref().and_then(|p| p.audio()), Some(a) if a.sample_rate.is_some()))
        .ok_or_else(|| MixError::DspInit(format!("no playable audio track in {}", path.display())))?;

    let track_id = track.id;
    let total_samples = track.num_frames;
    let audio = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| MixError::DspInit(format!("no audio parameters in {}", path.display())))?
        .clone();

    let sample_rate = audio.sample_rate.unwrap_or(44_100);
    let channels = audio.channels.as_ref().map(|c| c.count() as u32).unwrap_or(2).max(1);
    let bits_per_sample = audio.bits_per_coded_sample.unwrap_or(16);

    let info = FlacInfo { sample_rate, channels, bits_per_sample, total_samples };
    Ok(ProbedAudio { format, track_id, codec_params: audio, info })
}

pub fn read_symphonia_info(path: &Path) -> Result<FlacInfo, MixError> {
    Ok(open_symphonia(path)?.info)
}

pub fn read_symphonia_metadata(path: &Path) -> Result<FlacMetadata, MixError> {
    let mut probed = open_symphonia(path)?;
    let duration_sec = probed
        .info
        .total_samples
        .filter(|_| probed.info.sample_rate > 0)
        .map(|s| s as f64 / probed.info.sample_rate as f64);
    let mut title = None;
    let mut artist = None;

    let meta = probed.format.metadata();
    if let Some(rev) = meta.current() {
        for tag in &rev.media.tags {
            match &tag.std {
                Some(StandardTag::TrackTitle(v)) if title.is_none() => {
                    let t = v.trim();
                    if !t.is_empty() {
                        title = Some(t.to_string());
                    }
                }
                Some(StandardTag::Artist(v)) if artist.is_none() => {
                    let a = v.trim();
                    if !a.is_empty() {
                        artist = Some(a.to_string());
                    }
                }
                _ => {
                    let k = tag.raw.key.as_str();
                    let val = tag.raw.value.to_string();
                    let trimmed = val.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if k.eq_ignore_ascii_case("TITLE") && title.is_none() {
                        title = Some(trimmed.to_string());
                    } else if k.eq_ignore_ascii_case("ARTIST") && artist.is_none() {
                        artist = Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    Ok(FlacMetadata { info: probed.info, duration_sec, title, artist })
}

pub fn read_symphonia_picture(path: &Path) -> Result<Option<FlacPicture>, MixError> {
    let mut probed = open_symphonia(path)?;
    let meta = probed.format.metadata();
    let Some(rev) = meta.current() else {
        return Ok(None);
    };
    let mut first: Option<FlacPicture> = None;
    for vis in &rev.media.visuals {
        if vis.data.is_empty() {
            continue;
        }
        let mime = vis.media_type.clone().unwrap_or_else(|| "image/jpeg".to_string());
        let pic = FlacPicture { mime, data: vis.data.to_vec() };
        if vis.usage == Some(StandardVisualKey::FrontCover) {
            return Ok(Some(pic));
        }
        first.get_or_insert(pic);
    }
    Ok(first)
}

pub fn decode_symphonia_stereo<T>(
    path: &Path,
    cancel: Option<&AtomicBool>,
    convert: impl Fn(f64) -> T,
    max_frames: usize,
) -> Result<(FlacInfo, Vec<T>, Vec<T>), MixError> {
    let mut probed = open_symphonia(path)?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&probed.codec_params, &AudioDecoderOptions::default())
        .map_err(|e| MixError::DspInit(format!("unsupported codec in {}: {e}", path.display())))?;

    let expected = probed.info.total_samples.map(|s| (s as usize).min(max_frames)).unwrap_or(0);
    let mut left = Vec::with_capacity(expected);
    let mut right = Vec::with_capacity(expected);
    let mut planar: Vec<Vec<f64>> = Vec::new();
    let mut decoded_frames = 0usize;

    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MixError::DspProcess("cancelled".into()));
        }
        let packet = match probed.format.next_packet() {
            Ok(Some(pkt)) => pkt,
            Ok(None) => break,
            Err(SymphoniaError::IoError(ref e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => return Err(MixError::DspProcess(format!("audio read error: {e}"))),
        };
        if packet.track_id != probed.track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(MixError::DspProcess(format!("audio decode error: {e}"))),
        };
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }
        if decoded_frames.saturating_add(frames) > max_frames {
            return Err(MixError::DspProcess(format!(
                "audio file {} exceeds decode cap ({} frames)",
                path.display(),
                max_frames
            )));
        }
        decoded.copy_to_vecs_planar(&mut planar);
        if planar.is_empty() {
            continue;
        }
        if planar.len() == 1 {
            for &v in &planar[0][..frames] {
                left.push(convert(v));
                right.push(convert(v));
            }
        } else {
            for (&l, &r) in planar[0][..frames].iter().zip(&planar[1][..frames]) {
                left.push(convert(l));
                right.push(convert(r));
            }
        }
        decoded_frames += frames;
    }

    let mut info = probed.info;
    if info.total_samples.is_none() {
        info.total_samples = Some(decoded_frames as u64);
    }
    let _ = TrackType::Audio;
    Ok((info, left, right))
}

pub struct SymphoniaStreamReader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    info: FlacInfo,
    pending_l: Vec<f64>,
    pending_r: Vec<f64>,
    pending_pos: usize,
    planar: Vec<Vec<f64>>,
    eof: bool,
}

impl SymphoniaStreamReader {
    pub fn open(path: &Path) -> Result<Self, MixError> {
        let probed = open_symphonia(path)?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&probed.codec_params, &AudioDecoderOptions::default())
            .map_err(|e| MixError::DspInit(format!("unsupported codec in {}: {e}", path.display())))?;
        Ok(Self {
            format: probed.format,
            decoder,
            track_id: probed.track_id,
            info: probed.info,
            pending_l: Vec::new(),
            pending_r: Vec::new(),
            pending_pos: 0,
            planar: Vec::new(),
            eof: false,
        })
    }

    pub fn info(&self) -> FlacInfo {
        self.info
    }

    pub fn read_frames(&mut self, out_l: &mut [f64], out_r: &mut [f64]) -> Result<usize, MixError> {
        let want = out_l.len().min(out_r.len());
        let mut written = 0;

        while written < want {
            if self.pending_pos < self.pending_l.len() {
                let avail = self.pending_l.len() - self.pending_pos;
                let take = avail.min(want - written);
                out_l[written..written + take]
                    .copy_from_slice(&self.pending_l[self.pending_pos..self.pending_pos + take]);
                out_r[written..written + take]
                    .copy_from_slice(&self.pending_r[self.pending_pos..self.pending_pos + take]);
                self.pending_pos += take;
                written += take;
                continue;
            }
            if self.eof {
                break;
            }
            self.decode_next_packet()?;
        }

        if written < want {
            out_l[written..want].fill(0.0);
            out_r[written..want].fill(0.0);
        }
        Ok(written)
    }

    fn decode_next_packet(&mut self) -> Result<(), MixError> {
        self.pending_l.clear();
        self.pending_r.clear();
        self.pending_pos = 0;

        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) => {
                    self.eof = true;
                    return Ok(());
                }
                Err(SymphoniaError::IoError(ref e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.eof = true;
                    return Ok(());
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => return Err(MixError::DspProcess(format!("audio read error: {e}"))),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(e) => return Err(MixError::DspProcess(format!("audio decode error: {e}"))),
            };
            let frames = decoded.frames();
            if frames == 0 {
                continue;
            }
            decoded.copy_to_vecs_planar(&mut self.planar);
            if self.planar.is_empty() {
                continue;
            }
            if self.planar.len() == 1 {
                self.pending_l.extend_from_slice(&self.planar[0][..frames]);
                self.pending_r.extend_from_slice(&self.planar[0][..frames]);
            } else {
                self.pending_l.extend_from_slice(&self.planar[0][..frames]);
                self.pending_r.extend_from_slice(&self.planar[1][..frames]);
            }
            return Ok(());
        }
    }
}

/// Streams stereo `f64` blocks into a 320 kbps MP3 file atomically via a `.part` temp file.
pub fn encode_mp3_320_streaming(
    path: &Path,
    sample_rate: u32,
    mut next: impl FnMut(&mut Vec<f64>, &mut Vec<f64>) -> Result<bool, MixError>,
) -> Result<(), MixError> {
    use mp3lame_encoder::{Bitrate, Builder, DualPcm, FlushNoGap, Quality};

    let mut builder =
        Builder::new().ok_or_else(|| MixError::DspInit("failed to initialize LAME MP3 encoder".into()))?;
    builder.set_num_channels(2).map_err(|e| MixError::DspInit(format!("MP3 channels: {e}")))?;
    builder.set_sample_rate(sample_rate).map_err(|e| MixError::DspInit(format!("MP3 sample rate: {e}")))?;
    builder.set_brate(Bitrate::Kbps320).map_err(|e| MixError::DspInit(format!("MP3 bitrate: {e}")))?;
    builder.set_quality(Quality::Best).map_err(|e| MixError::DspInit(format!("MP3 quality: {e}")))?;

    let mut encoder = builder.build().map_err(|e| MixError::DspInit(format!("MP3 encoder build: {e}")))?;

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_path = {
        let mut s = path.as_os_str().to_os_string();
        s.push(".part");
        std::path::PathBuf::from(s)
    };
    let mut writer = BufWriter::new(File::create(&tmp_path)?);
    let (mut left, mut right, mut mp3_out) = (Vec::new(), Vec::new(), Vec::new());

    let res = (|| -> Result<(), MixError> {
        loop {
            left.clear();
            right.clear();
            let more = next(&mut left, &mut right)?;
            if left.len() != right.len() {
                return Err(MixError::DspProcess("left and right channel lengths must match for MP3 encode".into()));
            }
            if !left.is_empty() {
                mp3_out.clear();
                mp3_out.reserve(mp3lame_encoder::max_required_buffer_size(left.len()).max(7200));
                encoder
                    .encode_to_vec(DualPcm { left: &left, right: &right }, &mut mp3_out)
                    .map_err(|e| MixError::DspProcess(format!("MP3 encode error: {e}")))?;
                writer.write_all(&mp3_out)?;
            }
            if !more {
                break;
            }
        }
        mp3_out.clear();
        mp3_out.reserve(7200);
        encoder
            .flush_to_vec::<FlushNoGap>(&mut mp3_out)
            .map_err(|e| MixError::DspProcess(format!("MP3 flush error: {e}")))?;
        writer.write_all(&mp3_out)?;
        writer.flush()?;
        Ok(())
    })();

    drop(writer);
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return res;
    }
    std::fs::rename(&tmp_path, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flac_io::{StreamingFlacReader, decode_flac_stereo, read_flac_info};

    #[test]
    fn mp3_encode_and_symphonia_decode_wav_and_mp3_work() {
        let tmp = tempfile::Builder::new().prefix("djmix-audio-io-").tempdir().unwrap();
        let dir = tmp.path();
        let n = 44_100;
        let left: Vec<f64> = (0..n).map(|i| (i as f64 * 0.02).sin() * 0.4).collect();
        let right: Vec<f64> = (0..n).map(|i| (i as f64 * 0.025).cos() * 0.4).collect();

        // 1. Encode MP3 and decode it back via Symphonia (both whole and streaming).
        let mp3_path = dir.join("test.mp3");
        let mut sent = false;
        encode_mp3_320_streaming(&mp3_path, 44_100, |l, r| {
            if sent {
                return Ok(false);
            }
            sent = true;
            l.extend_from_slice(&left);
            r.extend_from_slice(&right);
            Ok(true)
        })
        .unwrap();
        let mp3_info = read_flac_info(&mp3_path).unwrap();
        assert_eq!(mp3_info.sample_rate, 44_100);
        let decoded_mp3 = decode_flac_stereo(&mp3_path).unwrap();
        assert!(decoded_mp3.left.len() >= n - 2048);

        let mut sr = StreamingFlacReader::open(&mp3_path).unwrap();
        let mut sl = vec![0.0; 1024];
        let mut sr_buf = vec![0.0; 1024];
        let got = sr.read_frames(&mut sl, &mut sr_buf).unwrap();
        assert_eq!(got, 1024);

        // 2. Write a minimal 16-bit PCM WAV and decode it via Symphonia.
        let wav_path = dir.join("test.wav");
        let mut wav = Vec::new();
        let data_bytes = (n * 4) as u32;
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
        wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
        wav.extend_from_slice(&44_100u32.to_le_bytes());
        wav.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        for (&l, &r) in left.iter().zip(&right) {
            wav.extend_from_slice(&((l * 32767.0) as i16).to_le_bytes());
            wav.extend_from_slice(&((r * 32767.0) as i16).to_le_bytes());
        }
        std::fs::write(&wav_path, wav).unwrap();
        let decoded_wav = decode_flac_stereo(&wav_path).unwrap();
        assert_eq!((decoded_wav.info.sample_rate, decoded_wav.left.len()), (44_100, n));
    }
}
