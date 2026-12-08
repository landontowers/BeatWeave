//! Album art thumbnails for the setlist and library.
//!
//! Art comes from the FLAC's embedded picture (the front cover first), else from a cover image
//! beside the file (`cover.jpg`, `folder.jpg` …). Embedded art is often a few megabytes, so it
//! is scaled down once to a small JPEG and kept in `<cache>/art/<fingerprint>.jpg`; songs with
//! no art get an empty `<fingerprint>.none` file, so they are not searched again.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use base64::Engine;
use image::{ImageFormat, ImageReader, Limits};
use mix_analysis::{read_flac_picture, write_atomic};
use mix_types::MixError;

/// Maximum cover/embedded image file size (20 MiB).
const MAX_ART_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_DIM: u32 = 8192;
const MAX_IMAGE_ALLOC_BYTES: u64 = 128 * 1024 * 1024;

/// Thumbnails are this many pixels on their longer side (sharp at 48 px on a 2× display).
pub const THUMB_PX: u32 = 128;

/// Cover image names looked for beside a song file, in order (case ignored).
const FOLDER_ART: [&str; 8] =
    ["cover.jpg", "cover.jpeg", "cover.png", "folder.jpg", "folder.png", "front.jpg", "front.png", "albumart.jpg"];

fn art_dir(cache_dir: &Path) -> PathBuf {
    cache_dir.join("art")
}

/// Covers (the setlist's Now Playing card) are this many pixels on their longer side.
pub const COVER_PX: u32 = 640;

/// The song's thumbnail as JPEG bytes, made and cached on first use. `hash` is the song's
/// content fingerprint (the cache key).
pub fn song_thumbnail(cache_dir: &Path, hash: &str, song: &Path) -> Result<Option<Vec<u8>>, MixError> {
    cached_art(cache_dir, hash, song, THUMB_PX, "jpg")
}

/// The thumbnail as a `data:` URL, for an `<img>`.
pub fn song_thumbnail_url(cache_dir: &Path, hash: &str, song: &Path) -> Result<Option<String>, MixError> {
    Ok(song_thumbnail(cache_dir, hash, song)?.map(|b| data_url(&b)))
}

/// The song's art at cover size, as a `data:` URL: cached like the thumbnail, in
/// `<cache>/art/<fingerprint>.cover.jpg`.
pub fn song_cover_url(cache_dir: &Path, hash: &str, song: &Path) -> Result<Option<String>, MixError> {
    Ok(cached_art(cache_dir, hash, song, COVER_PX, "cover.jpg")?.map(|b| data_url(&b)))
}

fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg))
}

/// The song's art scaled to fit `px`, kept as `<fingerprint>.<ext>`. A song found to have no
/// art gets `<fingerprint>.none`, shared by every size.
fn cached_art(cache_dir: &Path, hash: &str, song: &Path, px: u32, ext: &str) -> Result<Option<Vec<u8>>, MixError> {
    if hash.is_empty() || !hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(MixError::DspProcess(format!("unusable song fingerprint `{hash}`")));
    }
    let dir = art_dir(cache_dir);
    let file = dir.join(format!("{hash}.{ext}"));
    let none = dir.join(format!("{hash}.none"));
    if let Ok(bytes) = std::fs::read(&file) {
        return Ok(Some(bytes));
    }
    if none.exists() {
        return Ok(None);
    }
    std::fs::create_dir_all(&dir)?;
    let Some(source) = find_art(song) else {
        write_atomic(&none, b"")?;
        return Ok(None);
    };
    match scaled_jpeg(&source, px) {
        Some(bytes) => {
            write_atomic(&file, &bytes)?;
            Ok(Some(bytes))
        }
        None => {
            write_atomic(&none, b"")?;
            Ok(None)
        }
    }
}

/// Reads a regular cover image file up to `MAX_ART_BYTES`, never following symlinks.
fn read_regular_art(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_ART_BYTES {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len().min(MAX_ART_BYTES) as usize);
    file.take(MAX_ART_BYTES + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= MAX_ART_BYTES).then_some(buf)
}

/// The full-size art for `song`: embedded, else beside it.
fn find_art(song: &Path) -> Option<Vec<u8>> {
    if let Ok(Some(pic)) = read_flac_picture(song)
        && pic.data.len() as u64 <= MAX_ART_BYTES
    {
        return Some(pic.data);
    }
    let dir = song.parent()?;
    let names: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| (e.file_name().to_string_lossy().to_lowercase(), e.path()))
        .collect();
    FOLDER_ART.iter().find_map(|want| names.iter().find(|(n, _)| n == want)).and_then(|(_, p)| read_regular_art(p))
}

/// Scales `source` (JPEG or PNG) to fit `px` (never up) and encodes it as JPEG.
fn scaled_jpeg(source: &[u8], px: u32) -> Option<Vec<u8>> {
    if source.len() as u64 > MAX_ART_BYTES {
        return None;
    }
    let format = image::guess_format(source).ok()?;
    let mut reader = ImageReader::with_format(Cursor::new(source), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let small = if img.width().max(img.height()) > px { img.thumbnail(px, px) } else { img }.to_rgb8();
    let mut out = Cursor::new(Vec::new());
    small.write_to(&mut out, ImageFormat::Jpeg).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_art_is_scaled_down_and_cached() {
        let tmp = tempfile::Builder::new().prefix("djmix-thumb-").tempdir().unwrap();
        let dir = tmp.path();
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let song = music.join("song.flac");
        let tone = vec![0.1_f64; 4410];
        mix_analysis::encode_flac_24bit(&song, 44_100, &tone, &tone).unwrap();
        let cache = dir.join("cache");

        // No art yet: remembered as none.
        assert_eq!(song_thumbnail(&cache, "h1", &song).unwrap(), None);
        assert!(cache.join("art/h1.none").exists());

        // A big cover beside the file becomes a small JPEG.
        let big = image::RgbImage::from_fn(600, 400, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
        big.save(music.join("Cover.PNG")).unwrap();
        let bytes = song_thumbnail(&cache, "h2", &song).unwrap().unwrap();
        let thumb = image::load_from_memory(&bytes).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (128, 85));
        assert!(cache.join("art/h2.jpg").exists());
        let url = song_thumbnail_url(&cache, "h2", &song).unwrap().unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,/9j/"), "{}", &url[..40]);
        assert!(song_thumbnail(&cache, "../x", &song).is_err());

        // The cover is a second, larger size of the same art; the 600 px source is not enlarged.
        let cover = song_cover_url(&cache, "h2", &song).unwrap().unwrap();
        assert!(cover.starts_with("data:image/jpeg;base64,"));
        let bytes = std::fs::read(cache.join("art/h2.cover.jpg")).unwrap();
        let img = image::load_from_memory(&bytes).unwrap();
        assert_eq!((img.width(), img.height()), (600, 400));
        assert_eq!(song_cover_url(&cache, "h1", &song).unwrap(), None, "no art at any size");

        // Oversized cover payloads and symlinked cover files are ignored safely.
        assert!(scaled_jpeg(&vec![0_u8; MAX_ART_BYTES as usize + 1], THUMB_PX).is_none());
        #[cfg(unix)]
        {
            let link_dir = dir.join("symlinked");
            std::fs::create_dir_all(&link_dir).unwrap();
            let linked_song = link_dir.join("song.flac");
            std::fs::copy(&song, &linked_song).unwrap();
            std::os::unix::fs::symlink(music.join("Cover.PNG"), link_dir.join("cover.png")).unwrap();
            assert_eq!(song_thumbnail(&cache, "h3", &linked_song).unwrap(), None);
        }
    }
}
