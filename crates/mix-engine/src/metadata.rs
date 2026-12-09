use std::path::Path;

use mix_types::{CompiledMix, MixError};

/// Sanitises an export or bundle name by stripping path separators, colons, control characters,
/// and falling back to `fallback` when blank or `.` / `..`.
pub fn safe_file_name(raw: &str, fallback: &str) -> String {
    let cleaned: String =
        raw.trim().chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0' | '\r' | '\n') { '_' } else { c }).collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." { fallback.to_string() } else { cleaned }
}

/// A single entry written to a CUE sheet and human-readable tracklist.
#[derive(Debug, Clone, PartialEq)]
pub struct CueTrack {
    pub title: String,
    pub performer: Option<String>,
    pub start_sec: f64,
}

fn clean_line(s: &str) -> String {
    s.chars().map(|c| if c == '\r' || c == '\n' { ' ' } else { c }).collect::<String>().trim().to_string()
}

fn clean_cue_quoted(s: &str) -> String {
    clean_line(s).replace('"', "'")
}

/// Formats seconds into standard `.cue` `MM:SS:FF` (75 frames per second).
pub fn format_cue_timestamp(sec: f64) -> String {
    let total_frames = (sec.max(0.0) * 75.0).round() as u64;
    let frames = total_frames % 75;
    let total_secs = total_frames / 75;
    let secs = total_secs % 60;
    let mins = total_secs / 60;
    format!("{mins:02}:{secs:02}:{frames:02}")
}

/// Formats seconds into `HH:MM:SS.mmm` for human-readable tracklists.
pub fn format_hms_timestamp(sec: f64) -> String {
    let total_ms = (sec.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_secs = total_ms / 1000;
    let secs = total_secs % 60;
    let mins = (total_secs / 60) % 60;
    let hrs = total_secs / 3600;
    format!("{hrs:02}:{mins:02}:{secs:02}.{ms:03}")
}

pub fn format_cue_tracks(title: &str, audio_filename: &str, tracks: &[CueTrack]) -> String {
    let mut out = String::new();
    out.push_str(&format!("TITLE \"{}\"\n", clean_cue_quoted(title)));
    let cue_type = if audio_filename.to_ascii_lowercase().ends_with(".mp3") { "MP3" } else { "WAVE" };
    out.push_str(&format!("FILE \"{}\" {cue_type}\n", clean_cue_quoted(audio_filename)));

    for (idx, m) in tracks.iter().enumerate() {
        let track_num = idx + 1;
        out.push_str(&format!("  TRACK {track_num:02} AUDIO\n"));
        out.push_str(&format!("    TITLE \"{}\"\n", clean_cue_quoted(&m.title)));
        if let Some(perf) = &m.performer {
            out.push_str(&format!("    PERFORMER \"{}\"\n", clean_cue_quoted(perf)));
        }
        out.push_str(&format!("    INDEX 01 {}\n", format_cue_timestamp(m.start_sec)));
    }
    out
}

pub fn format_cue_sheet(mix: &CompiledMix, audio_filename: &str) -> String {
    let mut markers = mix.markers.clone();
    markers.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    let tracks: Vec<CueTrack> = markers
        .into_iter()
        .map(|m| CueTrack { title: m.title, performer: m.performer, start_sec: m.start_sec })
        .collect();
    format_cue_tracks("DjMixScripter Set", audio_filename, &tracks)
}

pub fn format_readable_tracklist(heading: &str, tracks: &[CueTrack]) -> String {
    let mut out = format!("{}\n\n", clean_line(heading));
    for t in tracks {
        let hms = format_hms_timestamp(t.start_sec);
        let hms = hms.split('.').next().unwrap_or(&hms);
        match &t.performer {
            Some(perf) => out.push_str(&format!("{hms}  {} - {}\n", clean_line(perf), clean_line(&t.title))),
            None => out.push_str(&format!("{hms}  {}\n", clean_line(&t.title))),
        }
    }
    out
}

pub fn export_cue_and_tracklist(
    title: &str,
    audio_filename: &str,
    tracks: &[CueTrack],
    cue_path: &Path,
    txt_path: &Path,
) -> Result<(), MixError> {
    mix_types::write_replace(cue_path, format_cue_tracks(title, audio_filename, tracks))?;
    mix_types::write_replace(txt_path, format_readable_tracklist(title, tracks))?;
    Ok(())
}

pub fn format_tracklist_txt(mix: &CompiledMix) -> String {
    let mut markers = mix.markers.clone();
    markers.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));

    let mut out = String::new();
    for m in &markers {
        let ts = format_hms_timestamp(m.start_sec);
        if let Some(perf) = &m.performer {
            out.push_str(&format!("{ts} - {perf} - {}\n", m.title));
        } else {
            out.push_str(&format!("{ts} - {}\n", m.title));
        }
    }
    out
}

