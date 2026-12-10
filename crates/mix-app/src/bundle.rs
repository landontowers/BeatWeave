//! Portable setlist bundle export and import (`.djmix.zip`).
//!
//! Packages an open `.set` setlist, saved transitions and variants, extra clip
//! audio files, beat-grid overrides, and optionally the referenced library song
//! FLACs and separated stems into one portable archive so importing on another
//! machine produces the exact same setlist and mix.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use mix_analysis::fingerprint_file;
use mix_set::{GridOverride, JointChoice, Setlist, SongSource, Transition};
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::setlist::{AppAccess, Loaded, SetlistView, V2State, current_path, open_path};

const BUNDLE_VERSION: u32 = 1;
const MANIFEST_NAME: &str = "manifest.json";
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;
const MAX_AUDIO_BYTES: u64 = 2 * 1024 * 1024 * 1024;

#[derive(Debug, Serialize)]
pub struct BundleExported {
    pub path: String,
    pub songs: usize,
    pub transitions: usize,
    pub media: usize,
    pub grids: usize,
    pub stems: usize,
}

#[derive(Debug, Serialize)]
pub struct BundleImported {
    pub view: SetlistView,
    pub setlist_path: String,
    pub songs_extracted: usize,
    pub transitions_saved: usize,
    pub transitions_reused: usize,
    pub media_restored: usize,
    pub grids_set: usize,
    pub stems_restored: usize,
    pub notes: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundleManifest {
    version: u32,
    setlist_file: String,
    setlist_name: String,
    #[serde(default)]
    songs: Vec<BundledSong>,
    #[serde(default)]
    transitions: Vec<BundledTransition>,
    #[serde(default)]
    media: Vec<BundledMedia>,
    #[serde(default)]
    grids: Vec<BundledGrid>,
    #[serde(default)]
    stems: Vec<BundledStemSet>,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundledSong {
    hash: String,
    file: String,
    archive_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundledTransition {
    id: String,
    from_hash: String,
    to_hash: String,
    is_default: bool,
    archive_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundledMedia {
    hash: String,
    file: String,
    archive_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundledGrid {
    hash: String,
    file: String,
    bpm: f64,
    downbeat_sec: f64,
}

#[derive(Debug, Serialize, Deserialize)]
struct BundledStemSet {
    hash: String,
    archive_dir: String,
    files: Vec<String>,
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn arm(path: PathBuf) -> Self {
        Self(Some(path))
    }

    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn create(parent: &Path, prefix: &str) -> Result<Self, String> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        for _ in 0..32 {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(".{prefix}-{}-{}", std::process::id(), n));
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
        Err(format!("could not create a temporary staging directory in {}", parent.display()))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_unique_temp_file(dir: &Path, stem: &str) -> Result<(PathBuf, File), String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for _ in 0..32 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{stem}.{}.{}.tmp", std::process::id(), n));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!("could not create a unique temporary file in {}", dir.display()))
}

fn unique_audio_filename(used: &mut HashSet<String>, raw_name: &str, hash: &str) -> String {
    let base_name = Path::new(raw_name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem_raw, ext_raw) = match base_name.rsplit_once('.') {
        Some((s, e)) if !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()) => (s, e.to_ascii_lowercase()),
        _ => (base_name.as_str(), "flac".to_string()),
    };
    let stem = mix_engine::safe_file_name(stem_raw, "song");
    let candidate = format!("{stem}.{ext_raw}");
    if used.insert(candidate.to_ascii_lowercase()) {
        return candidate;
    }
    let short: String = hash.chars().take(8).collect();
    let mut suffix = 1usize;
    loop {
        let disambig = if suffix == 1 {
            format!("{stem}_{short}.{ext_raw}")
        } else {
            format!("{stem}_{short}_{suffix}.{ext_raw}")
        };
        if used.insert(disambig.to_ascii_lowercase()) {
            return disambig;
        }
        suffix += 1;
    }
}

fn is_usable_hash(hash: &str) -> bool {
    !hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn export_bundle_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    dest_path: String,
    include_songs: bool,
    include_stems: bool,
) -> Result<BundleExported, String> {
    let set_path = current_path(v2)?;
    let loaded = Loaded::open(v2, app, &set_path)?;
    let songs_src = loaded.songs();

    let dest = PathBuf::from(&dest_path);
    if dest.as_os_str().is_empty() || dest.file_name().is_none() {
        return Err("bundle destination path is empty".into());
    }
    let dest_parent = dest.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dest_parent).map_err(|e| format!("{}: {e}", dest_parent.display()))?;

    // 1. Collect referenced song hashes (deduplicated) and optionally their audio files.
    let mut song_hashes = HashSet::new();
    let mut used_song_names = HashSet::new();
    let mut songs = Vec::new();
    let mut song_files: Vec<(String, PathBuf)> = Vec::new();
    for entry in &loaded.set.entries {
        if !song_hashes.insert(entry.hash.clone()) {
            continue;
        }
        if !include_songs {
            continue;
        }
        let Some(info) = songs_src.song(&entry.hash) else {
            return Err(format!("cannot bundle setlist: missing song `{}` ({})", entry.file, entry.hash));
        };
        if !info.path.is_file() {
            return Err(format!("cannot bundle setlist: song file `{}` does not exist on disk", info.path.display()));
        }
        let raw_name =
            info.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| entry.file.clone());
        let file_name = unique_audio_filename(&mut used_song_names, &raw_name, &entry.hash);
        let archive_path = format!("songs/{file_name}");
        song_files.push((archive_path.clone(), info.path.clone()));
        songs.push(BundledSong { hash: entry.hash.clone(), file: entry.file.clone(), archive_path });
    }

    // 2. Collect saved transitions: all variants for adjacent song pairs + any pinned IDs.
    let mut transitions_map: BTreeMap<String, Transition> = BTreeMap::new();
    for pair in loaded.set.entries.windows(2) {
        for t in loaded.store.variants(&pair[0].hash, &pair[1].hash) {
            transitions_map.entry(t.id.clone()).or_insert_with(|| (*t).clone());
        }
    }
    for entry in &loaded.set.entries {
        if let JointChoice::Transition(id) = &entry.out
            && !transitions_map.contains_key(id)
        {
            let Some(t) = loaded.store.get(id) else {
                return Err(format!("cannot bundle setlist: pinned transition `{id}` is missing from the library"));
            };
            transitions_map.insert(t.id.clone(), t.clone());
        }
    }
    let transitions_list: Vec<Transition> = transitions_map.into_values().collect();
    let mut transitions = Vec::with_capacity(transitions_list.len());
    let mut all_hashes: BTreeSet<String> = song_hashes.iter().cloned().collect();
    for t in &transitions_list {
        all_hashes.insert(t.from.hash.clone());
        all_hashes.insert(t.to.hash.clone());
        transitions.push(BundledTransition {
            id: t.id.clone(),
            from_hash: t.from.hash.clone(),
            to_hash: t.to.hash.clone(),
            is_default: t.is_default,
            archive_path: format!("transitions/{}.trans", t.id),
        });
    }

    // 3. Collect extra clip audio files referenced by bundled transitions and by the songs'
    //    track edits.
    let mut seen_media = HashSet::new();
    let mut media = Vec::new();
    let mut media_files: Vec<(String, PathBuf)> = Vec::new();
    let clip_lists = transitions_list.iter().map(|t| &t.clips).chain(loaded.set.entries.iter().map(|e| &e.edit.clips));
    for clips in clip_lists {
        for clip in clips {
            all_hashes.insert(clip.hash.clone());
            if song_hashes.contains(&clip.hash) || !seen_media.insert(clip.hash.clone()) {
                continue;
            }
            if !is_usable_hash(&clip.hash) {
                return Err(format!(
                    "cannot bundle setlist: extra clip `{}` has invalid hash `{}`",
                    clip.file, clip.hash
                ));
            }
            let source =
                loaded.store.media_file(&clip.hash).or_else(|| songs_src.song(&clip.hash).map(|s| s.path)).ok_or_else(
                    || format!("cannot bundle setlist: missing extra clip audio `{}` ({})", clip.file, clip.hash),
                )?;
            if !source.is_file() {
                return Err(format!("cannot bundle setlist: clip file `{}` does not exist on disk", source.display()));
            }
            let ext = source
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| "flac".to_string());
            let archive_path = format!("media/{}.{ext}", clip.hash);
            media_files.push((archive_path.clone(), source));
            media.push(BundledMedia { hash: clip.hash.clone(), file: clip.file.clone(), archive_path });
        }
    }

    // 4. Collect beat-grid overrides for bundled songs, transition targets, and clips.
    let mut grids = Vec::new();
    for hash in &all_hashes {
        if let Some(g) = loaded.grids.get(hash) {
            grids.push(BundledGrid {
                hash: hash.clone(),
                file: g.file.clone(),
                bpm: g.bpm,
                downbeat_sec: g.downbeat_sec,
            });
        }
    }

    // 5. Optionally collect cached stems.
    let mut stems = Vec::new();
    let mut stem_files: Vec<(String, PathBuf)> = Vec::new();
    if include_stems {
        let stem_cache = mix_stems::StemCache::new(app.cache_dir()).map_err(|e| e.to_string())?;
        for hash in &all_hashes {
            let Some(cached) = stem_cache.get_cached(hash) else {
                continue;
            };
            let archive_dir = format!("stems/{hash}");
            let mut file_names = Vec::with_capacity(1 + mix_types::StemKind::ALL.len());
            let meta_src = cached.dir.join("stems.json");
            if !meta_src.is_file() {
                continue;
            }
            file_names.push("stems.json".to_string());
            stem_files.push((format!("{archive_dir}/stems.json"), meta_src));
            for kind in mix_types::StemKind::ALL {
                let name = format!("{}.flac", kind.as_str());
                let p = cached.dir.join(&name);
                if !p.is_file() {
                    continue;
                }
                stem_files.push((format!("{archive_dir}/{name}"), p));
                file_names.push(name);
            }
            if file_names.len() == 1 + mix_types::StemKind::ALL.len() {
                stems.push(BundledStemSet { hash: hash.clone(), archive_dir, files: file_names });
            }
        }
    }

    let safe_set = mix_engine::safe_file_name(&loaded.set.name, "setlist");
    let setlist_file = format!("{safe_set}.set");
    let manifest = BundleManifest {
        version: BUNDLE_VERSION,
        setlist_file: setlist_file.clone(),
        setlist_name: loaded.set.name.clone(),
        songs,
        transitions,
        media,
        grids,
        stems,
    };

    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    let setlist_text = loaded.set.to_text();

    let (tmp_path, tmp_file) = create_unique_temp_file(dest_parent, "bundle")?;
    let mut guard = TempFileGuard::arm(tmp_path.clone());
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);

