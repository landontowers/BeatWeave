//! Writing files safely beside files the user opened, which may sit in a folder someone else made.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Replaces the file at `path` with `bytes`, atomically, without following symlinks.
///
/// The bytes go to a new, uniquely named temporary file opened with `create_new` (O_EXCL, which
/// refuses an existing name, link or not), are synced, then renamed over `path`. A rename replaces
/// a link at `path` rather than writing through it. So a link planted in a shared folder (at the
/// temporary name, or at `path`) can never redirect the write to another file.
///
/// A drop-in for `std::fs::write` wherever a half-written or redirected file would be harmful.
pub fn write_replace(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = path.as_ref();
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}-{n}.tmp", std::process::id()));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&tmp) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let result = file
            .write_all(bytes.as_ref())
            .and_then(|()| file.sync_all())
            .and_then(|()| std::fs::rename(&tmp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        return result;
    }
}

/// Creates `base/parts[0]/parts[1]/…`, refusing any of those folders that is a symlink, so an
/// `exports` or `combined` link in a shared folder cannot send the files somewhere else.
pub fn create_dir_within(base: &Path, parts: &[&str]) -> io::Result<std::path::PathBuf> {
    let mut dir = base.to_path_buf();
    for part in parts {
        dir.push(part);
        match std::fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(io::Error::other(format!("{} is a link to another folder, so nothing is written there", dir.display())));
            }
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Err(io::Error::other(format!("{} is a file, not a folder", dir.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(&dir)?,
            Err(e) => return Err(e),
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_planted_link_is_replaced_not_written_through() {
        let dir = std::env::temp_dir().join(format!("djmix-fsx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "keep me").unwrap();
        let target = dir.join("party.set");
        std::os::unix::fs::symlink(&victim, &target).unwrap();

        write_replace(&target, "setlist").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "setlist");
        assert!(!std::fs::symlink_metadata(&target).unwrap().file_type().is_symlink());
        let leftovers = std::fs::read_dir(&dir).unwrap().filter(|e| {
            e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")
        });
        assert_eq!(leftovers.count(), 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn an_exports_link_is_refused() {
        let dir = std::env::temp_dir().join(format!("djmix-fsx-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        assert!(create_dir_within(&dir, &["combined", "x"]).unwrap().is_dir());
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("exports")).unwrap();
        assert!(create_dir_within(&dir, &["exports", "set"]).is_err());
        assert!(!dir.join("elsewhere").join("set").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
