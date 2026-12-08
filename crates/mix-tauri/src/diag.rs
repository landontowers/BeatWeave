//! Timestamped session diagnostic log and separate tester feedback export.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

const MAX_LOG_BYTES: u64 = 4 * 1024 * 1024;
const KEEP_LOG_BYTES: usize = 2 * 1024 * 1024;
const RECENT_LINE_CAP: usize = 80;

static LOGGER: OnceLock<DiagLogger> = OnceLock::new();

#[derive(Debug, Clone, Serialize)]
pub struct DiagSummary {
    pub log_path: String,
    pub total_events: u64,
    pub error_count: u64,
    pub warn_count: u64,
    pub perf_count: u64,
    pub recent_lines: Vec<String>,
}

struct DiagInner {
    log_path: PathBuf,
    total_events: u64,
    error_count: u64,
    warn_count: u64,
    perf_count: u64,
    recent: VecDeque<String>,
}

struct DiagLogger {
    inner: Mutex<DiagInner>,
}

/// Converts Unix seconds into `(year, month, day)` in UTC (Howard Hinnant's civil-from-days).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn utc_components() -> (i64, u32, u32, u32, u32, u32, u32) {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = dur.as_secs();
    let days = (total_secs / 86_400) as i64;
    let rem = total_secs % 86_400;
    let hour = (rem / 3600) as u32;
    let min = ((rem % 3600) / 60) as u32;
    let sec = (rem % 60) as u32;
    let millis = dur.subsec_millis();
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, min, sec, millis)
}

pub fn iso_timestamp_now() -> String {
    let (y, m, d, hh, mm, ss, ms) = utc_components();
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.{ms:03}Z")
}

fn sanitize_single_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => {}
            '\t' => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn trim_log_if_needed(path: &Path) {
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    if meta.len() <= MAX_LOG_BYTES {
        return;
    }
    let Ok(mut file) = File::open(path) else {
        return;
    };
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return;
    }
    let start = bytes.len().saturating_sub(KEEP_LOG_BYTES);
    let aligned = bytes[start..].iter().position(|&b| b == b'\n').map_or(start, |idx| start + idx + 1);
    let _ = mix_types::write_replace(path, &bytes[aligned.min(bytes.len())..]);
}

pub fn init(log_dir: &Path) {
    let _ = LOGGER.get_or_init(|| {
        let _ = std::fs::create_dir_all(log_dir);
        let log_path = log_dir.join("djmixscripter.log");
        trim_log_if_needed(&log_path);
        DiagLogger {
            inner: Mutex::new(DiagInner {
                log_path,
                total_events: 0,
                error_count: 0,
                warn_count: 0,
                perf_count: 0,
                recent: VecDeque::with_capacity(RECENT_LINE_CAP),
            }),
        }
    });
}

pub fn record(level: &str, category: &str, message: &str) {
    let Some(logger) = LOGGER.get() else {
        return;
    };
    let norm_level = match level.trim().to_ascii_uppercase().as_str() {
        "ERROR" | "ERR" => "ERROR",
        "WARN" | "WARNING" => "WARN",
        "PERF" => "PERF",
        _ => "INFO",
    };
    let cat = sanitize_single_line(category.trim());
    let msg = sanitize_single_line(message.trim());
    let line = format!("{}  {:<5}  {:<22}  {}", iso_timestamp_now(), norm_level, cat, msg);

    let Ok(mut guard) = logger.inner.lock() else {
        return;
    };
    guard.total_events += 1;
    match norm_level {
        "ERROR" => guard.error_count += 1,
        "WARN" => guard.warn_count += 1,
        "PERF" => guard.perf_count += 1,
        _ => {}
    }
    if guard.recent.len() >= RECENT_LINE_CAP {
        guard.recent.pop_front();
    }
    guard.recent.push_back(line.clone());

    trim_log_if_needed(&guard.log_path);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&guard.log_path) {
        let _ = writeln!(file, "{line}");
    }
}

pub fn info(category: &str, message: &str) {
    record("INFO", category, message);
}

pub fn warn(category: &str, message: &str) {
    record("WARN", category, message);
}

pub fn error(category: &str, message: &str) {
    record("ERROR", category, message);
}

pub fn perf(category: &str, duration_ms: u128, detail: &str) {
    if detail.is_empty() {
        record("PERF", category, &format!("duration_ms={duration_ms}"));
    } else {
        record("PERF", category, &format!("duration_ms={duration_ms} {detail}"));
    }
}