    let counts = (
        manifest.songs.len(),
        manifest.transitions.len(),
        manifest.media.len(),
        manifest.grids.len(),
        manifest.stems.len(),
    );

    {
        let mut zip = ZipWriter::new(BufWriter::new(tmp_file));
        write_zip_bytes(&mut zip, MANIFEST_NAME, &manifest_bytes, opts)?;
        write_zip_bytes(&mut zip, &setlist_file, setlist_text.as_bytes(), opts)?;
        for t in &transitions_list {
            let path = format!("transitions/{}.trans", t.id);
            write_zip_bytes(&mut zip, &path, t.to_text().as_bytes(), opts)?;
        }
        for (archive_path, src) in &song_files {
            write_zip_file(&mut zip, archive_path, src, opts)?;
        }
        for (archive_path, src) in &media_files {
            write_zip_file(&mut zip, archive_path, src, opts)?;
        }
        for (archive_path, src) in &stem_files {
            write_zip_file(&mut zip, archive_path, src, opts)?;
        }
        let writer = zip.finish().map_err(|e| format!("failed to finalize bundle archive: {e}"))?;
        let file = writer.into_inner().map_err(|e| format!("failed to flush bundle archive: {e}"))?;
        file.sync_all().map_err(|e| format!("failed to sync bundle archive: {e}"))?;
    }

    std::fs::rename(&tmp_path, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    guard.disarm();

    Ok(BundleExported {
        path: dest.to_string_lossy().into_owned(),
        songs: counts.0,
        transitions: counts.1,
        media: counts.2,
        grids: counts.3,
        stems: counts.4,
    })
}

fn write_zip_bytes<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    archive_path: &str,
    bytes: &[u8],
    opts: SimpleFileOptions,
) -> Result<(), String> {
    zip.start_file(archive_path, opts).map_err(|e| format!("zip entry `{archive_path}`: {e}"))?;
    zip.write_all(bytes).map_err(|e| format!("zip write `{archive_path}`: {e}"))
}

fn write_zip_file<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    archive_path: &str,
    src: &Path,
    opts: SimpleFileOptions,
) -> Result<(), String> {
    zip.start_file(archive_path, opts).map_err(|e| format!("zip entry `{archive_path}`: {e}"))?;
    let mut reader = BufReader::new(File::open(src).map_err(|e| format!("{}: {e}", src.display()))?);
    std::io::copy(&mut reader, zip).map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(())
}

fn validate_archive<R: Read + Seek>(archive: &mut ZipArchive<R>) -> Result<(), String> {
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| format!("corrupt bundle entry #{i}: {e}"))?;
        if entry.is_symlink() {
            return Err(format!("unsafe bundle entry `{}`: symlinks are not allowed", entry.name()));
        }
        if entry.enclosed_name().is_none() {
            return Err(format!("unsafe bundle entry `{}`: invalid path", entry.name()));
        }
    }
    Ok(())
}

fn read_zip_string<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str, max_bytes: u64) -> Result<String, String> {
    let file = archive.by_name(name).map_err(|_| format!("bundle is missing `{name}`"))?;
    if file.is_symlink() || file.enclosed_name().is_none() {
        return Err(format!("unsafe bundle entry `{name}`"));
    }
    if file.size() > max_bytes {
        return Err(format!("bundle entry `{name}` exceeds the {} byte limit", max_bytes));
    }
    let mut buf = Vec::new();
    let read = file.take(max_bytes + 1).read_to_end(&mut buf).map_err(|e| format!("{name}: {e}"))?;
    if read as u64 > max_bytes {
        return Err(format!("bundle entry `{name}` exceeds the {} byte limit", max_bytes));
    }
    String::from_utf8(buf).map_err(|e| format!("{name} is not valid UTF-8: {e}"))
}