pub fn format_tracklist_json(mix: &CompiledMix) -> Result<String, MixError> {
    let mut markers = mix.markers.clone();
    markers.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    serde_json::to_string_pretty(&markers)
        .map_err(|e| MixError::DspProcess(format!("tracklist JSON serialize failed: {e}")))
}

pub fn export_metadata(
    mix: &CompiledMix,
    audio_filename: &str,
    cue_path: Option<&Path>,
    json_path: Option<&Path>,
    txt_path: Option<&Path>,
) -> Result<(), MixError> {
    if let Some(p) = cue_path {
        mix_types::write_replace(p, format_cue_sheet(mix, audio_filename))?;
    }
    if let Some(p) = json_path {
        mix_types::write_replace(p, format_tracklist_json(mix)?)?;
    }
    if let Some(p) = txt_path {
        mix_types::write_replace(p, format_tracklist_txt(mix))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use mix_types::TracklistMarker;

    use super::*;

    #[test]
    fn formats_cue_and_tracklist_timestamps() {
        assert_eq!(format_cue_timestamp(65.5), "01:05:38");
        assert_eq!(format_hms_timestamp(3661.25), "01:01:01.250");

        let mix = CompiledMix {
            markers: vec![
                TracklistMarker {
                    title: "Second".into(),
                    performer: Some("Artist B".into()),
                    start_beat: 64.0,
                    start_sec: 32.0,
                },
                TracklistMarker { title: "First".into(), performer: None, start_beat: 0.0, start_sec: 0.0 },
            ],
            ..Default::default()
        };

        let cue = format_cue_sheet(&mix, "set.flac");
        assert!(cue.contains("FILE \"set.flac\" WAVE"));
        assert!(cue.contains("TRACK 01 AUDIO\n    TITLE \"First\"\n    INDEX 01 00:00:00"));
        assert!(
            cue.contains("TRACK 02 AUDIO\n    TITLE \"Second\"\n    PERFORMER \"Artist B\"\n    INDEX 01 00:32:00")
        );

        let escaped = format_cue_tracks(
            "Live \"Set\"\nNight",
            "mix.flac",
            &[CueTrack { title: "Song \"A\"\n2".into(), performer: None, start_sec: 0.0 }],
        );
        assert!(escaped.contains("TITLE \"Live 'Set' Night\""));
        assert!(escaped.contains("TITLE \"Song 'A' 2\""));
        assert_eq!(safe_file_name("my:mix/1", "fallback"), "my_mix_1");
        assert_eq!(safe_file_name("  .. ", "fallback"), "fallback");

        let txt = format_tracklist_txt(&mix);
        assert!(txt.contains("00:00:00.000 - First"));
        assert!(txt.contains("00:00:32.000 - Artist B - Second"));

        let json = format_tracklist_json(&mix).unwrap();
        assert!(json.contains("\"title\": \"First\""));
    }

    #[test]
    fn export_metadata_writes_cue_json_and_txt_files() {
        let tmp = tempfile::Builder::new().prefix("djmix-meta-").tempdir().unwrap();
        let dir = tmp.path();
        let cue_p = dir.join("set.cue");
        let json_p = dir.join("tracklist.json");
        let txt_p = dir.join("tracklist.txt");

        let mut mix = CompiledMix::default();
        mix.markers.push(TracklistMarker { title: "Opener".into(), performer: None, start_beat: 0.0, start_sec: 0.0 });

        export_metadata(&mix, "set.flac", Some(&cue_p), Some(&json_p), Some(&txt_p)).unwrap();
        assert!(std::fs::read_to_string(&cue_p).unwrap().contains("TITLE \"Opener\""));
        assert!(std::fs::read_to_string(&txt_p).unwrap().contains("00:00:00.000 - Opener"));
        assert!(std::fs::read_to_string(&json_p).unwrap().contains("\"start_beat\": 0.0"));
    }
}
