use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use mix_types::MixError;

/// Metadata extracted from a FLAC stream header without full decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlacInfo {
    pub sample_rate: u32,
    pub channels: u32,
    pub bits_per_sample: u32,
    pub total_samples: Option<u64>,
}

/// Decoded stereo `f64` audio in `[-1.0, 1.0]`.
#[derive(Debug, Clone)]
pub struct DecodedFlac {
    pub info: FlacInfo,
    pub left: Vec<f64>,
    pub right: Vec<f64>,
}

/// Header and Vorbis comment metadata extracted without decoding audio samples.
#[derive(Debug, Clone, PartialEq)]
pub struct FlacMetadata {
    pub info: FlacInfo,
    pub duration_sec: Option<f64>,
    pub title: Option<String>,
    pub artist: Option<String>,
}

pub fn read_flac_info(path: &Path) -> Result<FlacInfo, MixError> {
    let reader = claxon::FlacReader::open(path)
        .map_err(|e| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display())))?;
    let si = reader.streaminfo();
    Ok(FlacInfo {
        sample_rate: si.sample_rate,
        channels: si.channels,
        bits_per_sample: si.bits_per_sample,
        total_samples: si.samples,
    })
}

/// Reads stream duration and optional `TITLE`/`ARTIST` tags from a FLAC header without decoding.
pub fn read_flac_metadata(path: &Path) -> Result<FlacMetadata, MixError> {
    let reader = claxon::FlacReader::open(path)
        .map_err(|e| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display())))?;
    let si = reader.streaminfo();
    let info = FlacInfo {
        sample_rate: si.sample_rate,
        channels: si.channels,
        bits_per_sample: si.bits_per_sample,
        total_samples: si.samples,
    };
    let duration_sec = si
        .samples
        .filter(|_| si.sample_rate > 0)
        .map(|s| s as f64 / si.sample_rate as f64);
    let mut title = None;
    let mut artist = None;
    for (k, v) in reader.tags() {
        let trimmed = v.trim();
        if trimmed.is_empty() {
            continue;
        }
        if k.eq_ignore_ascii_case("TITLE") && title.is_none() {
            title = Some(trimmed.to_string());
        } else if k.eq_ignore_ascii_case("ARTIST") && artist.is_none() {
            artist = Some(trimmed.to_string());
        }
    }
    Ok(FlacMetadata {
        info,
        duration_sec,
        title,
        artist,
    })
}

/// A picture embedded in a FLAC file (album art).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacPicture {
    /// As the file states it, e.g. `image/jpeg`.
    pub mime: String,
    pub data: Vec<u8>,
}

/// Reads the embedded front cover (picture type 3), else the first embedded picture, from the
/// FLAC metadata blocks. Stops at the last metadata block, so no audio is read.
pub fn read_flac_picture(path: &Path) -> Result<Option<FlacPicture>, MixError> {
    use std::io::{Read, Seek, SeekFrom};
    let fail = |e: std::io::Error| MixError::DspInit(format!("failed to read FLAC {}: {e}", path.display()));
    let mut f = BufReader::new(File::open(path).map_err(fail)?);
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).map_err(fail)?;
    if &magic != b"fLaC" {
        return Err(MixError::DspInit(format!("{} is not a FLAC file", path.display())));
    }
    let mut first: Option<FlacPicture> = None;
    loop {
        let mut head = [0u8; 4];
        f.read_exact(&mut head).map_err(fail)?;
        let last = head[0] & 0x80 != 0;
        let kind = head[0] & 0x7f;
        let len = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        if kind == 6 {
            let mut block = vec![0u8; len];
            f.read_exact(&mut block).map_err(fail)?;
            if let Some((picture_type, pic)) = parse_picture_block(&block) {
                if picture_type == 3 {
                    return Ok(Some(pic));
                }
                first.get_or_insert(pic);
            }
        } else {
            f.seek(SeekFrom::Current(len as i64)).map_err(fail)?;
        }
        if last || kind == 127 {
            return Ok(first);
        }
    }
}