fn extract_zip_to_file<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    dest: &Path,
    max_bytes: u64,
) -> Result<(), String> {
    let entry = archive.by_name(name).map_err(|_| format!("bundle is missing `{name}`"))?;
    if entry.is_symlink() || entry.enclosed_name().is_none() || entry.is_dir() {
        return Err(format!("unsafe bundle entry `{name}`"));
    }
    if entry.size() > max_bytes {
        return Err(format!("bundle entry `{name}` exceeds the {} byte limit", max_bytes));
    }
    let mut out = BufWriter::new(
        OpenOptions::new().write(true).create_new(true).open(dest).map_err(|e| format!("{}: {e}", dest.display()))?,
    );
    let copied = std::io::copy(&mut entry.take(max_bytes + 1), &mut out).map_err(|e| format!("{name}: {e}"))?;
    if copied > max_bytes {
        return Err(format!("bundle entry `{name}` exceeds the {} byte limit", max_bytes));
    }
    out.flush().map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(())
}

fn unique_dest_folder(dest_dir: &Path, base: &str) -> Result<String, String> {
    if !dest_dir.join(base).exists() {
        return Ok(base.to_string());
    }
    for idx in 2..1000usize {
        let candidate = format!("{base} ({idx})");
        if !dest_dir.join(&candidate).exists() {
            return Ok(candidate);
        }
    }
    Err(format!("too many `{base}` folders already exist in {}", dest_dir.display()))
}

