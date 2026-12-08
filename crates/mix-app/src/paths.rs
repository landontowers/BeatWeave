//! Shared cache & data directory resolution for both the desktop app and the CLI.

use std::path::{Path, PathBuf};

use mix_engine::{EngineService, TrackLocatorFn};
use mix_library::{TrackLocator, default_cache_dir, library_index_path};
use mix_set::default_data_dir;
use mix_types::MixError;

use crate::LibrarySongs;

/// Resolved application directories (`cache_dir` for regenerable artefacts, `data_dir` for user
/// library, folders/crates, setlist transitions, and grids).
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub cache_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        Self { cache_dir: default_cache_dir(), data_dir: default_data_dir() }
    }

    pub fn from_dirs(cache_dir: PathBuf, data_dir: PathBuf) -> Self {
        Self { cache_dir, data_dir }
    }

    pub fn index_path(&self) -> PathBuf {
        library_index_path(&self.data_dir, &self.cache_dir)
    }

    pub fn stems_dir(&self) -> PathBuf {
        self.cache_dir.join("stems")
    }

    pub fn track_locator(&self) -> TrackLocator {
        TrackLocator::from_index_and_stems(&self.index_path(), self.stems_dir())
    }

    pub fn locator_fn(&self) -> TrackLocatorFn {
        self.track_locator().into_resolver()
    }

    pub fn open_engine(&self) -> Result<EngineService, MixError> {
        EngineService::with_locator(self.cache_dir.clone(), Some(self.locator_fn()))
    }

    pub fn open_library_songs(&self, custom_data_dir: Option<&Path>) -> LibrarySongs {
        let data = custom_data_dir.unwrap_or(&self.data_dir);
        LibrarySongs::load(&library_index_path(data, &self.cache_dir), &self.cache_dir)
    }
}
