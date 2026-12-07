use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{Result, StemSplitProgress, StemsError};

pub const HTDEMUCS_FILENAME: &str = "htdemucs.safetensors";
pub const HTDEMUCS_URL: &str =
    "https://huggingface.co/set-soft/audio_separation/resolve/main/Demucs/htdemucs.safetensors";
pub const HTDEMUCS_SHA256: &str = "8193504cdfb3943adaf039b8acb524a46e87ebf232c383ac7a32c80a6578423e";

/// Ensures `htdemucs.safetensors` is present and SHA-256 verified inside `<cache_root>/models/`.
pub fn ensure_htdemucs_weights<F>(cache_root: &Path, mut on_progress: F) -> Result<PathBuf>
where
    F: FnMut(StemSplitProgress),
{
    let models_dir = cache_root.join("models");
    std::fs::create_dir_all(&models_dir)?;
    let model_path = models_dir.join(HTDEMUCS_FILENAME);

    if model_path.exists() {
        if verify_sha256(&model_path, HTDEMUCS_SHA256).is_ok() {
            return Ok(model_path);
        }
        let _ = std::fs::remove_file(&model_path);
    }

    let part_path = models_dir.join(format!("{HTDEMUCS_FILENAME}.part"));
    let _ = std::fs::remove_file(&part_path);

    let response =
        ureq::get(HTDEMUCS_URL).call().map_err(|e| StemsError::Download(format!("GET {HTDEMUCS_URL} failed: {e}")))?;

    let total_bytes =
        response.headers().get("Content-Length").and_then(|v| v.to_str().ok()).and_then(|s| s.parse::<u64>().ok());

    let mut reader = response.into_body().into_reader();
    let mut file = File::create(&part_path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded = 0u64;
    let mut last_reported = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if downloaded - last_reported >= 512 * 1024 || Some(downloaded) == total_bytes {
            last_reported = downloaded;
            on_progress(StemSplitProgress::DownloadingModel { downloaded_bytes: downloaded, total_bytes });
        }
    }
    file.flush()?;
    drop(file);

    let actual_hex = format!("{:x}", hasher.finalize());
    if actual_hex != HTDEMUCS_SHA256 {
        let _ = std::fs::remove_file(&part_path);
        return Err(StemsError::Verification(format!(
            "SHA-256 mismatch for {HTDEMUCS_FILENAME}: expected {HTDEMUCS_SHA256}, got {actual_hex}"
        )));
    }

    std::fs::rename(&part_path, &model_path)?;
    Ok(model_path)
}

fn verify_sha256(path: &Path, expected_hex: &str) -> Result<()> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let hex = format!("{:x}", hasher.finalize());
    if hex != expected_hex {
        return Err(StemsError::Verification(format!("hash mismatch: expected {expected_hex}, got {hex}")));
    }
    Ok(())
}
