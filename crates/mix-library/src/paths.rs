//! Where the app and the CLI keep their caches. One definition, shared by both.

use std::path::{Path, PathBuf};

/// The cache root: analysis, stems, album art and model weights.
///
/// `$DJMIX_CACHE_DIR` when set. Otherwise on macOS `~/Library/Caches/com.beatweave.studio`
/// (migrating once from legacy `com.djmixscripter.studio` or `~/.cache/djmixscripter` if the
/// BeatWeave cache dir is missing or empty); on Linux `$XDG_CACHE_HOME/beatweave`, else
/// `~/.cache/beatweave`.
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
            return macos_cache_dir(&home);
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|s| !s.is_empty()) {
            return PathBuf::from(xdg).join("beatweave");
        }
        if let Some(home) = home {
            return home.join(".cache").join("beatweave");
        }
    }
    std::env::temp_dir().join("beatweave")
}

/// Resolves the macOS cache directory under `home`, migrating the legacy cache directories
/// once when the canonical cache directory does not yet exist or is empty.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_cache_dir(home: &Path) -> PathBuf {
    let new_dir = home.join("Library").join("Caches").join("com.beatweave.studio");
    let legacy_dirs = [
        home.join("Library").join("Caches").join("com.djmixscripter.studio"),
        home.join(".cache").join("djmixscripter"),
    ];
    for legacy in legacy_dirs {
        if is_missing_or_empty(&new_dir) && legacy.is_dir() && !is_missing_or_empty(&legacy) {
            if let Some(parent) = new_dir.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if new_dir.exists() {
                let _ = std::fs::remove_dir(&new_dir);
            }
            if let Err(e) = std::fs::rename(&legacy, &new_dir)
                && let Err(copy_err) = copy_dir_all(&legacy, &new_dir)
            {
                eprintln!(
                    "could not migrate legacy cache {} to {}: {e}; copy fallback: {copy_err}",
                    legacy.display(),
                    new_dir.display()
                );
            }
            break;
        }
    }
    new_dir
}

fn is_missing_or_empty(dir: &Path) -> bool {
    !dir.exists() || std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &to)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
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
        let tmp = tempfile::Builder::new().prefix("djmix-paths-").tempdir().unwrap();
        let base = tmp.path();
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
    }

    #[test]
    fn macos_cache_migrates_legacy_once_and_never_switches_back() {
        let tmp = tempfile::Builder::new().prefix("djmix-macos-cache-").tempdir().unwrap();
        let base = tmp.path();
        let legacy = base.join(".cache").join("djmixscripter");
        std::fs::create_dir_all(legacy.join("analysis")).unwrap();
        std::fs::write(legacy.join("analysis").join("a.json"), "{}").unwrap();

        let resolved = macos_cache_dir(base);
        let canonical = base.join("Library").join("Caches").join("com.beatweave.studio");
        assert_eq!(resolved, canonical);
        assert_eq!(std::fs::read_to_string(canonical.join("analysis").join("a.json")).unwrap(), "{}");

        // Creating ~/.cache/djmixscripter later must not hijack the canonical macOS cache.
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("stray.txt"), "stray").unwrap();
        let resolved2 = macos_cache_dir(base);
        assert_eq!(resolved2, canonical);
        assert!(!canonical.join("stray.txt").exists());
    }
}
