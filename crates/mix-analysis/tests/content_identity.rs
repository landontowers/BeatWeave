//! SEC-11: the cache key (`fingerprint_file`) reads only a file's length and its first and last
//! 64 KiB, so two files can share it. A cached analysis must only be served for the file it was
//! made from.

use std::path::Path;

use mix_analysis::cache::{ContentCheck, full_content_hash};
use mix_analysis::{AnalysisCache, encode_flac_24bit, fingerprint_file};

const SR: u32 = 44_100;

/// Deterministic full-scale white noise. At 24 bits it does not compress, so libFLAC stores every
/// frame verbatim and the encoded size depends only on the sample count, not the values.
fn noise(seed: u64, n: usize) -> Vec<f64> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 11) as f64 / (1u64 << 53) as f64) * 1.98 - 0.99
        })
        .collect()
}

/// One second of shared noise, two seconds that depend on `middle_seed`, one more shared second.
fn write_track(path: &Path, middle_seed: u64) {
    let sec = SR as usize;
    let mut left = noise(1, sec);
    left.extend(noise(middle_seed, 2 * sec));
    left.extend(noise(2, sec));
    let mut right = noise(3, sec);
    right.extend(noise(middle_seed + 100, 2 * sec));
    right.extend(noise(4, sec));
    encode_flac_24bit(path, SR, &left, &right).unwrap();
    // STREAMINFO (the first block, at byte 8) ends with the MD5 of the decoded audio, which would
    // differ in the head. Zero means "not known" to decoders.
    let mut bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[..4], b"fLaC");
    assert_eq!(bytes[4] & 0x7f, 0, "first metadata block is STREAMINFO");
    bytes[26..42].fill(0);
    std::fs::write(path, bytes).unwrap();
}

/// Two valid FLAC files with the same length, the same first and last 64 KiB, and different audio
/// in between.
fn colliding_pair(dir: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let a = dir.join("real.flac");
    let b = dir.join("crafted.flac");
    write_track(&a, 10);
    write_track(&b, 20);
    let (ba, bb) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    assert_eq!(ba.len(), bb.len(), "fixture: lengths must match");
    assert!(ba.len() > 4 * 65_536, "fixture: file too short to have a distinct middle");
    assert_eq!(ba[..65_536], bb[..65_536], "fixture: heads must match");
    assert_eq!(ba[ba.len() - 65_536..], bb[bb.len() - 65_536..], "fixture: tails must match");
    assert_ne!(ba, bb, "fixture: middles must differ");
    assert_eq!(fingerprint_file(&a).unwrap(), fingerprint_file(&b).unwrap(), "fixture: fingerprints collide");
    (a, b)
}

/// Rewrites the cached entry's BPM so that serving it is visible.
fn mark_entry(cache_dir: &Path, key: &str, bpm: f64) {
    let file = cache_dir.join(format!("{key}.json"));
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    json["asset"]["beatgrid"]["bpm"] = bpm.into();
    std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
}

#[test]
fn files_sharing_a_fingerprint_do_not_share_an_analysis() {
    let tmp = tempfile::Builder::new().prefix("djmix-sec11-").tempdir().unwrap();
    let (a, b) = colliding_pair(tmp.path());
    assert_ne!(full_content_hash(&a).unwrap(), full_content_hash(&b).unwrap());
    let key = fingerprint_file(&a).unwrap();

    let cache_dir = tmp.path().join("cache");
    let cache = AnalysisCache::new(cache_dir.clone()).unwrap();
    cache.load_or_analyze_meta("real".into(), &a).unwrap();
    mark_entry(&cache_dir, &key, 999.0);

    // The file it was made from is served the entry.
    let hit = cache.try_load_cached_meta("real".into(), &a).unwrap().expect("hit for the analysed file");
    assert_eq!(hit.asset.beatgrid.bpm, 999.0);
    assert!(cache.load_peaks(&a).unwrap().is_some());

    // The colliding file is not, through any entry point.
    assert!(cache.try_load_cached_meta("crafted".into(), &b).unwrap().is_none());
    assert!(cache.try_load_cached("crafted".into(), &b).unwrap().is_none());
    assert!(cache.load_peaks(&b).unwrap().is_none());
    let fresh = cache.load_or_analyze_meta("crafted".into(), &b).unwrap();
    assert_ne!(fresh.asset.beatgrid.bpm, 999.0, "the crafted file was served the real file's analysis");

    // Its analysis replaced the entry, so now the real file is the one re-analysed.
    let check = cache.stored_content_check(&a).unwrap().expect("entry has a content check");
    assert!(check.matches_file(&b).unwrap());
    assert!(!check.matches_file(&a).unwrap());
    assert!(cache.try_load_cached_meta("real".into(), &a).unwrap().is_none());
    let full = cache.load_or_analyze("real".into(), &a).unwrap();
    assert_ne!(full.asset.beatgrid.bpm, 999.0);
}

#[test]
fn entries_without_a_content_check_are_accepted_and_backfilled() {
    let tmp = tempfile::Builder::new().prefix("djmix-sec11-legacy-").tempdir().unwrap();
    let (a, b) = colliding_pair(tmp.path());
    let key = fingerprint_file(&a).unwrap();
    let cache_dir = tmp.path().join("cache");
    let cache = AnalysisCache::new(cache_dir.clone()).unwrap();
    cache.load_or_analyze_meta("real".into(), &a).unwrap();

    // Strip the check, as in an entry written by an earlier version.
    let file = cache_dir.join(format!("{key}.json"));
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(json.as_object_mut().unwrap().remove("content").is_some(), "new entries carry a check");
    json["asset"]["beatgrid"]["bpm"] = 999.0.into();
    std::fs::write(&file, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(cache.stored_content_check(&a).unwrap().is_none());

    // The legacy entry is served (no re-analysis of an existing cache) and gains a check...
    let hit = cache.try_load_cached_meta("real".into(), &a).unwrap().expect("legacy entry still served");
    assert_eq!(hit.asset.beatgrid.bpm, 999.0);
    let check = cache.stored_content_check(&a).unwrap().expect("backfilled");
    assert_eq!(check, ContentCheck { seen: check.seen.clone(), ..ContentCheck::of_file(&a).unwrap() });
    assert!(check.seen.iter().any(|s| s.path == a));

    // ...which then keeps the colliding file out.
    assert!(cache.try_load_cached_meta("crafted".into(), &b).unwrap().is_none());
    // And the plain metadata reader other crates use still parses the entry.
    let plain: mix_analysis::CachedAnalysisMeta = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(plain.asset.beatgrid.bpm, 999.0);
}

#[test]
fn a_copy_of_the_same_file_is_served_the_entry() {
    let tmp = tempfile::Builder::new().prefix("djmix-sec11-copy-").tempdir().unwrap();
    let (a, _) = colliding_pair(tmp.path());
    let copy = tmp.path().join("copy.flac");
    std::fs::copy(&a, &copy).unwrap();
    let key = fingerprint_file(&a).unwrap();
    let cache_dir = tmp.path().join("cache");
    let cache = AnalysisCache::new(cache_dir.clone()).unwrap();
    cache.load_or_analyze_meta("real".into(), &a).unwrap();
    mark_entry(&cache_dir, &key, 999.0);

    let hit = cache.try_load_cached_meta("copy".into(), &copy).unwrap().expect("same content, other path");
    assert_eq!(hit.asset.beatgrid.bpm, 999.0);
    let check = cache.stored_content_check(&a).unwrap().unwrap();
    assert!(check.seen.iter().any(|s| s.path == copy), "the copy is remembered as confirmed");
}
