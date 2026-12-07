use std::time::{SystemTime, UNIX_EPOCH};

use mix_analysis::{decode_flac_stereo, encode_flac_24bit, read_flac_info};
use mix_dsp::db_to_lin;
use mix_dsl::AstPatch;
use mix_engine::{EngineService, RenderOptions};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("djmix_e2e_{name}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_pulse_flac(path: &std::path::Path, bpm: f64, sr: u32, secs: usize, freq_hz: f64) {
    let total = sr as usize * secs;
    let spb = (sr as f64 * 60.0 / bpm).round() as usize;
    let mut l = vec![0.0_f64; total];
    let mut r = vec![0.0_f64; total];
    for (i, (sl, sr_val)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
        let p = i % spb;
        let v = if p < 1500 {
            0.5 * (-(p as f64) / 400.0).exp()
                * (2.0 * std::f64::consts::PI * freq_hz * p as f64 / sr as f64).sin()
        } else {
            0.0
        };
        *sl = v;
        *sr_val = v;
    }
    encode_flac_24bit(path, sr, &l, &r).unwrap();
}

#[test]
fn end_to_end_scripted_mix_render_patch_and_metadata() {
    let dir = temp_dir("full");
    let t1_path = dir.join("track_124.flac");
    let t2_path = dir.join("track_126.flac");
    write_pulse_flac(&t1_path, 124.0, 48_000, 14, 110.0);
    write_pulse_flac(&t2_path, 126.0, 48_000, 14, 220.0);

    let script_path = dir.join("set.mix");
    let script = r#"
set {
  sample_rate = 48000
  target_lufs = -14.0
  initial_bpm = 124.0
}

track t1 "track_124.flac" {
  bpm = 124.0
  downbeat = 0:00.000s
}

track t2 "track_126.flac" {
  bpm = 126.0
  downbeat = 0:00.000s
}

template bass_swap(from_deck, to_deck, bars = 4) {
  ramp deck[to_deck].fader from 0% at +0b to 100% at +bars*0.5b curve s_curve
  ramp deck[from_deck].eq.low from 100% at +bars*0.5b-1b to 0% at +bars*0.5b+1b curve linear
  ramp deck[from_deck].fader from 100% at +bars*0.5b to 0% at +bars*1b curve s_curve
}

timeline {
  play t1 on deck A at bar 1.1 {
    duration = 20b
    pitch_mode = key_lock
  }
  play t2 on deck B at bar 3.1 {
    duration = 20b
    pitch_mode = vinyl_warp
  }
  at bar 3.1 {
    apply bass_swap(from_deck = A, to_deck = B, bars = 4)
    ramp tempo from 124.0 at +0b to 126.0 at +8b curve s_curve
    ramp deck[A].send.echo from 0% at +0b to 40% at +4b curve linear
  }
}
"#;
    std::fs::write(&script_path, script).unwrap();

    let mut svc = EngineService::new(dir.join("cache")).unwrap();
    let snap = svc.load_script(&script_path).unwrap();
    assert_eq!(snap.compiled.placements.len(), 2);

    // Verify bidirectional AST patch
    let echo_track = snap
        .compiled
        .automations
        .iter()
        .find(|a| {
            matches!(
                &a.target,
                mix_types::ParamTarget::DeckSend { deck, bus } if deck == "A" && bus == "echo"
            )
        })
        .unwrap();
    let origin = echo_track.keyframes[1].origin.clone().unwrap();
    let patched_snap = svc
        .apply_ast_patch(AstPatch::UpdateKeyframe {
            origin,
            replacement: "55% at +4b".into(),
        })
        .unwrap();
    assert!(patched_snap.script_text.contains("55% at +4b"));

    // Render full mix to 24-bit FLAC
    let out_flac = dir.join("final_mix.flac");
    let opts = RenderOptions {
        block_size: 512,
        click_track: false,
        solo_deck: None,
        muted_decks: Vec::new(),
    };
    svc.render_full(&out_flac, &opts, None).unwrap();

    let info = read_flac_info(&out_flac).unwrap();
    assert_eq!(info.sample_rate, 48_000);
    assert_eq!(info.bits_per_sample, 24);

    let rendered = decode_flac_stereo(&out_flac).unwrap();
    let peak = rendered
        .left
        .iter()
        .chain(rendered.right.iter())
        .fold(0.0_f64, |m, &x| m.max(x.abs()));
    assert!(peak > 0.01, "rendered mix should not be silent");
    assert!(
        peak <= db_to_lin(-1.0) + 1e-4,
        "rendered mix exceeded -1 dBTP ceiling: {peak}"
    );

    // A cancelled render fails and leaves no file, partial or otherwise.
    let cancelled_flac = dir.join("cancelled.flac");
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let err = svc.render_to_flac(0.0, None, &cancelled_flac, &opts, None, Some(&cancel)).unwrap_err();
    assert!(err.to_string().contains(mix_engine::RENDER_CANCELLED), "{err}");
    let leftovers: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("cancelled"))
        .collect();
    assert!(leftovers.is_empty(), "left behind: {leftovers:?}");

    // Render transition slice
    let slice_flac = dir.join("transition.flac");
    svc.render_range(3.0, 8.0, &slice_flac, &opts).unwrap();
    assert!(slice_flac.exists());

    // Export metadata
    let cue_path = dir.join("final_mix.cue");
    let json_path = dir.join("tracklist.json");
    let txt_path = dir.join("tracklist.txt");
    svc.export_metadata(
        "final_mix.flac",
        Some(&cue_path),
        Some(&json_path),
        Some(&txt_path),
    )
    .unwrap();
    let cue_text = std::fs::read_to_string(&cue_path).unwrap();
    assert!(cue_text.contains("TRACK 01 AUDIO"));
    assert!(cue_text.contains("TRACK 02 AUDIO"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn mixes_mismatched_sample_rates_44100_and_48000_into_48000() {
    let dir = temp_dir("src");
    let t1_path = dir.join("t1_44100.flac");
    let t2_path = dir.join("t2_48000.flac");
    write_pulse_flac(&t1_path, 124.0, 44_100, 10, 110.0);
    write_pulse_flac(&t2_path, 124.0, 48_000, 10, 220.0);

    let script_path = dir.join("mixed_sr.mix");
    let script = r#"
set { sample_rate = 48000 initial_bpm = 124.0 }
track t1 "t1_44100.flac" { bpm = 124.0 downbeat = 0:00.000s }
track t2 "t2_48000.flac" { bpm = 124.0 downbeat = 0:00.000s }
timeline {
  play t1 on deck A at bar 1.1 { duration = 8b }
  play t2 on deck B at bar 2.1 { duration = 8b }
}
"#;
    std::fs::write(&script_path, script).unwrap();

    let mut svc = EngineService::new(dir.join("cache")).unwrap();
    svc.load_script(&script_path).unwrap();

    let out_flac = dir.join("out_48000.flac");
    svc.render_full(&out_flac, &RenderOptions::default(), None)
        .unwrap();

    let info = read_flac_info(&out_flac).unwrap();
    assert_eq!(info.sample_rate, 48_000);
    let rendered = decode_flac_stereo(&out_flac).unwrap();
    let peak = rendered
        .left
        .iter()
        .fold(0.0_f64, |m, &x| m.max(x.abs()));
    assert!(peak > 0.01);

    let _ = std::fs::remove_dir_all(&dir);
}