/// `(picture type, picture)` from a PICTURE metadata block's body.
fn parse_picture_block(b: &[u8]) -> Option<(u32, FlacPicture)> {
    let mut at = 0usize;
    let u32_at = |at: &mut usize| -> Option<u32> {
        let v = u32::from_be_bytes(b.get(*at..*at + 4)?.try_into().ok()?);
        *at += 4;
        Some(v)
    };
    let picture_type = u32_at(&mut at)?;
    let mime_len = u32_at(&mut at)? as usize;
    let mime = String::from_utf8_lossy(b.get(at..at + mime_len)?).into_owned();
    at += mime_len;
    let desc_len = u32_at(&mut at)? as usize;
    at += desc_len;
    at += 16; // width, height, colour depth, colours used
    let data_len = u32_at(&mut at)? as usize;
    let data = b.get(at..at + data_len)?.to_vec();
    if data.is_empty() {
        return None;
    }
    Some((picture_type, FlacPicture { mime, data }))
}

pub fn decode_flac_stereo(path: &Path) -> Result<DecodedFlac, MixError> {
    let mut reader = claxon::FlacReader::open(path)
        .map_err(|e| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display())))?;
    let si = reader.streaminfo();
    let info = FlacInfo {
        sample_rate: si.sample_rate,
        channels: si.channels,
        bits_per_sample: si.bits_per_sample,
        total_samples: si.samples,
    };

    let scale = 1.0 / (1_u64 << (si.bits_per_sample.saturating_sub(1))) as f64;
    let channels = si.channels as usize;
    let est_frames = si.samples.unwrap_or(0) as usize;
    let mut left = Vec::with_capacity(est_frames);
    let mut right = Vec::with_capacity(est_frames);

    if channels == 1 {
        for sample in reader.samples() {
            let s = sample.map_err(|e| MixError::DspProcess(format!("FLAC decode error: {e}")))?;
            let v = s as f64 * scale;
            left.push(v);
            right.push(v);
        }
    } else if channels >= 2 {
        let mut samples_iter = reader.samples();
        loop {
            let Some(first) = samples_iter.next() else {
                break;
            };
            let l = first.map_err(|e| MixError::DspProcess(format!("FLAC decode error: {e}")))?;
            let r = samples_iter
                .next()
                .ok_or_else(|| MixError::DspProcess("truncated stereo frame in FLAC".into()))?
                .map_err(|e| MixError::DspProcess(format!("FLAC decode error: {e}")))?;

            // Skip extra channels if surround
            for _ in 2..channels {
                let _ = samples_iter
                    .next()
                    .transpose()
                    .map_err(|e| MixError::DspProcess(format!("FLAC decode error: {e}")))?;
            }

            left.push(l as f64 * scale);
            right.push(r as f64 * scale);
        }
    } else {
        return Err(MixError::DspInit("FLAC has 0 channels".into()));
    }

    Ok(DecodedFlac { info, left, right })
}

/// Encodes stereo `f64` samples (`[-1.0, 1.0]`) to a 24-bit lossless FLAC file.
pub fn encode_flac_24bit(
    path: &Path,
    sample_rate: u32,
    left: &[f64],
    right: &[f64],
) -> Result<(), MixError> {
    if left.len() != right.len() {
        return Err(MixError::DspProcess(
            "left and right channel lengths must match for FLAC encode".into(),
        ));
    }
    let mut given = false;
    encode_flac_24bit_streaming(path, sample_rate, Some(left.len() as u64), |l, r| {
        if given {
            return Ok(false);
        }
        given = true;
        l.extend_from_slice(left);
        r.extend_from_slice(right);
        Ok(true)
    })
}

