//! The library as a v2 [`SongSource`]: setlists and transitions name songs by content
//! fingerprint, and this finds the file and beat grid for each one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use mix_analysis::{AnalysisCache, CachedAnalysisMeta, fingerprint_file};
use mix_set::{SongInfo, SongSource};
use mix_types::MixError;

use crate::library::LibraryEntry;

/// Songs by fingerprint, from the library index, the analysis cache, and files added directly.
#[derive(Debug, Clone, Default)]
pub struct LibrarySongs {
    songs: HashMap<String, SongInfo>,
    /// The analysis cache, whose files are named by fingerprint: songs analysed once but no
    /// longer in the index are still found there.
    cache_dir: Option<PathBuf>,
}

fn info_from_meta(meta: &CachedAnalysisMeta) -> Option<SongInfo> {
    let asset = &meta.asset;
    (asset.sample_rate > 0 && asset.beatgrid.bpm > 0.0).then(|| SongInfo {
        path: asset.path.clone(),
        bpm: asset.beatgrid.bpm,
        downbeat_sec: asset.beatgrid.first_downbeat_sec,
        duration_sec: asset.duration_samples as f64 / f64::from(asset.sample_rate),
    })
}

impl LibrarySongs {
    /// Reads the library index at `index` (without changing it), and finds songs in the analysis
    /// cache under `cache_dir` too. Entries that are not analysed, or whose file is gone, are
    /// left out. See [`crate::library_index_path`].
    pub fn load(index: &Path, cache_dir: &Path) -> Self {
        let entries = std::fs::read(index)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<LibraryEntry>>(&bytes).ok())
            .unwrap_or_default();
        let mut songs = Self::from_entries(entries);
        songs.cache_dir = Some(cache_dir.to_path_buf());
        songs
    }

    pub fn from_entries(entries: impl IntoIterator<Item = LibraryEntry>) -> Self {
        let mut songs = HashMap::new();
        for e in entries {
            let (Some(bpm), Some(duration_sec)) = (e.bpm, e.duration_sec) else { continue };
            let path = PathBuf::from(&e.path);
            if bpm <= 0.0 || !path.exists() {
                continue;
            }
            let Some(hash) = e.content_hash.clone().or_else(|| fingerprint_file(&path).ok()) else { continue };
            songs.insert(hash, SongInfo { path, bpm, downbeat_sec: e.first_downbeat_sec.unwrap_or(0.0), duration_sec });
        }
        LibrarySongs { songs, cache_dir: None }
    }

    /// Also finds songs in the analysis cache under `cache_dir` (see [`LibrarySongs::load`]).
    pub fn with_cache_dir(mut self, cache_dir: &Path) -> Self {
        self.cache_dir = Some(cache_dir.to_path_buf());
        self
    }

    /// Adds a file, analysing it if it never was. Returns its fingerprint and what was found.
    pub fn add_file(&mut self, cache: &AnalysisCache, path: &Path) -> Result<(String, SongInfo), MixError> {
        let hash = fingerprint_file(path)?;
        let analyzed = cache.load_or_analyze_meta("song".into(), path)?;
        let info = info_from_meta(&analyzed)
            .ok_or_else(|| MixError::DspProcess(format!("{} has no usable beat grid", path.display())))?;
        self.songs.insert(hash.clone(), info.clone());
        Ok((hash, info))
    }

    pub fn len(&self) -> usize {
        self.songs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.songs.is_empty()
    }
}

impl SongSource for LibrarySongs {
    fn song(&self, hash: &str) -> Option<SongInfo> {
        if let Some(info) = self.songs.get(hash) {
            return Some(info.clone());
        }
        // The analysis cache keeps `<fingerprint>.json` with the path the song was analysed at.
        if !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let bytes = std::fs::read(self.cache_dir.as_ref()?.join(format!("{hash}.json"))).ok()?;
        let analyzed: CachedAnalysisMeta = serde_json::from_slice(&bytes).ok()?;
        info_from_meta(&analyzed).filter(|info| info.path.exists())
    }
}

