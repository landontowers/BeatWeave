use std::path::Path;

use mix_types::{CompiledMix, MixError};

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

pub fn format_cue_sheet(mix: &CompiledMix, audio_filename: &str) -> String {
    let mut out = String::new();
    out.push_str("TITLE \"DjMixScripter Set\"\n");
    out.push_str(&format!("FILE \"{audio_filename}\" FLAC\n"));

    let mut markers = mix.markers.clone();
    markers.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));

    for (idx, m) in markers.iter().enumerate() {
        let track_num = idx + 1;
        out.push_str(&format!("  TRACK {track_num:02} AUDIO\n"));
        out.push_str(&format!("    TITLE \"{}\"\n", m.title));
        if let Some(perf) = &m.performer {
            out.push_str(&format!("    PERFORMER \"{perf}\"\n"));
        }
        out.push_str(&format!(
            "    INDEX 01 {}\n",
            format_cue_timestamp(m.start_sec)
        ));
    }
    out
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

        let mut mix = CompiledMix::default();
        mix.markers = vec![
            TracklistMarker {
                title: "Second".into(),
                performer: Some("Artist B".into()),
                start_beat: 64.0,
                start_sec: 32.0,
            },
            TracklistMarker {
                title: "First".into(),
                performer: None,
                start_beat: 0.0,
                start_sec: 0.0,
            },
        ];

        let cue = format_cue_sheet(&mix, "set.flac");
        assert!(cue.contains("FILE \"set.flac\" FLAC"));
        assert!(cue.contains("TRACK 01 AUDIO\n    TITLE \"First\"\n    INDEX 01 00:00:00"));
        assert!(cue.contains("TRACK 02 AUDIO\n    TITLE \"Second\"\n    PERFORMER \"Artist B\"\n    INDEX 01 00:32:00"));

        let txt = format_tracklist_txt(&mix);
        assert!(txt.contains("00:00:00.000 - First"));
        assert!(txt.contains("00:00:32.000 - Artist B - Second"));

        let json = format_tracklist_json(&mix).unwrap();
        assert!(json.contains("\"title\": \"First\""));
    }

    #[test]
    fn export_metadata_writes_cue_json_and_txt_files() {
        let dir = std::env::temp_dir().join(format!("djms_meta_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cue_p = dir.join("set.cue");
        let json_p = dir.join("tracklist.json");
        let txt_p = dir.join("tracklist.txt");

        let mut mix = CompiledMix::default();
        mix.markers.push(TracklistMarker {
            title: "Opener".into(),
            performer: None,
            start_beat: 0.0,
            start_sec: 0.0,
        });

        export_metadata(&mix, "set.flac", Some(&cue_p), Some(&json_p), Some(&txt_p)).unwrap();
        assert!(std::fs::read_to_string(&cue_p).unwrap().contains("TITLE \"Opener\""));
        assert!(std::fs::read_to_string(&txt_p).unwrap().contains("00:00:00.000 - Opener"));
        assert!(std::fs::read_to_string(&json_p).unwrap().contains("\"start_beat\": 0.0"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
