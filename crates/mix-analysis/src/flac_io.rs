use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// Decoded stereo `f32` audio in `[-1.0, 1.0]` (lossless for 24-bit integer FLAC; half the RAM).
#[derive(Debug, Clone)]
pub struct DecodedFlacF32 {
    pub info: FlacInfo,
    pub left: Vec<f32>,
    pub right: Vec<f32>,
}

impl DecodedFlacF32 {
    /// Approximate heap bytes occupied by the two channel buffers.
    pub fn byte_len(&self) -> usize {
        (self.left.len() + self.right.len()) * std::mem::size_of::<f32>()
    }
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
    if !crate::audio_io::is_flac_extension(path) {
        return crate::audio_io::read_symphonia_info(path);
    }
    match claxon::FlacReader::open(path) {
        Ok(reader) => {
            let si = reader.streaminfo();
            Ok(FlacInfo {
                sample_rate: si.sample_rate,
                channels: si.channels,
                bits_per_sample: si.bits_per_sample,
                total_samples: si.samples,
            })
        }
        Err(e) => crate::audio_io::read_symphonia_info(path)
            .map_err(|_| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display()))),
    }
}

/// Reads stream duration and optional `TITLE`/`ARTIST` tags from an audio file without decoding.
pub fn read_flac_metadata(path: &Path) -> Result<FlacMetadata, MixError> {
    if !crate::audio_io::is_flac_extension(path) {
        return crate::audio_io::read_symphonia_metadata(path);
    }
    let reader = match claxon::FlacReader::open(path) {
        Ok(r) => r,
        Err(e) => {
            return crate::audio_io::read_symphonia_metadata(path)
                .map_err(|_| MixError::DspInit(format!("failed to open FLAC {}: {e}", path.display())));
        }
    };
    let si = reader.streaminfo();
    let info = FlacInfo {
        sample_rate: si.sample_rate,
        channels: si.channels,
        bits_per_sample: si.bits_per_sample,
        total_samples: si.samples,
    };
    let duration_sec = si.samples.filter(|_| si.sample_rate > 0).map(|s| s as f64 / si.sample_rate as f64);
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
    Ok(FlacMetadata { info, duration_sec, title, artist })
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
    if !crate::audio_io::is_flac_extension(path) {
        return crate::audio_io::read_symphonia_picture(path);
    }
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
    let (info, left, right) = decode_flac_stereo_inner(path, None, |v| v, DecodeLimits::DEFAULT)?;
    Ok(DecodedFlac { info, left, right })
}

pub fn decode_flac_stereo_f32(path: &Path) -> Result<DecodedFlacF32, MixError> {
    decode_flac_stereo_f32_cancellable(path, None)
}

/// Decodes a FLAC file directly to `f32` stereo buffers, stopping early if `cancel` is set.
pub fn decode_flac_stereo_f32_cancellable(
    path: &Path,
    cancel: Option<&AtomicBool>,
) -> Result<DecodedFlacF32, MixError> {
    let (info, left, right) = decode_flac_stereo_inner(path, cancel, |v| v as f32, DecodeLimits::DEFAULT)?;
    Ok(DecodedFlacF32 { info, left, right })
}

fn decode_flac_stereo_inner<T>(
    path: &Path,
    cancel: Option<&AtomicBool>,
    convert: impl Fn(f64) -> T,
    limits: DecodeLimits,
) -> Result<(FlacInfo, Vec<T>, Vec<T>), MixError> {
    if !crate::audio_io::is_flac_extension(path) {
        let max_frames = (u64::from(44_100u32) * limits.max_seconds)
            .min(limits.max_output_bytes / (2 * std::mem::size_of::<T>().max(1) as u64))
            as usize;
        return crate::audio_io::decode_symphonia_stereo(path, cancel, convert, max_frames);
    }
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
    if channels == 0 {
        return Err(MixError::DspInit("FLAC has 0 channels".into()));
    }
    // Files come from anywhere: a tiny file can claim hours of audio (silence compresses to
    // almost nothing), and STREAMINFO's length may be unknown (0) or understated. So neither the
    // header nor the decode is trusted past these limits, and the decode checks the frames it
    // actually produced against them, not only what the header declared.
    let file_len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0).max(1);
    let raw_frame_bytes = channels as u64 * u64::from(si.bits_per_sample.div_ceil(8).max(1));
    let out_frame_bytes = 2 * std::mem::size_of::<T>() as u64;
    let max_frames = limits.max_frames(si.sample_rate, file_len, raw_frame_bytes, out_frame_bytes);
    let too_much = |frames: u64| {
        let secs = u64::from(si.sample_rate.max(1)) * limits.max_seconds;
        MixError::DspInit(if frames > secs {
            format!("{} is longer than {} hours, which is not supported", path.display(), limits.max_seconds / 3600)
        } else {
            format!("{} holds far more audio than its size or memory allows, so it is not read", path.display())
        })
    };
    let declared = si.samples.unwrap_or(0);
    if declared > max_frames {
        return Err(too_much(declared));
    }
    let mut left = Vec::with_capacity(declared as usize);
    let mut right = Vec::with_capacity(declared as usize);

    // Whole blocks at a time (claxon's per-sample iterator is several times slower).
    let decode_err = |e: claxon::Error| MixError::DspProcess(format!("FLAC decode error: {e}"));
    let mut blocks = reader.blocks();
    let mut buffer = Vec::new();
    while let Some(block) = blocks.read_next_or_eof(buffer).map_err(decode_err)? {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(MixError::DspProcess("FLAC decode cancelled".into()));
        }
        let l = block.channel(0);
        let r = if channels >= 2 { block.channel(1) } else { l };
        left.extend(l.iter().map(|&v| convert(f64::from(v) * scale)));
        right.extend(r.iter().map(|&v| convert(f64::from(v) * scale)));
        if left.len() as u64 > max_frames {
            return Err(too_much(left.len() as u64));
        }
        buffer = block.into_buffer();
    }

    Ok((info, left, right))
}