/// A libFLAC stream encoder, deleted (and its seek table freed) when dropped.
struct FlacEncoder {
    enc: *mut libflac_sys::FLAC__StreamEncoder,
    seek_table: *mut libflac_sys::FLAC__StreamMetadata,
}

impl Drop for FlacEncoder {
    fn drop(&mut self) {
        // SAFETY: both were made by libFLAC and are freed once, here; deleting an encoder that
        // was not finished finishes it first.
        unsafe {
            libflac_sys::FLAC__stream_encoder_delete(self.enc);
            if !self.seek_table.is_null() {
                libflac_sys::FLAC__metadata_object_delete(self.seek_table);
            }
        }
    }
}

impl FlacEncoder {
    fn state(&self) -> String {
        // SAFETY: the encoder is live; libFLAC returns a static C string.
        unsafe {
            let s = libflac_sys::FLAC__stream_encoder_get_resolved_state_string(self.enc);
            if s.is_null() { "unknown error".into() } else { std::ffi::CStr::from_ptr(s).to_string_lossy().into_owned() }
        }
    }
}

/// Encodes audio made block by block as 24-bit FLAC with libFLAC (the reference encoder, at
/// its default level 5). `next` appends the next block's samples to the two channels and returns
/// `false` when there are no more. `total_samples`, when known, adds a seek table (a point every
/// 10 seconds). Only a block is held in memory, so an hours-long mix stays affordable. The file
/// is written beside `path` and moved over it at the end: a failed encode leaves no half file.
pub fn encode_flac_24bit_streaming(
    path: &Path,
    sample_rate: u32,
    total_samples: Option<u64>,
    mut next: impl FnMut(&mut Vec<f64>, &mut Vec<f64>) -> Result<bool, MixError>,
) -> Result<(), MixError> {
    use libflac_sys as f;
    const BITS: u32 = 24;
    let fail = |what: &str, why: String| MixError::DspProcess(format!("FLAC {what}: {why}"));

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("flac.part");
    let tmp_c = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(tmp.as_os_str().as_bytes()).map_err(|e| fail("path", e.to_string()))?
    };

    // SAFETY: a fresh encoder, owned by `encoder` from here on.
    let enc = unsafe { f::FLAC__stream_encoder_new() };
    if enc.is_null() {
        return Err(fail("encoder", "out of memory".into()));
    }
    let mut encoder = FlacEncoder { enc, seek_table: std::ptr::null_mut() };
    // SAFETY: setters on an encoder not yet initialised; the seek table lives until the encoder
    // is dropped (after `finish`), as libFLAC requires.
    let ok = unsafe {
        let mut ok = f::FLAC__stream_encoder_set_channels(enc, 2) != 0
            && f::FLAC__stream_encoder_set_bits_per_sample(enc, BITS) != 0
            && f::FLAC__stream_encoder_set_sample_rate(enc, sample_rate) != 0
            && f::FLAC__stream_encoder_set_compression_level(enc, 5) != 0;
        if let Some(total) = total_samples.filter(|&t| t > 0) {
            ok = ok && f::FLAC__stream_encoder_set_total_samples_estimate(enc, total) != 0;
            let table = f::FLAC__metadata_object_new(f::FLAC__METADATA_TYPE_SEEKTABLE);
            if !table.is_null() {
                encoder.seek_table = table;
                if f::FLAC__metadata_object_seektable_template_append_spaced_points_by_samples(table, sample_rate * 10, total) != 0
                    && f::FLAC__metadata_object_seektable_template_sort(table, 1) != 0
                {
                    let mut blocks = [table];
                    ok = ok && f::FLAC__stream_encoder_set_metadata(enc, blocks.as_mut_ptr(), 1) != 0;
                }
            }
        }
        ok
    };
    if !ok {
        return Err(fail("settings", encoder.state()));
    }
    // SAFETY: `tmp_c` is a valid C string for the call; no progress callback.
    let status = unsafe { f::FLAC__stream_encoder_init_file(enc, tmp_c.as_ptr(), None, std::ptr::null_mut()) };
    if status != f::FLAC__STREAM_ENCODER_INIT_STATUS_OK {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail("init", format!("{} (status {status})", encoder.state())));
    }

    let max_val = ((1_i64 << (BITS - 1)) - 1) as f64;
    let min_val = -(1_i64 << (BITS - 1)) as f64;
    let (mut left, mut right, mut interleaved) = (Vec::new(), Vec::new(), Vec::new());
    let result = (|| -> Result<(), MixError> {
        loop {
            left.clear();
            right.clear();
            let more = next(&mut left, &mut right)?;
            if left.len() != right.len() {
                return Err(MixError::DspProcess("left and right channel lengths must match for FLAC encode".into()));
            }
            // In pieces, so a huge block (a whole recording at once) needs no huge buffer.
            for (l, r) in left.chunks(1 << 16).zip(right.chunks(1 << 16)) {
                interleaved.clear();
                for (&l, &r) in l.iter().zip(r) {
                    interleaved.push((l * max_val).round().clamp(min_val, max_val) as i32);
                    interleaved.push((r * max_val).round().clamp(min_val, max_val) as i32);
                }
                // SAFETY: `interleaved` holds `l.len()` stereo frames.
                if unsafe { f::FLAC__stream_encoder_process_interleaved(enc, interleaved.as_ptr(), l.len() as u32) } == 0 {
                    return Err(fail("encode", encoder.state()));
                }
            }
            if !more {
                return Ok(());
            }
        }
    })();
    // SAFETY: the encoder was initialised; finishing flushes it and rewrites STREAMINFO (length,
    // MD5) and the seek table in the file.
    let finished = unsafe { f::FLAC__stream_encoder_finish(enc) } != 0;
    let finish_error = (!finished).then(|| fail("finish", encoder.state()));
    drop(encoder);
    match result.and(finish_error.map_or(Ok(()), Err)) {
        Ok(()) => {
            std::fs::rename(&tmp, path)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Incremental frame-by-frame FLAC reader for bounded-memory streaming.
pub struct StreamingFlacReader {
    reader: claxon::FlacReader<BufReader<File>>,
    info: FlacInfo,
    scale: f64,
    pending_l: Vec<f64>,
    pending_r: Vec<f64>,
    pending_pos: usize,
    decoded_frames: u64,
    eof: bool,
}

impl StreamingFlacReader {
    pub fn open(path: &Path) -> Result<Self, MixError> {
        let file = BufReader::new(File::open(path)?);
        let reader = claxon::FlacReader::new(file)
            .map_err(|e| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display())))?;
        let si = reader.streaminfo();
        let info = FlacInfo {
            sample_rate: si.sample_rate,
            channels: si.channels,
            bits_per_sample: si.bits_per_sample,
            total_samples: si.samples,
        };
        let scale = 1.0 / (1_u64 << (si.bits_per_sample.saturating_sub(1))) as f64;
        Ok(Self {
            reader,
            info,
            scale,
            pending_l: Vec::new(),
            pending_r: Vec::new(),
            pending_pos: 0,
            decoded_frames: 0,
            eof: false,
        })
    }

    pub fn info(&self) -> FlacInfo {
        self.info
    }

    /// Reads up to `frames` stereo samples into `out_l` / `out_r`, returning frames read.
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

            self.decode_next_block()?;
        }

        if written < want {
            out_l[written..want].fill(0.0);
            out_r[written..want].fill(0.0);
        }
        Ok(written)
    }

    /// Skips `frames` from the current position without allocating output buffers.
    pub fn skip_frames(&mut self, mut frames: u64) -> Result<(), MixError> {
        let mut scratch_l = vec![0.0; 2048];
        let mut scratch_r = vec![0.0; 2048];
        while frames > 0 && !self.eof {
            let chunk = (frames as usize).min(2048);
            let read = self.read_frames(&mut scratch_l[..chunk], &mut scratch_r[..chunk])?;
            if read == 0 {
                break;
            }
            frames -= read as u64;
        }
        Ok(())
    }

    fn decode_next_block(&mut self) -> Result<(), MixError> {
        self.pending_l.clear();
        self.pending_r.clear();
        self.pending_pos = 0;

        let mut raw_buf = Vec::new();
        match self
            .reader
            .blocks()
            .read_next_or_eof(raw_buf)
            .map_err(|e| MixError::DspProcess(format!("FLAC block decode error: {e}")))?
        {
            Some(block) => {
                let frames = block.duration() as usize;
                self.pending_l.reserve(frames);
                self.pending_r.reserve(frames);
                let ch = self.info.channels;
                if ch == 1 {
                    for i in 0..frames {
                        let v = block.sample(0, i as u32) as f64 * self.scale;
                        self.pending_l.push(v);
                        self.pending_r.push(v);
                    }
                } else {
                    for i in 0..frames {
                        let l = block.sample(0, i as u32) as f64 * self.scale;
                        let r = block.sample(1, i as u32) as f64 * self.scale;
                        self.pending_l.push(l);
                        self.pending_r.push(r);
                    }
                }
                self.decoded_frames += frames as u64;
                raw_buf = block.into_buffer();
                let _ = raw_buf;
            }
            None => {
                self.eof = true;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn streamed_encoding_matches_encoding_all_at_once() {
        let dir = std::env::temp_dir().join(format!("djms_stream_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let n = 44_100 * 3 + 123;
        let left: Vec<f64> = (0..n).map(|i| (i as f64 * 0.01).sin() * 0.5).collect();
        let right: Vec<f64> = (0..n).map(|i| (i as f64 * 0.013).cos() * 0.4).collect();
        encode_flac_24bit(&dir.join("whole.flac"), 44_100, &left, &right).unwrap();
        // Blocks of an odd size, unrelated to the encoder's own.
        let mut at = 0;
        encode_flac_24bit_streaming(&dir.join("streamed.flac"), 44_100, Some(n as u64), |l, r| {
            if at >= n {
                return Ok(false);
            }
            let end = (at + 777).min(n);
            l.extend_from_slice(&left[at..end]);
            r.extend_from_slice(&right[at..end]);
            at = end;
            Ok(true)
        })
        .unwrap();
        let whole = std::fs::read(dir.join("whole.flac")).unwrap();
        let streamed = std::fs::read(dir.join("streamed.flac")).unwrap();
        assert!(whole == streamed, "the two files differ");
        // STREAMINFO: minimum block size equals the maximum (a fixed-block stream).
        assert_eq!(&whole[8..10], &whole[10..12], "min and max block size");
        assert!(whole.len() < n * 6 / 2, "compressed: {} bytes for {} raw", whole.len(), n * 6);
        let back = decode_flac_stereo(&dir.join("streamed.flac")).unwrap();
        assert_eq!((back.info.bits_per_sample, back.left.len()), (24, n));
        let worst = back.left.iter().zip(&left).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(worst < 1.0 / 8_000_000.0, "off by {worst}");
        assert!(!dir.join("streamed.flac.part").exists());

        // An error from the source stops the encode and leaves no file.
        let failed = encode_flac_24bit_streaming(&dir.join("failed.flac"), 44_100, None, |_, _| {
            Err(MixError::DspProcess("boom".into()))
        });
        assert!(failed.is_err() && !dir.join("failed.flac").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn embedded_front_cover_is_read_from_the_metadata_blocks() {
        let dir = std::env::temp_dir().join(format!("djms_art_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("art.flac");
        let tone = vec![0.1_f64; 4410];
        encode_flac_24bit(&path, 44_100, &tone, &tone).unwrap();
        assert_eq!(read_flac_picture(&path).unwrap(), None);

        // Splice two PICTURE blocks (a back cover, then the front cover) after STREAMINFO.
        let picture = |kind: u32, data: &[u8], last: bool| -> Vec<u8> {
            let mut body = Vec::new();
            body.extend(kind.to_be_bytes());
            body.extend(10u32.to_be_bytes());
            body.extend(b"image/jpeg");
            body.extend(0u32.to_be_bytes());
            body.extend([0u8; 16]);
            body.extend((data.len() as u32).to_be_bytes());
            body.extend(data);
            let mut block = vec![if last { 0x86 } else { 0x06 }];
            block.extend(&(body.len() as u32).to_be_bytes()[1..]);
            block.extend(body);
            block
        };
        let raw = std::fs::read(&path).unwrap();
        let si_len = u32::from_be_bytes([0, raw[5], raw[6], raw[7]]) as usize;
        let si_end = 8 + si_len;
        let streaminfo_was_last = raw[4] & 0x80 != 0;
        let mut out = raw[..si_end].to_vec();
        out[4] &= 0x7f;
        out.extend(picture(4, b"back", false));
        out.extend(picture(3, b"front", streaminfo_was_last));
        out.extend(&raw[si_end..]);
        std::fs::write(&path, out).unwrap();

        let pic = read_flac_picture(&path).unwrap().unwrap();
        assert_eq!((pic.mime.as_str(), pic.data.as_slice()), ("image/jpeg", b"front".as_slice()));
        assert_eq!(read_flac_info(&path).unwrap().sample_rate, 44_100, "still a valid FLAC");
        let _ = std::fs::remove_dir_all(&dir);
    }

    use super::*;

    #[test]
    fn flac_io_reports_errors_cleanly() {
        assert!(read_flac_info(Path::new("/nonexistent/file.flac")).is_err());
        assert!(decode_flac_stereo(Path::new("/nonexistent/file.flac")).is_err());
        assert!(
            encode_flac_24bit(Path::new("/tmp/unused.flac"), 48_000, &[0.0; 4], &[0.0; 2])
                .is_err()
        );
    }

    #[test]
    fn streaming_flac_reader_skips_and_reads_exact_frames() {
        let dir = std::env::temp_dir().join(format!("djms_flac_stream_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("tone.flac");

        let sr = 48_000;
        let n = 4096;
        let l: Vec<f64> = (0..n).map(|i| 0.5 * (i as f64 / n as f64)).collect();
        let r: Vec<f64> = (0..n).map(|i| -0.5 * (i as f64 / n as f64)).collect();
        encode_flac_24bit(&path, sr, &l, &r).expect("encode temp flac");

        let mut reader = StreamingFlacReader::open(&path).expect("open stream");
        assert_eq!(reader.info().sample_rate, sr);
        assert_eq!(reader.info().total_samples, Some(n as u64));

        reader.skip_frames(1000).expect("skip");
        let mut out_l = vec![0.0; 500];
        let mut out_r = vec![0.0; 500];
        let got = reader.read_frames(&mut out_l, &mut out_r).expect("read");
        assert_eq!(got, 500);
        for i in 0..500 {
            assert!((out_l[i] - l[1000 + i]).abs() < 1e-5, "left mismatch at {i}");
            assert!((out_r[i] - r[1000 + i]).abs() < 1e-5, "right mismatch at {i}");
        }

        // Read to EOF and verify zero-padding of trailing remainder
        reader.skip_frames((n - 1500 - 10) as u64).expect("skip near eof");
        let mut tail_l = vec![99.0; 32];
        let mut tail_r = vec![99.0; 32];
        let got_tail = reader.read_frames(&mut tail_l, &mut tail_r).expect("read eof");
        assert_eq!(got_tail, 10);
        assert!(tail_l[10..].iter().all(|&x| x == 0.0));
        assert!(tail_r[10..].iter().all(|&x| x == 0.0));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