/// What importing a v1 mix did.
#[derive(Debug, Clone)]
pub struct MixImport {
    /// The setlist, not yet written anywhere.
    pub setlist: mix_set::Setlist,
    /// Transitions newly saved, and those already in the library (an earlier import).
    pub saved: usize,
    pub reused: usize,
    /// Song grids set in the library from the mix's track declarations.
    pub grids_set: usize,
    /// What could not be carried over, in words.
    pub notes: Vec<String>,
}

/// Where an import saves to.
pub struct ImportInto<'a> {
    pub store: &'a mut mix_set::TransitionStore,
    pub grids: &'a mut mix_set::GridOverrides,
    /// Replace library grids that differ from the mix's (else keep them, with a note).
    pub replace_grids: bool,
}

/// Imports a v1 `.mix` file: saves its transitions to the store (reusing identical ones already
/// there), offers its song grids to the library's (never replacing a different existing one
/// unless asked), and returns the setlist. Songs are found on disk by the script's paths,
/// else through `locator`; songs the library has not analysed are analysed.
pub fn import_mix_file(
    mix: &Path,
    name: Option<&str>,
    library: &mut LibrarySongs,
    cache: &AnalysisCache,
    locator: &crate::TrackLocator,
    into: ImportInto<'_>,
) -> Result<MixImport, String> {
    let ImportInto { store, grids, replace_grids } = into;
    use mix_set::{FoundSong, JointChoice};
    let src = std::fs::read_to_string(mix).map_err(|e| format!("{}: {e}", mix.display()))?;
    let base = mix.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut find = |declared: &str, hash: Option<&str>| -> Result<FoundSong, String> {
        let wanted = base.join(declared);
        let path = if wanted.is_file() {
            wanted
        } else {
            locator.locate(&wanted, hash).ok_or("not on disk or in the library")?
        };
        let hash = match hash {
            Some(h) => h.to_string(),
            None => fingerprint_file(&path).map_err(|e| e.to_string())?,
        };
        let info = match library.song(&hash) {
            Some(info) => info,
            None => library.add_file(cache, &path).map_err(|e| e.to_string())?.1,
        };
        Ok(FoundSong { hash, info })
    };
    let stem = mix.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut imported =
        mix_set::import_mix(&src, name.unwrap_or(&stem), &mut find).map_err(|e| format!("{}: {e}", mix.display()))?;

    // Rendered files (Combine into file) became clips: keep a copy with the transitions.
    for c in imported.transitions.iter().flat_map(|t| &t.clips) {
        if let Some(info) = library.song(&c.hash)
            && let Err(e) = store.keep_media(&c.hash, &info.path)
        {
            imported.notes.push(format!("{}: not copied into the transitions' media folder: {e}", c.file));
        }
    }

    let (mut saved, mut reused) = (0, 0);
    for t in &imported.transitions {
        let id = match store.find_same(t) {
            Some(same) => {
                reused += 1;
                Some(same.id.clone())
            }
            None => match store.save(t.clone()) {
                Ok(id) => {
                    saved += 1;
                    Some(id)
                }
                Err(e) => {
                    imported.notes.push(format!("not saved: {e}"));
                    None
                }
            },
        };
        if let Some(entry) =
            imported.setlist.entries.iter_mut().find(|e| e.out == JointChoice::Transition(t.id.clone()))
        {
            entry.out = id.map_or(JointChoice::Resolve, JointChoice::Transition);
        }
    }

    let mut grids_set = 0;
    for (hash, grid) in &imported.grids {
        match grids.get(hash) {
            Some(old) if (old.bpm - grid.bpm).abs() < 1e-6 && (old.downbeat_sec - grid.downbeat_sec).abs() < 1e-6 => {}
            Some(old) if !replace_grids => imported.notes.push(format!(
                "{}: the library's grid ({:.2} BPM, {:.3}s) differs from the mix's ({:.2} BPM, {:.3}s); kept the library's",
                grid.file, old.bpm, old.downbeat_sec, grid.bpm, grid.downbeat_sec
            )),
            _ => {
                grids.set(hash, grid.clone()).map_err(|e| e.to_string())?;
                grids_set += 1;
            }
        }
    }
    Ok(MixImport { setlist: imported.setlist, saved, reused, grids_set, notes: imported.notes })
}