/// Caps on what a whole-file decode may produce (`SEC-5`).
#[derive(Debug, Clone, Copy)]
struct DecodeLimits {
    max_seconds: u64,
    max_expansion: u64,
    large_raw_bytes: u64,
    max_output_bytes: u64,
}

impl DecodeLimits {
    const DEFAULT: Self = Self {
        max_seconds: MAX_DECODE_SECONDS,
        max_expansion: MAX_EXPANSION,
        large_raw_bytes: LARGE_RAW_BYTES,
        max_output_bytes: MAX_OUTPUT_BYTES,
    };

    /// The most frames a file of `file_len` bytes may decode to: within the length cap, within
    /// [`MAX_EXPANSION`] of its size (once large), and within the memory cap for the output.
    fn max_frames(&self, sample_rate: u32, file_len: u64, raw_frame_bytes: u64, out_frame_bytes: u64) -> u64 {
        let by_length = u64::from(sample_rate.max(1)) * self.max_seconds;
        let by_ratio = self.large_raw_bytes.max(file_len.saturating_mul(self.max_expansion)) / raw_frame_bytes.max(1);
        let by_memory = self.max_output_bytes / out_frame_bytes.max(1);
        by_length.min(by_ratio).min(by_memory)
    }
}

/// The longest file decoded whole, in seconds.
const MAX_DECODE_SECONDS: u64 = 4 * 3600;
/// The most memory one whole-file decode may fill (both channels): 6 GiB is 4 hours of 48 kHz
/// stereo as `f32`, or about 2 hours as `f64`.
const MAX_OUTPUT_BYTES: u64 = 6 << 30;
/// How many times its own size a large file's audio may be, decoded. Real FLAC is about 2:1,
/// and even quiet music stays far below this; a file over it is mostly declared silence. Small
/// files are exempt (a short silent clip is harmless, and compresses just as far).
const MAX_EXPANSION: u64 = 100;
/// Decoded sizes above this are large enough for [`MAX_EXPANSION`] to apply.
const LARGE_RAW_BYTES: u64 = 256 << 20;

/// Encodes stereo `f64` samples (`[-1.0, 1.0]`) to a 24-bit lossless FLAC file.
pub fn encode_flac_24bit(path: &Path, sample_rate: u32, left: &[f64], right: &[f64]) -> Result<(), MixError> {
    if left.len() != right.len() {
        return Err(MixError::DspProcess("left and right channel lengths must match for FLAC encode".into()));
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
            if s.is_null() {
                "unknown error".into()
            } else {
                std::ffi::CStr::from_ptr(s).to_string_lossy().into_owned()
            }
        }
    }
}

/// A `.part` file being written; deleted when dropped unless [`PartFile::commit`] moved it into
/// place, so no error path leaves one behind (`SEC-1`).
struct PartFile {
    path: std::path::PathBuf,
    committed: bool,
}

