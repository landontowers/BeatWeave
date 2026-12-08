use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use mix_analysis::{decode_flac_stereo, encode_flac_24bit};
use mix_types::StemKind;
use serde::{Deserialize, Serialize};

use crate::engine::{ExecutionProviderKind, StemEngine};
use crate::{Result, StemSplitProgress, StemsError};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedStemMetadata {
    pub content_hash: String,
    pub model: String,
    pub provider: ExecutionProviderKind,
    pub sample_rate: u32,
    pub frames: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone)]
pub struct CachedStems {
    pub metadata: CachedStemMetadata,
    pub dir: PathBuf,
    pub files: HashMap<StemKind, PathBuf>,
}

impl CachedStems {
    pub fn file_for(&self, stem: StemKind) -> Option<&PathBuf> {
        self.files.get(&stem)
    }
}

/// Content-addressed stem FLAC cache rooted at `<cache_dir>/stems/<content_hash>/`.
/// Lightweight and `Send + Sync`: inference engines are passed into [`Self::split_and_cache`]
/// so cache readers don't need to own GPU device state.
#[derive(Debug, Clone)]
pub struct StemCache {
    stems_root: PathBuf,
}

impl StemCache {
    pub fn new(cache_root: impl Into<PathBuf>) -> Result<Self> {
        let root = cache_root.into();
        let stems_root = root.join("stems");
        std::fs::create_dir_all(&stems_root)?;
        Ok(Self { stems_root })
    }

    pub fn entry_dir(&self, content_hash: &str) -> Result<PathBuf> {
        if content_hash.len() != 64 || !content_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StemsError::InvalidAudio(format!("invalid stem content hash `{content_hash}`")));
        }
        Ok(self.stems_root.join(content_hash))
    }

    pub fn get_cached(&self, content_hash: &str) -> Option<CachedStems> {
        let dir = self.entry_dir(content_hash).ok()?;
        let meta_path = dir.join("stems.json");
        let raw = std::fs::read_to_string(&meta_path).ok()?;
        let metadata: CachedStemMetadata = serde_json::from_str(&raw).ok()?;
        if metadata.content_hash != content_hash {
            return None;
        }
        let mut files = HashMap::new();
        for stem in StemKind::ALL {
            let p = dir.join(format!("{}.flac", stem.as_str()));
            if !p.exists() {
                return None;
            }
            files.insert(stem, p);
        }
        Some(CachedStems { metadata, dir, files })
    }

    /// Splits a FLAC track into 4 time-aligned 24-bit stem FLACs cached by `content_hash`.
    pub fn split_and_cache<F>(
        &self,
        engine: &StemEngine,
        audio_path: &Path,
        content_hash: &str,
        mut on_progress: F,
    ) -> Result<CachedStems>
    where
        F: FnMut(StemSplitProgress),
    {
        if let Some(existing) = self.get_cached(content_hash) {
            return Ok(existing);
        }

        let t0 = Instant::now();
        let decoded = decode_flac_stereo(audio_path)?;
        let src_rate = decoded.info.sample_rate;
        let src_frames = decoded.left.len();
        if src_frames == 0 {
            return Err(StemsError::InvalidAudio("track has 0 frames".into()));
        }

        let left_f32: Vec<f32> = decoded.left.iter().map(|&v| v as f32).collect();
        let right_f32: Vec<f32> = decoded.right.iter().map(|&v| v as f32).collect();

        let (provider, stem_arrays) = engine.separate_stereo(&left_f32, &right_f32, src_rate, &mut on_progress)?;

        on_progress(StemSplitProgress::EncodingStems);

        let dir = self.entry_dir(content_hash)?;
        let tmp_dir = self.stems_root.join(format!("{content_hash}.tmp"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir)?;

        let mut files = HashMap::new();
        for (idx, stem) in StemKind::ALL.into_iter().enumerate() {
            let [ref l_out, ref r_out] = stem_arrays[idx];
            let l_f64: Vec<f64> = l_out.iter().map(|&v| v as f64).collect();
            let r_f64: Vec<f64> = r_out.iter().map(|&v| v as f64).collect();
            let stem_name = format!("{}.flac", stem.as_str());
            encode_flac_24bit(&tmp_dir.join(&stem_name), src_rate, &l_f64, &r_f64)?;
            files.insert(stem, dir.join(stem_name));
        }

        let metadata = CachedStemMetadata {
            content_hash: content_hash.to_string(),
            model: "htdemucs".to_string(),
            provider,
            sample_rate: src_rate,
            frames: src_frames as u64,
            elapsed_ms: t0.elapsed().as_millis() as u64,
        };
        std::fs::write(tmp_dir.join("stems.json"), serde_json::to_string_pretty(&metadata)?)?;

        if dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        std::fs::rename(&tmp_dir, &dir)?;

        Ok(CachedStems { metadata, dir, files })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stem_cache_rejects_incomplete_or_mismatched_entries() {
        let dir = tempfile::Builder::new().prefix("djmix-stem-cache-").tempdir().unwrap();
        let cache = StemCache::new(dir.path()).unwrap();
        let valid_hash = "0".repeat(64);
        assert!(cache.entry_dir("abc123").is_err());
        assert!(cache.entry_dir("../escape").is_err());
        assert!(cache.get_cached("abc123").is_none());
        assert!(cache.get_cached(&valid_hash).is_none());

        let entry = cache.entry_dir(&valid_hash).unwrap();
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("stems.json"),
            r#"{"content_hash":"other","model":"htdemucs","provider":"Vulkan","sample_rate":44100,"frames":100,"elapsed_ms":10}"#,
        )
        .unwrap();
        assert!(cache.get_cached(&valid_hash).is_none());
    }
}
