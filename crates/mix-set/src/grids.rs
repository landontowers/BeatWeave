//! Library beat-grid overrides: one BPM and first downbeat per song, used by every transition
//! and setlist in place of the analyser's reading. Stored in `<data dir>/song_grids.txt`:
//!
//! ```text
//! song "HUGEL - Movin' To The Sun.flac" { hash = "25c2…"  bpm = 125.000  downbeat = 0.8490s }
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::SetError;
use crate::compile::{SongInfo, SongSource};
use crate::text::{self, quote};

#[derive(Debug, Clone, PartialEq)]
pub struct GridOverride {
    /// The file name when set, for display.
    pub file: String,
    pub bpm: f64,
    pub downbeat_sec: f64,
}

#[derive(Debug, Clone, Default)]
pub struct GridOverrides {
    path: PathBuf,
    grids: BTreeMap<String, GridOverride>,
}

impl GridOverrides {
    /// Loads the overrides file (which need not exist yet).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, SetError> {
        let path = path.into();
        let src = match std::fs::read_to_string(&path) {
            Ok(src) => src,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(GridOverrides { path, grids: BTreeMap::new() }),
            Err(e) => return Err(SetError::Io(format!("{}: {e}", path.display()))),
        };
        let mut grids = BTreeMap::new();
        for item in text::items(&src).map_err(|e| SetError::Invalid(format!("{}: {e}", path.display())))? {
            let fail = |msg: String| SetError::Invalid(format!("{}: {msg}", path.display()));
            if item.keyword != "song" {
                return Err(fail(format!("unknown item `{}`", item.keyword)));
            }
            let file = text::string_arg(&src, &item, 0).map_err(|e| fail(e.to_string()))?;
            let props = match item.body {
                Some(body) => text::assigns(&src, body).map_err(|e| fail(e.to_string()))?,
                None => Vec::new(),
            };
            let hash = text::want_string(&src, &props, "hash").map_err(|e| fail(e.to_string()))?;
            let bpm = text::want_number(&src, &props, "bpm").map_err(|e| fail(e.to_string()))?;
            let (Some(hash), Some(bpm)) = (hash, bpm) else {
                return Err(fail(format!("`song \"{file}\"` needs `hash` and `bpm`")));
            };
            let downbeat_sec = text::want_seconds(&src, &props, "downbeat").map_err(|e| fail(e.to_string()))?.unwrap_or(0.0);
            grids.insert(hash, GridOverride { file, bpm, downbeat_sec });
        }
        Ok(GridOverrides { path, grids })
    }

    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn get(&self, hash: &str) -> Option<&GridOverride> {
        self.grids.get(hash)
    }

    pub fn len(&self) -> usize {
        self.grids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.grids.is_empty()
    }

    /// Sets a song's grid and writes the file.
    pub fn set(&mut self, hash: &str, grid: GridOverride) -> Result<(), SetError> {
        self.grids.insert(hash.into(), grid);
        self.write()
    }

    /// Removes a song's override (back to the analyser's grid) and writes the file.
    pub fn remove(&mut self, hash: &str) -> Result<bool, SetError> {
        let had = self.grids.remove(hash).is_some();
        if had {
            self.write()?;
        }
        Ok(had)
    }

    fn write(&self) -> Result<(), SetError> {
        if self.path.as_os_str().is_empty() {
            return Ok(());
        }
        let mut out = String::from("# DjMixScripter song grids: BPM and first downbeat, overriding analysis\n");
        for (hash, g) in &self.grids {
            out.push_str(&format!(
                "song {} {{ hash = {}  bpm = {:.3}  downbeat = {:.4}s }}\n",
                quote(&g.file),
                quote(hash),
                g.bpm,
                g.downbeat_sec
            ));
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, out)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// Songs from `songs`, with the overridden grids.
pub struct WithGrids<'a> {
    pub songs: &'a dyn SongSource,
    pub grids: &'a GridOverrides,
}

impl SongSource for WithGrids<'_> {
    fn song(&self, hash: &str) -> Option<SongInfo> {
        let mut info = self.songs.song(hash)?;
        if let Some(g) = self.grids.get(hash) {
            info.bpm = g.bpm;
            info.downbeat_sec = g.downbeat_sec;
        }
        Some(info)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn overrides_persist_and_replace_the_analysed_grid() {
        let path = std::env::temp_dir().join(format!("mix-set-grids-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut grids = GridOverrides::open(&path).unwrap();
        grids.set("abc", GridOverride { file: "H \"x\".flac".into(), bpm: 125.0, downbeat_sec: 0.849 }).unwrap();
        let back = GridOverrides::open(&path).unwrap();
        assert_eq!(back.get("abc"), grids.get("abc"));

        let songs: HashMap<String, SongInfo> = [(
            "abc".to_string(),
            SongInfo { path: "/m/h.flac".into(), bpm: 83.333, downbeat_sec: 0.1, duration_sec: 180.0 },
        )]
        .into();
        let fixed = WithGrids { songs: &songs, grids: &back }.song("abc").unwrap();
        assert_eq!((fixed.bpm, fixed.downbeat_sec, fixed.duration_sec), (125.0, 0.849, 180.0));
        let _ = std::fs::remove_file(&path);
    }
}
