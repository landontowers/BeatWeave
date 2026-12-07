//! Where the app and the CLI keep their caches. One definition, shared by both.

use std::path::{Path, PathBuf};

/// The cache root: analysis, stems, album art and model weights.
///
/// `$DJMIX_CACHE_DIR` when set. Otherwise on macOS `~/Library/Caches/com.djmixscripter.studio`,
/// unless the legacy `~/.cache/djmixscripter` exists, which then wins; on Linux
/// `$XDG_CACHE_HOME/djmixscripter`, else `~/.cache/djmixscripter`.
pub fn default_cache_dir() -> PathBuf {
    if cfg!(test) {
        panic!("tests must pass a cache dir, never use the user's");
    }
    if let Some(dir) = std::env::var_os("DJMIX_CACHE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(home) = home {
            let legacy = home.join(".cache").join("djmixscripter");
            if legacy.exists() {
                return legacy;
            }
            return home.join("Library").join("Caches").join("com.djmixscripter.studio");
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(xdg).join("djmixscripter");
        }
        if let Some(home) = home {
            return home.join(".cache").join("djmixscripter");
        }
    }
    std::env::temp_dir().join("djmixscripter")
}

/// The library index, `<data dir>/library/index.json`, with the folders and crates
/// (`organization.json`) beside it. These are the user's own work, so they live with the app's
/// data, not in the cache (which may be cleared). Older versions kept them under
/// `<cache dir>/library/`: if the data dir has no index yet, they are copied from there once
/// (the old copies stay, untouched).
pub fn library_index_path(data_dir: &Path, cache_dir: &Path) -> PathBuf {
    let index = data_dir.join("library").join("index.json");
    let old = cache_dir.join("library").join("index.json");
    if !index.exists() && old.exists() {
        // The organisation first: the index arriving marks the move as done.
        for name in ["organization.json", "index.json"] {
            if let Ok(bytes) = std::fs::read(old.with_file_name(name))
                && let Err(e) = std::fs::create_dir_all(data_dir.join("library"))
                    .and_then(|()| mix_types::write_replace(index.with_file_name(name), bytes))
            {
                eprintln!("could not move the library's {name} to {}: {e}", data_dir.display());
            }
        }
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_moves_from_the_cache_to_the_data_dir_once() {
        let base = std::env::temp_dir().join(format!("djmix-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (data, cache) = (base.join("data"), base.join("cache"));
        std::fs::create_dir_all(cache.join("library")).unwrap();
        std::fs::write(cache.join("library").join("index.json"), "[1]").unwrap();
        std::fs::write(cache.join("library").join("organization.json"), "{}").unwrap();

        let index = library_index_path(&data, &cache);
        assert_eq!(index, data.join("library").join("index.json"));
        assert_eq!(std::fs::read_to_string(&index).unwrap(), "[1]");
        assert_eq!(std::fs::read_to_string(index.with_file_name("organization.json")).unwrap(), "{}");
        assert!(cache.join("library").join("index.json").exists(), "the old copy stays");

        // Once moved, the data dir's index is the one: a later change there is kept.
        std::fs::write(&index, "[2]").unwrap();
        library_index_path(&data, &cache);
        assert_eq!(std::fs::read_to_string(&index).unwrap(), "[2]");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