impl PartFile {
    /// Moves the finished file over `dest`.
    fn commit(mut self, dest: &Path) -> Result<(), MixError> {
        std::fs::rename(&self.path, dest)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Creates a new, uniquely named, empty `.part` file beside `path` for an encoder to write, with
/// `create_new` (O_EXCL), so a link planted at a predictable name is never written through.
fn reserve_part_file(path: &Path) -> Result<PartFile, MixError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}-{n}.part", std::process::id()));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(_) => return Ok(PartFile { path: tmp, committed: false }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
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
    let tmp = reserve_part_file(path)?;
    let tmp_c = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::CString::new(tmp.path.as_os_str().as_bytes()).map_err(|e| fail("path", e.to_string()))?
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
                if f::FLAC__metadata_object_seektable_template_append_spaced_points_by_samples(
                    table,
                    sample_rate * 10,
                    total,
                ) != 0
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
                if unsafe { f::FLAC__stream_encoder_process_interleaved(enc, interleaved.as_ptr(), l.len() as u32) }
                    == 0
                {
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
    result.and(finish_error.map_or(Ok(()), Err))?;
    tmp.commit(path)
}

enum ReaderBackend {
    Claxon {
        reader: claxon::FlacReader<BufReader<File>>,
        scale: f64,
        pending_l: Vec<f64>,
        pending_r: Vec<f64>,
        pending_pos: usize,
        decoded_frames: u64,
        eof: bool,
    },
    Symphonia(crate::audio_io::SymphoniaStreamReader),
}

/// Incremental frame-by-frame audio reader for bounded-memory streaming (FLAC via Claxon, or any
/// other supported format via Symphonia).
pub struct StreamingFlacReader {
    backend: ReaderBackend,
    info: FlacInfo,
}

impl StreamingFlacReader {
    pub fn open(path: &Path) -> Result<Self, MixError> {
        if !crate::audio_io::is_flac_extension(path) {
            let sym = crate::audio_io::SymphoniaStreamReader::open(path)?;
            let info = sym.info();
            return Ok(Self { backend: ReaderBackend::Symphonia(sym), info });
        }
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
            backend: ReaderBackend::Claxon {
                reader,
                scale,
                pending_l: Vec::new(),
                pending_r: Vec::new(),
                pending_pos: 0,
                decoded_frames: 0,
                eof: false,
            },
            info,
        })
    }

    pub fn info(&self) -> FlacInfo {
        self.info
    }

    /// Reads up to `frames` stereo samples into `out_l` / `out_r`, returning frames read.
    pub fn read_frames(&mut self, out_l: &mut [f64], out_r: &mut [f64]) -> Result<usize, MixError> {
        let info = self.info;
        match &mut self.backend {
            ReaderBackend::Symphonia(sym) => sym.read_frames(out_l, out_r),
            ReaderBackend::Claxon { reader, scale, pending_l, pending_r, pending_pos, decoded_frames, eof } => {
                let want = out_l.len().min(out_r.len());
                let mut written = 0;

                while written < want {
                    if *pending_pos < pending_l.len() {
                        let avail = pending_l.len() - *pending_pos;
                        let take = avail.min(want - written);
                        out_l[written..written + take].copy_from_slice(&pending_l[*pending_pos..*pending_pos + take]);
                        out_r[written..written + take].copy_from_slice(&pending_r[*pending_pos..*pending_pos + take]);
                        *pending_pos += take;
                        written += take;
                        continue;
                    }

                    if *eof {
                        break;
                    }

                    pending_l.clear();
                    pending_r.clear();
                    *pending_pos = 0;

                    let raw_buf = Vec::new();
                    match reader
                        .blocks()
                        .read_next_or_eof(raw_buf)
                        .map_err(|e| MixError::DspProcess(format!("FLAC block decode error: {e}")))?
                    {
                        Some(block) => {
                            let frames = block.duration() as usize;
                            pending_l.reserve(frames);
                            pending_r.reserve(frames);
                            if info.channels == 1 {
                                for i in 0..frames {
                                    let v = block.sample(0, i as u32) as f64 * *scale;
                                    pending_l.push(v);
                                    pending_r.push(v);
                                }
                            } else {
                                for i in 0..frames {
                                    let l = block.sample(0, i as u32) as f64 * *scale;
                                    let r = block.sample(1, i as u32) as f64 * *scale;
                                    pending_l.push(l);
                                    pending_r.push(r);
                                }
                            }
                            *decoded_frames += frames as u64;
                            let _ = block.into_buffer();
                        }
                        None => {
                            *eof = true;
                        }
                    }
                }

                if written < want {
                    out_l[written..want].fill(0.0);
                    out_r[written..want].fill(0.0);
                }
                Ok(written)
            }
        }
    }

    /// Skips `frames` from the current position without allocating output buffers.
    pub fn skip_frames(&mut self, mut frames: u64) -> Result<(), MixError> {
        let mut scratch_l = vec![0.0; 2048];
        let mut scratch_r = vec![0.0; 2048];
        while frames > 0 {
            let chunk = (frames as usize).min(2048);
            let read = self.read_frames(&mut scratch_l[..chunk], &mut scratch_r[..chunk])?;
            if read == 0 {
                break;
            }
            frames -= read as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn streamed_encoding_matches_encoding_all_at_once() {
        let tmp = tempfile::Builder::new().prefix("djmix-stream-").tempdir().unwrap();
        let dir = tmp.path();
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
        let parts = std::fs::read_dir(dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"));
        assert_eq!(parts.count(), 0, "no .part file is left behind");

        // An error from the source stops the encode and leaves no file.
        let failed = encode_flac_24bit_streaming(&dir.join("failed.flac"), 44_100, None, |_, _| {
            Err(MixError::DspProcess("boom".into()))
        });
        assert!(failed.is_err() && !dir.join("failed.flac").exists());
    }

    /// Zeroes STREAMINFO's total-samples field ("length unknown") in a FLAC file.
    fn forget_length(path: &Path) {
        let mut raw = std::fs::read(path).unwrap();
        // "fLaC", a 4-byte block header, then STREAMINFO: the 36-bit count starts in the low
        // nibble of its byte 13.
        raw[8 + 13] &= 0xf0;
        raw[8 + 14..8 + 18].fill(0);
        std::fs::write(path, raw).unwrap();
    }

    /// The expansion and memory caps apply to frames actually decoded, so a header that hides
    /// the length (`SEC-5`) can't make a small file fill memory.
    #[test]
    fn decode_caps_apply_to_frames_decoded_not_only_the_header() {
        let dir = tempfile::Builder::new().prefix("djmix-bomb-").tempdir().unwrap();
        let path = dir.path().join("quiet.flac");
        let n = 44_100 * 20;
        let silence = vec![0.0_f64; n];
        encode_flac_24bit(&path, 44_100, &silence, &silence).unwrap();
        forget_length(&path);
        assert_eq!(read_flac_info(&path).unwrap().total_samples, None);
        let file_len = std::fs::metadata(&path).unwrap().len();
        assert!((n as u64 * 6) / file_len > 100, "silence compresses far: {file_len} bytes");

        // Unknown length still decodes in full under the real limits (it is small).
        assert_eq!(decode_flac_stereo(&path).unwrap().left.len(), n);

        // With the "large" threshold below this file's decoded size, the ratio cap trips while
        // decoding, though the header declared nothing.
        let ratio = DecodeLimits { large_raw_bytes: 1 << 20, ..DecodeLimits::DEFAULT };
        let err = decode_flac_stereo_inner(&path, None, |v| v as f32, ratio).unwrap_err();
        assert!(err.to_string().contains("far more audio"), "{err}");

        // And the memory cap, on what the output would occupy.
        let memory = DecodeLimits { max_output_bytes: 8 * 44_100, ..DecodeLimits::DEFAULT };
        assert!(decode_flac_stereo_inner(&path, None, |v| v as f32, memory).is_err());
        assert!(decode_flac_stereo_inner(&path, None, |v| v as f32, DecodeLimits::DEFAULT).is_ok());

        // An understated length is caught the same way.
        let mut raw = std::fs::read(&path).unwrap();
        raw[8 + 17] = 100;
        std::fs::write(&path, raw).unwrap();
        assert_eq!(read_flac_info(&path).unwrap().total_samples, Some(100));
        assert!(decode_flac_stereo_inner(&path, None, |v| v, ratio).is_err());
    }

    #[test]
    fn a_failed_encode_leaves_no_part_file() {
        let dir = tempfile::Builder::new().prefix("djmix-part-").tempdir().unwrap();
        let parts = || {
            std::fs::read_dir(dir.path())
                .unwrap()
                .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".part"))
                .count()
        };
        // Mismatched channels fail mid-encode, after the .part file was made.
        let failed = encode_flac_24bit_streaming(&dir.path().join("bad.flac"), 44_100, Some(16), |l, r| {
            l.extend_from_slice(&[0.0; 16]);
            r.extend_from_slice(&[0.0; 8]);
            Ok(false)
        });
        assert!(failed.is_err());
        assert_eq!(parts(), 0, "the .part file was left behind");
        assert!(!dir.path().join("bad.flac").exists());

        // Every early return drops the reservation, which deletes it.
        let reserved = reserve_part_file(&dir.path().join("x.flac")).unwrap();
        assert_eq!(parts(), 1);
        drop(reserved);
        assert_eq!(parts(), 0);
    }

    #[test]
    fn embedded_front_cover_is_read_from_the_metadata_blocks() {
        let dir = tempfile::Builder::new().prefix("djmix-art-").tempdir().unwrap();
        let path = dir.path().join("art.flac");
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
    }

    use super::*;

    #[test]
    fn flac_io_reports_errors_cleanly() {
        assert!(read_flac_info(Path::new("/nonexistent/file.flac")).is_err());
        assert!(decode_flac_stereo(Path::new("/nonexistent/file.flac")).is_err());
        assert!(encode_flac_24bit(Path::new("/tmp/unused.flac"), 48_000, &[0.0; 4], &[0.0; 2]).is_err());
    }

    #[test]
    fn streaming_flac_reader_skips_and_reads_exact_frames() {
        let dir = tempfile::Builder::new().prefix("djmix-flac-stream-").tempdir().unwrap();
        let path = dir.path().join("tone.flac");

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
    }
}
