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

impl GridOverride {
    /// A grid the engine can play: a finite tempo in 40–300 BPM and a finite downbeat, not
    /// before the start of the file.
    pub fn check(&self) -> Result<(), String> {
        if !(self.bpm.is_finite() && (40.0..=300.0).contains(&self.bpm)) {
            return Err(format!("{}: {} BPM is not a usable tempo (40 to 300)", self.file, self.bpm));
        }
        if !(self.downbeat_sec.is_finite() && self.downbeat_sec >= 0.0) {
            return Err(format!("{}: a downbeat at {}s is not usable", self.file, self.downbeat_sec));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct GridOverrides {
    path: PathBuf,
    grids: BTreeMap<String, GridOverride>,
    /// Entries that were skipped when the file was read, and why. One bad line must not take
    /// every setlist down with it.
    pub problems: Vec<String>,
}

impl GridOverrides {
    /// Loads the overrides file (which need not exist yet).
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, SetError> {
        let path = path.into();
        let src = match std::fs::read_to_string(&path) {
            Ok(src) => src,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(GridOverrides { path, ..Default::default() }),
            Err(e) => return Err(SetError::Io(format!("{}: {e}", path.display()))),
        };
        let mut grids = BTreeMap::new();
        let mut problems = Vec::new();
        for item in text::items(&src).map_err(|e| SetError::Invalid(format!("{}: {e}", path.display())))? {
            let read = || -> Result<(String, GridOverride), String> {
                if item.keyword != "song" {
                    return Err(format!("unknown item `{}`", item.keyword));
                }
                let file = text::string_arg(&src, &item, 0).map_err(|e| e.to_string())?;
                let props = match item.body {
                    Some(body) => text::assigns(&src, body).map_err(|e| e.to_string())?,
                    None => Vec::new(),
                };
                let hash = text::want_string(&src, &props, "hash").map_err(|e| e.to_string())?;
                let bpm = text::want_number(&src, &props, "bpm").map_err(|e| e.to_string())?;
                let (Some(hash), Some(bpm)) = (hash, bpm) else {
                    return Err(format!("`song \"{file}\"` needs `hash` and `bpm`"));
                };
                let downbeat_sec = text::want_seconds(&src, &props, "downbeat").map_err(|e| e.to_string())?.unwrap_or(0.0);
                let grid = GridOverride { file, bpm, downbeat_sec };
                grid.check()?;
                Ok((hash, grid))
            };
            match read() {
                Ok((hash, grid)) => {
                    grids.insert(hash, grid);
                }
                Err(e) => problems.push(format!("{}: skipped an entry: {e}", path.display())),
            }
        }
        Ok(GridOverrides { path, grids, problems })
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
        grid.check().map_err(SetError::Invalid)?;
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
        mix_types::write_replace(&self.path, out)?;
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

    #[test]
    fn a_bad_entry_is_skipped_and_never_written() {
        let path = std::env::temp_dir().join(format!("mix-set-grids-bad-{}.txt", std::process::id()));
        std::fs::write(
            &path,
            "song \"ok.flac\" { hash = \"aa\" bpm = 124.000 downbeat = 0.1s }\nsong \"bad.flac\" { hash = \"bb\" bpm = inf }\n",
        )
        .unwrap();
        let mut grids = GridOverrides::open(&path).unwrap();
        assert!(grids.get("aa").is_some() && grids.get("bb").is_none());
        assert_eq!(grids.problems.len(), 1, "{:?}", grids.problems);
        let inf = GridOverride { file: "x.flac".into(), bpm: f64::INFINITY, downbeat_sec: 0.0 };
        assert!(grids.set("cc", inf).is_err());
        assert!(grids.set("cc", GridOverride { file: "x.flac".into(), bpm: 128.0, downbeat_sec: f64::NAN }).is_err());
        let _ = std::fs::remove_file(&path);
    }
}