pub fn import_bundle_impl(
    v2: &V2State,
    app: &dyn AppAccess,
    bundle_path: String,
    dest_dir: String,
) -> Result<BundleImported, String> {
    let _one = v2.one_change();

    let bundle_file = File::open(&bundle_path).map_err(|e| format!("{bundle_path}: {e}"))?;
    let mut archive = ZipArchive::new(BufReader::new(bundle_file))
        .map_err(|e| format!("{bundle_path} is not a valid bundle: {e}"))?;
    validate_archive(&mut archive)?;

    let manifest_raw = read_zip_string(&mut archive, MANIFEST_NAME, MAX_MANIFEST_BYTES)?;
    let manifest: BundleManifest =
        serde_json::from_str(&manifest_raw).map_err(|e| format!("invalid bundle manifest: {e}"))?;
    if manifest.version != BUNDLE_VERSION {
        return Err(format!(
            "bundle version {} is newer than this app supports (expected {})",
            manifest.version, BUNDLE_VERSION
        ));
    }

    let set_raw = read_zip_string(&mut archive, &manifest.setlist_file, MAX_TEXT_BYTES)?;
    let mut set = Setlist::parse(&set_raw).map_err(|e| format!("bundle setlist `{}`: {e}", manifest.setlist_file))?;
    if set.name.trim().is_empty() && !manifest.setlist_name.trim().is_empty() {
        set.name = manifest.setlist_name.clone();
    }

    let dest_root = PathBuf::from(&dest_dir);
    if dest_root.as_os_str().is_empty() {
        return Err("destination folder is empty".into());
    }
    std::fs::create_dir_all(&dest_root).map_err(|e| format!("{}: {e}", dest_root.display()))?;
    let safe_base = mix_engine::safe_file_name(&set.name, "setlist");
    let folder = unique_dest_folder(&dest_root, &safe_base)?;
    let bundle_dir = mix_types::fsx::create_dir_within(&dest_root, &[&folder]).map_err(|e| e.to_string())?;

    let cache_dir = app.cache_dir();
    let cache = mix_analysis::AnalysisCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
    let existing_ready: HashSet<String> = app
        .entries()?
        .into_iter()
        .filter(|e| e.status == mix_library::LibraryTrackStatus::Ready)
        .filter_map(|e| e.content_hash)
        .collect();

    // 1. Extract and verify any bundled songs into `<dest>/<folder>/Audio/`, populating analysis cache.
    let mut used_audio_names = HashSet::new();
    let mut extracted_paths = Vec::with_capacity(manifest.songs.len());
    if !manifest.songs.is_empty() {
        let audio_dir = mix_types::fsx::create_dir_within(&bundle_dir, &["Audio"]).map_err(|e| e.to_string())?;
        for song in &manifest.songs {
            if !is_usable_hash(&song.hash) {
                return Err(format!("invalid song hash `{}` in bundle manifest", song.hash));
            }
            let rel = Path::new(&song.archive_path);
            if !rel.starts_with("songs") || rel.file_name().is_none() {
                return Err(format!("invalid bundled song path `{}`", song.archive_path));
            }
            let target_name = unique_audio_filename(&mut used_audio_names, &song.archive_path, &song.hash);
            let (tmp_path, _) = create_unique_temp_file(&audio_dir, "song")?;
            let mut tmp_guard = TempFileGuard::arm(tmp_path.clone());
            std::fs::remove_file(&tmp_path).map_err(|e| format!("{}: {e}", tmp_path.display()))?;
            extract_zip_to_file(&mut archive, &song.archive_path, &tmp_path, MAX_AUDIO_BYTES)?;
            let actual = fingerprint_file(&tmp_path).map_err(|e| format!("{}: {e}", song.file))?;
            if actual != song.hash {
                return Err(format!(
                    "bundled song `{}` failed integrity check (expected {}, got {actual})",
                    song.file, song.hash
                ));
            }
            let final_path = audio_dir.join(&target_name);
            std::fs::rename(&tmp_path, &final_path).map_err(|e| format!("{}: {e}", final_path.display()))?;
            tmp_guard.disarm();

            // Populate analysis cache now so imported songs are immediately Ready in the library.
            let track_id = final_path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| song.hash.clone());
            if !existing_ready.contains(&song.hash)
                && cache.try_load_cached_meta(track_id.clone(), &final_path).ok().flatten().is_none()
            {
                cache
                    .load_or_analyze_meta(track_id, &final_path)
                    .map_err(|e| format!("failed analyzing `{}`: {e}", final_path.display()))?;
            }
            extracted_paths.push(final_path);
        }
    }

    // 2. Restore optional stems before registering songs so stem cache status is picked up.
    let mut stems_restored = 0usize;
    if !manifest.stems.is_empty() {
        let stem_cache = mix_stems::StemCache::new(cache_dir.clone()).map_err(|e| e.to_string())?;
        for stem_set in &manifest.stems {
            let entry_dir = stem_cache.entry_dir(&stem_set.hash).map_err(|e| e.to_string())?;
            let expected_archive_dir = format!("stems/{}", stem_set.hash);
            if stem_set.archive_dir != expected_archive_dir {
                return Err(format!("invalid stem archive path `{}`", stem_set.archive_dir));
            }
            if stem_cache.get_cached(&stem_set.hash).is_some() {
                continue;
            }
            let staging = TempDirGuard::create(&cache_dir, "bundle-stems")?;
            let expected_meta_name = "stems.json";
            for file_name in &stem_set.files {
                if Path::new(file_name).components().count() != 1 {
                    return Err(format!("unsafe stem filename `{file_name}`"));
                }
                let archive_entry = format!("{}/{file_name}", stem_set.archive_dir);
                let limit = if file_name == expected_meta_name { MAX_TEXT_BYTES } else { MAX_AUDIO_BYTES };
                extract_zip_to_file(&mut archive, &archive_entry, &staging.path().join(file_name), limit)?;
            }
            let meta_raw = std::fs::read_to_string(staging.path().join(expected_meta_name))
                .map_err(|e| format!("bundle stem metadata `{}`: {e}", stem_set.hash))?;
            let meta: mix_stems::CachedStemMetadata = serde_json::from_str(&meta_raw)
                .map_err(|e| format!("invalid stem metadata `{}`: {e}", stem_set.hash))?;
            if meta.content_hash != stem_set.hash {
                return Err(format!("stem metadata mismatch for `{}`", stem_set.hash));
            }
            for kind in mix_types::StemKind::ALL {
                let p = staging.path().join(format!("{}.flac", kind.as_str()));
                if !p.is_file() {
                    return Err(format!("bundle stems for `{}` are missing `{}.flac`", stem_set.hash, kind.as_str()));
                }
            }
            std::fs::create_dir_all(&entry_dir).map_err(|e| format!("{}: {e}", entry_dir.display()))?;
            for kind in mix_types::StemKind::ALL {
                let name = format!("{}.flac", kind.as_str());
                let bytes = std::fs::read(staging.path().join(&name)).map_err(|e| e.to_string())?;
                mix_types::write_replace(entry_dir.join(&name), bytes).map_err(|e| e.to_string())?;
            }
            mix_types::write_replace(entry_dir.join(expected_meta_name), meta_raw.as_bytes())
                .map_err(|e| e.to_string())?;
            stems_restored += 1;
        }
    }

    // 3. Register songs with the app's library immediately.
    if !extracted_paths.is_empty() {
        app.import_songs(&extracted_paths, Some(&set.name))?;
    }

    // 4. Restore extra clip media into `<v2>/transitions/media/`.
    let mut store = v2.store()?;
    let mut media_restored = 0usize;
    if !manifest.media.is_empty() {
        let staging = TempDirGuard::create(&v2.workspace_dir(), "bundle-media")?;
        for m in &manifest.media {
            if !is_usable_hash(&m.hash) {
                return Err(format!("invalid clip hash `{}` in bundle manifest", m.hash));
            }
            if store.media_file(&m.hash).is_some() {
                continue;
            }
            let rel = Path::new(&m.archive_path);
            if !rel.starts_with("media") {
                return Err(format!("invalid bundled media path `{}`", m.archive_path));
            }
            let ext = rel
                .extension()
                .and_then(|e| e.to_str())
                .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
                .unwrap_or("flac");
            let staged = staging.path().join(format!("{}.{ext}", m.hash));
            extract_zip_to_file(&mut archive, &m.archive_path, &staged, MAX_AUDIO_BYTES)?;
            let actual = fingerprint_file(&staged).map_err(|e| format!("{}: {e}", m.file))?;
            if actual != m.hash {
                return Err(format!(
                    "bundled clip `{}` failed integrity check (expected {}, got {actual})",
                    m.file, m.hash
                ));
            }
            store.keep_media(&m.hash, &staged).map_err(|e| e.to_string())?;
            media_restored += 1;
        }
    }

    // 5. Import saved transitions, preserving existing defaults on Machine B while remapping IDs.
    let mut notes = Vec::new();
    let mut existing_defaults: HashMap<(String, String), String> = HashMap::new();
    for t in store.all() {
        let pair = (t.from.hash.clone(), t.to.hash.clone());
        if !existing_defaults.contains_key(&pair)
            && let Some(def) = store.default_for(&pair.0, &pair.1)
        {
            existing_defaults.insert(pair, def.id.clone());
        }
    }

    let mut id_map: HashMap<String, String> = HashMap::new();
    let mut imported_defaults: HashMap<(String, String), String> = HashMap::new();
    let mut transitions_saved = 0usize;
    let mut transitions_reused = 0usize;

    for bt in &manifest.transitions {
        if !mix_set::is_valid_id(&bt.id) {
            return Err(format!("invalid transition id `{}` in bundle manifest", bt.id));
        }
        let raw = read_zip_string(&mut archive, &bt.archive_path, MAX_TEXT_BYTES)?;
        let mut t = Transition::parse(&raw).map_err(|e| format!("transition `{}`: {e}", bt.id))?;
        if t.id != bt.id {
            return Err(format!("transition `{}` id mismatch (`{}`)", bt.id, t.id));
        }
        let pair = (t.from.hash.clone(), t.to.hash.clone());
        if t.is_default {
            imported_defaults.insert(pair.clone(), bt.id.clone());
        }
        let orig_name = t.name.clone();
        if let Some(existing) = store.get(&t.id) {
            if existing.same_as(&t) {
                id_map.insert(bt.id.clone(), existing.id.clone());
                transitions_reused += 1;
                continue;
            }
            if let Some(same) = store.find_same(&t) {
                let same_id = same.id.clone();
                let same_name = same.name.clone();
                id_map.insert(bt.id.clone(), same_id.clone());
                transitions_reused += 1;
                notes.push(format!(
                    "Transition \"{orig_name}\" ({}) reused identical \"{same_name}\" ({same_id})",
                    bt.id
                ));
                continue;
            }
            // Genuine ID collision with a different transition on Machine B: mint a new ID.
            t.id.clear();
            t.revision = 0;
            if existing_defaults.contains_key(&pair) {
                t.is_default = false;
            }
            let new_id = store.save(t).map_err(|e| e.to_string())?;
            transitions_saved += 1;
            id_map.insert(bt.id.clone(), new_id.clone());
            notes.push(format!(
                "Transition \"{orig_name}\" saved as {new_id} ({} already belonged to a different transition)",
                bt.id
            ));
        } else if let Some(same) = store.find_same(&t) {
            let same_id = same.id.clone();
            id_map.insert(bt.id.clone(), same_id);
            transitions_reused += 1;
        } else {
            if existing_defaults.contains_key(&pair) {
                t.is_default = false;
            }
            let saved_id = store.save(t).map_err(|e| e.to_string())?;
            transitions_saved += 1;
            id_map.insert(bt.id.clone(), saved_id);
        }
    }

    // Rewrite pinned IDs when remapped, and pin any `Resolve` joint if Machine B kept a different
    // default for that song pair so the imported setlist sounds identical to Machine A.
    let len = set.entries.len();
    for i in 0..len {
        match &set.entries[i].out {
            JointChoice::Transition(old_id) => {
                if let Some(mapped) = id_map.get(old_id) {
                    set.entries[i].out = JointChoice::Transition(mapped.clone());
                }
            }
            JointChoice::Resolve if i + 1 < len => {
                let pair = (set.entries[i].hash.clone(), set.entries[i + 1].hash.clone());
                if let Some(orig_def) = imported_defaults.get(&pair)
                    && let Some(mapped_def) = id_map.get(orig_def)
                {
                    let b_def = store.default_for(&pair.0, &pair.1).map(|d| d.id.as_str());
                    if b_def != Some(mapped_def.as_str()) {
                        set.entries[i].out = JointChoice::Transition(mapped_def.clone());
                    }
                }
            }
            JointChoice::Resolve | JointChoice::Auto => {}
        }
    }

    // 6. Restore beat-grid overrides where absent on Machine B.
    let mut grids = v2.grids()?;
    let mut grids_set = 0usize;
    for g in &manifest.grids {
        match grids.get(&g.hash) {
            None => {
                grids
                    .set(&g.hash, GridOverride { file: g.file.clone(), bpm: g.bpm, downbeat_sec: g.downbeat_sec })
                    .map_err(|e| e.to_string())?;
                grids_set += 1;
            }
            Some(existing)
                if (existing.bpm - g.bpm).abs() < 1e-6 && (existing.downbeat_sec - g.downbeat_sec).abs() < 1e-6 => {}
            Some(existing) => {
                notes.push(format!(
                    "{}: kept your existing beat grid ({:.2} BPM, downbeat {:.3}s); bundle had {:.2} BPM",
                    g.file, existing.bpm, existing.downbeat_sec, g.bpm
                ));
            }
        }
    }

    // 7. Note any unbundled songs that are not yet in Machine B's library.
    if manifest.songs.is_empty() {
        let mut noted = HashSet::new();
        for entry in &set.entries {
            if !existing_ready.contains(&entry.hash) && noted.insert(entry.hash.clone()) {
                notes.push(format!(
                    "Song `{}` ({}) was not bundled and is not in your library yet; add your local FLAC copy to play or render.",
                    entry.file, entry.hash
                ));
            }
        }
    }

    // 8. Write `.set` into `<dest>/<folder>/` and open it cleanly.
    use mix_types::Ctx;
    let setlist_path = bundle_dir.join(format!("{safe_base}.set"));
    mix_types::write_replace(&setlist_path, set.to_text()).ctx(format!("writing {}", setlist_path.display()))?;
    v2.invalidate_caches();
    let view = open_path(v2, app, setlist_path.clone())?;

    Ok(BundleImported {
        view,
        setlist_path: setlist_path.to_string_lossy().into_owned(),
        songs_extracted: extracted_paths.len(),
        transitions_saved,
        transitions_reused,
        media_restored,
        grids_set,
        stems_restored,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use mix_set::{Clip, GridOverride, JointChoice, Setlist, SongRef, Transition, TransitionStore};

    use super::*;

    struct Machine {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        v2: V2State,
        entries: Mutex<Vec<mix_library::LibraryEntry>>,
        cache: PathBuf,
    }

    impl Machine {
        fn new(name: &str) -> Self {
            let tmp = tempfile::Builder::new().prefix(&format!("djmix-bundle-{name}-")).tempdir().unwrap();
            let root = tmp.path().to_path_buf();
            let v2 = V2State::with_dir(root.join("v2data"));
            let cache = root.join("cache");
            Self { _tmp: tmp, root, v2, entries: Mutex::new(Vec::new()), cache }
        }

        fn add_song_file(&self, name: &str, bytes: &[u8], bpm: f64, frames: u64) -> (PathBuf, String) {
            let music = self.root.join("music");
            std::fs::create_dir_all(&music).unwrap();
            let path = music.join(name);
            std::fs::write(&path, bytes).unwrap();
            let hash = fingerprint_file(&path).unwrap();
            seed_analysis(&self.cache, &path, bpm, frames, 44_100);
            let entry: mix_library::LibraryEntry = serde_json::from_value(serde_json::json!({
                "path": path.to_string_lossy(),
                "title": name.trim_end_matches(".flac"),
                "artist": "Test Artist",
                "duration_sec": frames as f64 / 44_100.0,
                "bpm": bpm,
                "first_downbeat_sec": 0.0,
                "key": null,
                "integrated_lufs": -14.0,
                "status": "Ready",
                "error": null,
                "added_at_ms": 0,
                "content_hash": hash,
            }))
            .unwrap();
            self.entries.lock().unwrap().push(entry);
            (path, hash)
        }
    }

    impl AppAccess for Machine {
        fn entries(&self) -> Result<Vec<mix_library::LibraryEntry>, String> {
            Ok(self.entries.lock().unwrap().clone())
        }

        fn cache_dir(&self) -> PathBuf {
            self.cache.clone()
        }

        fn import_songs(&self, paths: &[PathBuf], _folder: Option<&str>) -> Result<(), String> {
            let cache = mix_analysis::AnalysisCache::new(self.cache.clone()).map_err(|e| e.to_string())?;
            let mut entries = self.entries.lock().unwrap();
            for p in paths {
                let hash = fingerprint_file(p).map_err(|e| e.to_string())?;
                if entries.iter().any(|e| e.content_hash.as_deref() == Some(hash.as_str())) {
                    continue;
                }
                let title = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Track".into());
                let meta = cache.try_load_cached_meta(title.clone(), p).ok().flatten();
                let (bpm, downbeat, dur) = match meta {
                    Some(m) => (
                        Some(m.asset.beatgrid.bpm),
                        Some(m.asset.beatgrid.first_downbeat_sec),
                        Some(m.asset.duration_samples as f64 / m.asset.sample_rate.max(1) as f64),
                    ),
                    None => (None, None, None),
                };
                entries.push(
                    serde_json::from_value(serde_json::json!({
                        "path": p.to_string_lossy(),
                        "title": title,
                        "artist": null,
                        "duration_sec": dur,
                        "bpm": bpm,
                        "first_downbeat_sec": downbeat,
                        "key": null,
                        "integrated_lufs": -14.0,
                        "status": "Ready",
                        "error": null,
                        "added_at_ms": 0,
                        "content_hash": hash,
                    }))
                    .unwrap(),
                );
            }
            Ok(())
        }
    }

    fn seed_analysis(cache: &Path, flac: &Path, bpm: f64, frames: u64, sample_rate: u32) {
        let hash = fingerprint_file(flac).unwrap();
        let json = serde_json::json!({
            "analysis_version": mix_analysis::ANALYSIS_VERSION,
            "asset": {
                "id": "t",
                "path": flac.to_string_lossy(),
                "title": null,
                "artist": null,
                "duration_samples": frames,
                "sample_rate": sample_rate,
                "integrated_lufs": -14.0,
                "beatgrid": {
                    "bpm": bpm,
                    "first_downbeat_sec": 0.0,
                    "time_signature": [4, 4],
                    "key": null,
                    "custom_beats_sec": null
                }
            },
            "peaks": { "samples_per_bucket": 512, "has_bands": false, "buckets": [] }
        });
        std::fs::create_dir_all(cache).unwrap();
        std::fs::write(cache.join(format!("{hash}.json")), json.to_string()).unwrap();
    }

    fn seed_stems(cache: &Path, hash: &str) {
        let stem_cache = mix_stems::StemCache::new(cache).unwrap();
        let dir = stem_cache.entry_dir(hash).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        for kind in mix_types::StemKind::ALL {
            std::fs::write(dir.join(format!("{}.flac", kind.as_str())), format!("stem-{}", kind.as_str())).unwrap();
        }
        let meta = serde_json::json!({
            "content_hash": hash,
            "model": "htdemucs",
            "provider": "CpuSimd",
            "sample_rate": 44100,
            "frames": 44100,
            "elapsed_ms": 12
        });
        std::fs::write(dir.join("stems.json"), meta.to_string()).unwrap();
    }

    fn sample_transition(id: &str, name: &str, from_hash: &str, to_hash: &str, length: f64) -> Transition {
        Transition {
            id: id.into(),
            name: name.into(),
            revision: 1,
            is_default: false,
            from: SongRef { hash: from_hash.into(), file: "a.flac".into(), bpm: 120.0, downbeat_sec: 0.0 },
            to: SongRef { hash: to_hash.into(), file: "b.flac".into(), bpm: 120.0, downbeat_sec: 0.0 },
            exit: 128.0,
            entry: 0.0,
            length,
            tempo: mix_set::TempoChange { start: 0.0, end: length, curve: mix_set::TempoCurve::Linear },
            fx: vec![],
            from_effects: vec![mix_dsl::parse_effect_stmt("ramp eq.low from 100% at 0b to 0% at 16b").unwrap()],
            to_effects: vec![],
            stems: vec![],
            clips: vec![],
        }
    }

    #[test]
    fn roundtrip_bundle_transfers_songs_transitions_clips_grids_and_stems() {
        let a = Machine::new("A");
        let (_, hash_a) = a.add_song_file("Opening.flac", b"audio-song-a", 120.0, 5_644_800);
        let (_, hash_b) = a.add_song_file("Middle.flac", b"audio-song-b", 120.0, 5_644_800);
        let (_, hash_c) = a.add_song_file("Finale.flac", b"audio-song-c", 120.0, 5_644_800);

        // Prepare extra clip audio in transitions/media + cached stems for song A.
        let clip_src = a.root.join("acapella.flac");
        std::fs::write(&clip_src, b"acapella-clip-audio").unwrap();
        let clip_hash = fingerprint_file(&clip_src).unwrap();
        seed_stems(&a.cache, &hash_a);

        let mut store_a = TransitionStore::open(a.v2.transitions_dir()).unwrap();
        store_a.keep_media(&clip_hash, &clip_src).unwrap();

        // Pair (A, B) has two variants: default and pinned Alt.
        let mut t1 = sample_transition("tr_pair1_def", "A into B default", &hash_a, &hash_b, 16.0);
        t1.is_default = true;
        t1.clips.push(Clip {
            file: "acapella.flac".into(),
            hash: clip_hash.clone(),
            bpm: 120.0,
            downbeat_sec: 0.0,
            start: 4.0,
            cue: 0.0,
            duration: 8.0,
            props: vec![],
            effects: vec![],
        });
        let t1_id = store_a.save(t1).unwrap();
        let t1_alt = sample_transition("tr_pair1_alt", "A into B alt", &hash_a, &hash_b, 32.0);
        let t1_alt_id = store_a.save(t1_alt).unwrap();

        // Pair (B, C) uses its default transition.
        let mut t2 = sample_transition("tr_pair2_def", "B into C default", &hash_b, &hash_c, 24.0);
        t2.is_default = true;
        let t2_id = store_a.save(t2).unwrap();

        // Set a grid override for song B.
        let mut grids_a = a.v2.grids().unwrap();
        grids_a.set(&hash_b, GridOverride { file: "Middle.flac".into(), bpm: 126.0, downbeat_sec: 0.25 }).unwrap();

        let mut set_a = Setlist::new("Saturday Club");
        set_a.master_bpm = Some(124.0);
        set_a.entries = vec![
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 1,
                hash: hash_a.clone(),
                file: "Opening.flac".into(),
                bpm: None,
                out: JointChoice::Transition(t1_alt_id.clone()),
            },
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 2,
                hash: hash_b.clone(),
                file: "Middle.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 3,
                hash: hash_c.clone(),
                file: "Finale.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
        ];
        let set_a_path = a.root.join("Saturday Club.set");
        mix_types::write_replace(&set_a_path, set_a.to_text()).unwrap();
        crate::setlist::setlist_open_impl(&a.v2, &a, set_a_path.to_string_lossy().into_owned()).unwrap();

        let loaded_a = Loaded::open(&a.v2, &a, &set_a_path).unwrap();
        let compiled_a = mix_set::compile_setlist(&loaded_a.set, &loaded_a.store, &loaded_a.songs()).unwrap();

        // Export bundle WITH songs and stems.
        let bundle_path = a.root.join("Saturday Club.djmix.zip");
        let exported = export_bundle_impl(&a.v2, &a, bundle_path.to_string_lossy().into_owned(), true, true).unwrap();
        assert_eq!(
            (exported.songs, exported.transitions, exported.media, exported.grids, exported.stems),
            (3, 3, 1, 1, 1)
        );

        // Machine B: completely empty library, store, grids, stems, EXCEPT an unrelated colliding
        // transition sharing ID `tr_pair2_def` for a different song pair!
        let b = Machine::new("B");
        let mut store_b_pre = TransitionStore::open(b.v2.transitions_dir()).unwrap();
        store_b_pre.save(sample_transition(&t2_id, "Unrelated collision", "xx", "yy", 20.0)).unwrap();

        // Seed Machine B's analysis cache? No — seed ONLY song hashes? Wait: in unit test `bytes`
        // are dummy non-FLAC bytes, so seed analysis metadata into Machine B's cache? Wait: let's
        // test both! Actually on real machines `cache.load_or_analyze_meta` runs when unseeded;
        // in fast unit tests using dummy bytes we seed B's cache so decoding dummy `"audio-song-*"`
        // as FLAC isn't invoked. Still, stems, store, grids, library entries are all completely empty!
        seed_analysis(
            &b.cache,
            &{
                let p = b.root.join("tmp_a");
                std::fs::write(&p, b"audio-song-a").unwrap();
                p
            },
            120.0,
            5_644_800,
            44_100,
        );
        seed_analysis(
            &b.cache,
            &{
                let p = b.root.join("tmp_b");
                std::fs::write(&p, b"audio-song-b").unwrap();
                p
            },
            120.0,
            5_644_800,
            44_100,
        );
        seed_analysis(
            &b.cache,
            &{
                let p = b.root.join("tmp_c");
                std::fs::write(&p, b"audio-song-c").unwrap();
                p
            },
            120.0,
            5_644_800,
            44_100,
        );

        let dest_dir = b.root.join("Sets");
        let imported = import_bundle_impl(
            &b.v2,
            &b,
            bundle_path.to_string_lossy().into_owned(),
            dest_dir.to_string_lossy().into_owned(),
        )
        .unwrap();
        assert_eq!(imported.songs_extracted, 3);
        assert_eq!(imported.transitions_saved, 3);
        assert_eq!(imported.transitions_reused, 0);
        assert_eq!(imported.media_restored, 1);
        assert_eq!(imported.grids_set, 1);
        assert_eq!(imported.stems_restored, 1);
        assert!(imported.notes.iter().any(|n| n.contains(&t2_id)), "{:?}", imported.notes);

        // Compile imported setlist on Machine B and verify transition lengths, clip counts, variants, and grid.
        let loaded_b = Loaded::open(&b.v2, &b, Path::new(&imported.setlist_path)).unwrap();
        let compiled_b = mix_set::compile_setlist(&loaded_b.set, &loaded_b.store, &loaded_b.songs()).unwrap();
        assert_eq!(compiled_b.joints.len(), compiled_a.joints.len());
        for (ja, jb) in compiled_a.joints.iter().zip(&compiled_b.joints) {
            assert!(
                ja.transition.same_as(&jb.transition),
                "joint mismatch:\nA: {:?}\nB: {:?}",
                ja.transition,
                jb.transition
            );
        }
        // Both variants for pair (A, B) exist on Machine B, including default t1_id with its media clip!
        assert_eq!(loaded_b.store.variants(&hash_a, &hash_b).len(), 2);
        assert!(loaded_b.store.get(&t1_id).is_some());
        assert!(loaded_b.store.media_file(&clip_hash).is_some());
        assert_eq!(loaded_b.grids.get(&hash_b).unwrap().bpm, 126.0);
        assert!(mix_stems::StemCache::new(&b.cache).unwrap().get_cached(&hash_a).is_some());
    }

    #[test]
    fn import_rejects_zip_slip_entries() {
        let b = Machine::new("slip");
        let evil_zip = b.root.join("evil.djmix.zip");
        {
            let mut zip = ZipWriter::new(File::create(&evil_zip).unwrap());
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("../escape.txt", opts).unwrap();
            zip.write_all(b"boom").unwrap();
            zip.finish().unwrap();
        }
        let err = import_bundle_impl(
            &b.v2,
            &b,
            evil_zip.to_string_lossy().into_owned(),
            b.root.join("dest").to_string_lossy().into_owned(),
        )
        .unwrap_err();
        assert!(err.contains("unsafe bundle entry"), "{err}");
    }

    #[test]
    fn duplicate_filenames_disambiguate_cleanly() {
        let mut used = HashSet::new();
        let mut h1 = HashMap::new();
        h1.insert(0, unique_audio_filename(&mut used, "Intro.flac", "aaaa1111bbbb2222"));
        h1.insert(1, unique_audio_filename(&mut used, "Intro.flac", "cccc3333dddd4444"));
        assert_eq!(h1[&0], "Intro.flac");
        assert_eq!(h1[&1], "Intro_cccc3333.flac");
    }

    fn write_test_flac(path: &Path, bpm: f64, beats: usize, freq_hz: f64) {
        let sr = 44_100_u32;
        let total = ((beats as f64 * 60.0 / bpm + 0.5) * sr as f64).ceil() as usize;
        let mut buf = vec![0.0_f64; total];
        for beat in 0..beats {
            let s0 = ((beat as f64 * 60.0 / bpm) * sr as f64).round() as usize;
            for k in 0..1600 {
                if s0 + k < total {
                    let t = k as f64 / sr as f64;
                    buf[s0 + k] = 0.5 * (-t * 16.0).exp() * (2.0 * std::f64::consts::PI * freq_hz * t).sin();
                }
            }
        }
        mix_analysis::encode_flac_24bit(path, sr, &buf, &buf).unwrap();
    }

    #[test]
    fn real_flac_bundle_imports_onto_clean_machine_without_preseeded_cache() {
        let a = Machine::new("realA");
        let music = a.root.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let fa = music.join("One.flac");
        let fb = music.join("Two.flac");
        write_test_flac(&fa, 128.0, 64, 90.0);
        write_test_flac(&fb, 128.0, 64, 115.0);
        let cache_a = mix_analysis::AnalysisCache::new(a.cache.clone()).unwrap();
        let meta_a = cache_a.load_or_analyze_meta("One".into(), &fa).unwrap();
        let meta_b = cache_a.load_or_analyze_meta("Two".into(), &fb).unwrap();
        let ha = fingerprint_file(&fa).unwrap();
        let hb = fingerprint_file(&fb).unwrap();
        for (p, title, meta, h) in [(&fa, "One", &meta_a, &ha), (&fb, "Two", &meta_b, &hb)] {
            a.entries.lock().unwrap().push(
                serde_json::from_value(serde_json::json!({
                    "path": p.to_string_lossy(),
                    "title": title,
                    "artist": null,
                    "duration_sec": meta.asset.duration_samples as f64 / meta.asset.sample_rate as f64,
                    "bpm": meta.asset.beatgrid.bpm,
                    "first_downbeat_sec": meta.asset.beatgrid.first_downbeat_sec,
                    "key": null,
                    "integrated_lufs": meta.asset.integrated_lufs,
                    "status": "Ready",
                    "error": null,
                    "added_at_ms": 0,
                    "content_hash": h,
                }))
                .unwrap(),
            );
        }

        let mut store_a = TransitionStore::open(a.v2.transitions_dir()).unwrap();
        let mut tr = sample_transition("tr_real", "One into Two", &ha, &hb, 16.0);
        tr.is_default = true;
        store_a.save(tr).unwrap();

        let mut set_a = Setlist::new("Real Audio Set");
        set_a.entries = vec![
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 1,
                hash: ha,
                file: "One.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 2,
                hash: hb,
                file: "Two.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
        ];
        let set_path = a.root.join("Real Audio Set.set");
        mix_types::write_replace(&set_path, set_a.to_text()).unwrap();
        crate::setlist::setlist_open_impl(&a.v2, &a, set_path.to_string_lossy().into_owned()).unwrap();

        let bundle = a.root.join("real.djmix.zip");
        export_bundle_impl(&a.v2, &a, bundle.to_string_lossy().into_owned(), true, false).unwrap();

        // Destination machine has completely empty cache, library, and transition store.
        let b = Machine::new("realB");
        let imported = import_bundle_impl(
            &b.v2,
            &b,
            bundle.to_string_lossy().into_owned(),
            b.root.join("Sets").to_string_lossy().into_owned(),
        )
        .unwrap();
        assert_eq!(imported.songs_extracted, 2);
        let json = serde_json::to_value(&imported.view).unwrap();
        assert!(json["error"].is_null(), "{}", json["error"]);
        assert_eq!(json["songs"].as_array().unwrap().len(), 2);
        assert_eq!(json["joints"][0]["kind"], "saved");
        assert!(Path::new(&imported.setlist_path).is_file());
    }

    #[test]
    fn bundle_without_songs_still_transfers_clips_transitions_grids_and_stems() {
        let a = Machine::new("NoSongA");
        let (_, ha) = a.add_song_file("One.flac", b"song-one-bytes", 120.0, 5_644_800);
        let (_, hb) = a.add_song_file("Two.flac", b"song-two-bytes", 120.0, 5_644_800);

        let clip_src = a.root.join("riser.flac");
        std::fs::write(&clip_src, b"riser-clip-audio").unwrap();
        let clip_hash = fingerprint_file(&clip_src).unwrap();
        seed_stems(&a.cache, &ha);

        let mut store_a = TransitionStore::open(a.v2.transitions_dir()).unwrap();
        store_a.keep_media(&clip_hash, &clip_src).unwrap();
        let mut tr = sample_transition("tr_nosong", "One into Two", &ha, &hb, 16.0);
        tr.is_default = true;
        tr.clips.push(Clip {
            file: "riser.flac".into(),
            hash: clip_hash.clone(),
            bpm: 120.0,
            downbeat_sec: 0.0,
            start: 2.0,
            cue: 0.0,
            duration: 4.0,
            props: vec![],
            effects: vec![],
        });
        store_a.save(tr).unwrap();

        let mut grids_a = a.v2.grids().unwrap();
        grids_a.set(&hb, GridOverride { file: "Two.flac".into(), bpm: 125.0, downbeat_sec: 0.1 }).unwrap();

        let mut set_a = Setlist::new("Light Bundle");
        set_a.entries = vec![
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 1,
                hash: ha.clone(),
                file: "One.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
            mix_set::SetEntry {
                edit: Default::default(),
                uid: 2,
                hash: hb.clone(),
                file: "Two.flac".into(),
                bpm: None,
                out: JointChoice::Resolve,
            },
        ];
        let set_path = a.root.join("Light Bundle.set");
        mix_types::write_replace(&set_path, set_a.to_text()).unwrap();
        crate::setlist::setlist_open_impl(&a.v2, &a, set_path.to_string_lossy().into_owned()).unwrap();

        let bundle = a.root.join("light.djmix.zip");
        let exported = export_bundle_impl(&a.v2, &a, bundle.to_string_lossy().into_owned(), false, true).unwrap();
        assert_eq!(
            (exported.songs, exported.transitions, exported.media, exported.grids, exported.stems),
            (0, 1, 1, 1, 1)
        );

        let archive = ZipArchive::new(BufReader::new(File::open(&bundle).unwrap())).unwrap();
        let names: Vec<&str> = archive.file_names().collect();
        assert!(!names.iter().any(|n| n.starts_with("songs/")), "unexpected song files in {names:?}");
        assert!(names.iter().any(|n| n.starts_with("media/")), "missing clip media in {names:?}");

        // Machine B already has the original song FLACs in its library, but not the clip, transition, grid, or stems.
        let b = Machine::new("NoSongB");
        b.add_song_file("One.flac", b"song-one-bytes", 120.0, 5_644_800);
        b.add_song_file("Two.flac", b"song-two-bytes", 120.0, 5_644_800);

        let dest_b = b.root.join("Sets");
        let imported =
            import_bundle_impl(&b.v2, &b, bundle.to_string_lossy().into_owned(), dest_b.to_string_lossy().into_owned())
                .unwrap();
        assert_eq!(imported.songs_extracted, 0);
        assert_eq!(imported.transitions_saved, 1);
        assert_eq!(imported.media_restored, 1);
        assert_eq!(imported.grids_set, 1);
        assert_eq!(imported.stems_restored, 1);
        assert!(imported.notes.is_empty(), "unexpected notes: {:?}", imported.notes);
        assert!(!dest_b.join("Light Bundle").join("Audio").exists());

        let store_b = b.v2.store().unwrap();
        assert!(store_b.media_file(&clip_hash).is_some());
        let json = serde_json::to_value(&imported.view).unwrap();
        assert!(json["error"].is_null(), "{}", json["error"]);

        // Machine C does NOT have the song FLACs yet: import succeeds with helpful notes.
        let c = Machine::new("NoSongC");
        let imported_c = import_bundle_impl(
            &c.v2,
            &c,
            bundle.to_string_lossy().into_owned(),
            c.root.join("Sets").to_string_lossy().into_owned(),
        )
        .unwrap();
        assert_eq!(imported_c.songs_extracted, 0);
        assert_eq!(imported_c.media_restored, 1);
        assert_eq!(imported_c.notes.len(), 2);
    }

    #[test]
    fn a_track_edits_clip_audio_and_effects_travel_in_the_bundle() {
        let a = Machine::new("TrackEditA");
        let (_, ha) = a.add_song_file("One.flac", b"song-one-bytes", 120.0, 5_644_800);
        let (_, hb) = a.add_song_file("Two.flac", b"song-two-bytes", 120.0, 5_644_800);
        let clip_src = a.root.join("vox.flac");
        std::fs::write(&clip_src, b"vocal-clip-audio").unwrap();
        let clip_hash = fingerprint_file(&clip_src).unwrap();
        let store_a = TransitionStore::open(a.v2.transitions_dir()).unwrap();
        store_a.keep_media(&clip_hash, &clip_src).unwrap();

        // No saved transitions: the clip is only in the second song's track edit.
        let mut set_a = Setlist::new("Track Edits");
        set_a.insert(0, &ha, "One.flac");
        set_a.insert(1, &hb, "Two.flac");
        set_a.entries[1].edit.effects.push(mix_dsl::parse_effect_stmt("set eq.low = 30% at 40b").unwrap());
        set_a.entries[1].edit.clips.push(Clip {
            file: "vox.flac".into(),
            hash: clip_hash.clone(),
            bpm: 120.0,
            downbeat_sec: 0.0,
            start: 48.0,
            cue: 0.0,
            duration: 8.0,
            props: vec![],
            effects: vec![],
        });
        let set_path = a.root.join("Track Edits.set");
        mix_types::write_replace(&set_path, set_a.to_text()).unwrap();
        crate::setlist::setlist_open_impl(&a.v2, &a, set_path.to_string_lossy().into_owned()).unwrap();

        let bundle = a.root.join("track.djmix.zip");
        let exported = export_bundle_impl(&a.v2, &a, bundle.to_string_lossy().into_owned(), false, false).unwrap();
        assert_eq!((exported.transitions, exported.media), (0, 1), "the track edit's clip is bundled");
        let archive = ZipArchive::new(BufReader::new(File::open(&bundle).unwrap())).unwrap();
        let media_name = format!("media/{clip_hash}.flac");
        assert!(archive.file_names().any(|n| n == media_name), "missing {media_name}");

        // Another machine with the songs but not the clip gets both the clip and the edit.
        let b = Machine::new("TrackEditB");
        b.add_song_file("One.flac", b"song-one-bytes", 120.0, 5_644_800);
        b.add_song_file("Two.flac", b"song-two-bytes", 120.0, 5_644_800);
        let imported = import_bundle_impl(
            &b.v2,
            &b,
            bundle.to_string_lossy().into_owned(),
            b.root.join("Sets").to_string_lossy().into_owned(),
        )
        .unwrap();
        assert_eq!(imported.media_restored, 1);
        assert!(b.v2.store().unwrap().media_file(&clip_hash).is_some());
        let set_b = crate::setlist::read_setlist(Path::new(&imported.setlist_path)).unwrap();
        assert_eq!(set_b.entries[1].edit, set_a.entries[1].edit);
        let json = serde_json::to_value(&imported.view).unwrap();
        assert!(json["error"].is_null(), "{}", json["error"]);
        // And it plays: the setlist's mix has the clip on its own deck.
        let preview = std::fs::read_to_string(crate::setlist::setlist_preview_impl(&b.v2, &b).unwrap()).unwrap();
        assert!(preview.contains("on deck C") && preview.contains("set eq.low = 30% at 40b"), "{preview}");
    }
}