pub fn summary() -> DiagSummary {
    let Some(logger) = LOGGER.get() else {
        return DiagSummary {
            log_path: String::new(),
            total_events: 0,
            error_count: 0,
            warn_count: 0,
            perf_count: 0,
            recent_lines: Vec::new(),
        };
    };
    let guard = logger.inner.lock().unwrap_or_else(|e| e.into_inner());
    DiagSummary {
        log_path: guard.log_path.to_string_lossy().into_owned(),
        total_events: guard.total_events,
        error_count: guard.error_count,
        warn_count: guard.warn_count,
        perf_count: guard.perf_count,
        recent_lines: guard.recent.iter().cloned().collect(),
    }
}

pub fn export_log(dest_path: &str, library_stats: Option<(usize, usize, usize)>) -> Result<String, String> {
    let dest = PathBuf::from(dest_path);
    if dest.as_os_str().is_empty() || dest.file_name().is_none() {
        return Err("log destination path is empty".into());
    }
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let (log_path, session_lines) = match LOGGER.get() {
        Some(logger) => {
            let guard = logger.inner.lock().unwrap_or_else(|e| e.into_inner());
            (Some(guard.log_path.clone()), guard.recent.iter().cloned().collect::<Vec<_>>())
        }
        None => (None, Vec::new()),
    };

    let body =
        log_path.as_deref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_else(|| session_lines.join("\n"));

    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let mut out = String::new();
    out.push_str("# DjMixScripter Diagnostic Log\n");
    out.push_str(&format!("# Generated: {}\n", iso_timestamp_now()));
    out.push_str(&format!(
        "# App Version: {} ({} / {}, {} CPU threads)\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        cpus
    ));
    if let Some((total, ready, failed)) = library_stats {
        out.push_str(&format!("# Library: total={total} ready={ready} failed={failed}\n"));
    }
    out.push_str("# Format: <UTC_TIMESTAMP>  <LEVEL>  <CATEGORY>  <MESSAGE>\n\n");
    out.push_str(&body);
    if !out.ends_with('\n') {
        out.push('\n');
    }

    mix_types::write_replace(&dest, out.as_bytes()).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(dest.to_string_lossy().into_owned())
}

pub fn save_feedback(
    dest_path: &str,
    category: &str,
    title: &str,
    details: &str,
    context: &str,
) -> Result<String, String> {
    let dest = PathBuf::from(dest_path);
    if dest.as_os_str().is_empty() || dest.file_name().is_none() {
        return Err("feedback destination path is empty".into());
    }
    if title.trim().is_empty() && details.trim().is_empty() {
        return Err("please enter a summary or details before saving feedback".into());
    }
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }

    let mut md = String::new();
    md.push_str("# DjMixScripter Tester Feedback\n\n");
    md.push_str(&format!("- **Category:** {}\n", category.trim()));
    md.push_str(&format!("- **Submitted:** {}\n", iso_timestamp_now()));
    md.push_str(&format!(
        "- **App Version:** {} ({} / {})\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if !context.trim().is_empty() {
        md.push_str(&format!("- **Area:** {}\n", context.trim()));
    }
    if !title.trim().is_empty() {
        md.push_str(&format!("- **Summary:** {}\n", title.trim()));
    }
    md.push_str("\n## Details\n\n");
    md.push_str(details.trim());
    md.push('\n');

    mix_types::write_replace(&dest, md.as_bytes()).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(dest.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_timestamp_has_expected_utc_shape() {
        let ts = iso_timestamp_now();
        assert_eq!(ts.len(), 24, "unexpected timestamp: {ts}");
        assert!(ts.ends_with('Z'));
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[7..8], "-");
        assert_eq!(&ts[10..11], "T");
    }

    #[test]
    fn save_feedback_writes_standalone_markdown_without_logs() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("feedback.md");
        let saved = save_feedback(
            out.to_str().unwrap(),
            "Feature Request",
            "Batch reorder",
            "Allow dragging multiple songs together.",
            "Setlist View",
        )
        .unwrap();
        let text = std::fs::read_to_string(&saved).unwrap();
        assert!(text.contains("# DjMixScripter Tester Feedback"));
        assert!(text.contains("**Category:** Feature Request"));
        assert!(text.contains("**Summary:** Batch reorder"));
        assert!(text.contains("Allow dragging multiple songs together."));
    }
}
