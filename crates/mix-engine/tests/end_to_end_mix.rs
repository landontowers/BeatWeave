use mix_analysis::{decode_flac_stereo, encode_flac_24bit, read_flac_info};
use mix_dsl::AstPatch;
use mix_dsp::{db_to_lin, measure_integrated_lufs};
use mix_engine::{EngineService, RenderOptions, format_cue_timestamp, total_mix_beats};

fn goertzel_power(samples: &[f64], sr: u32, freq_hz: f64) -> f64 {
    let omega = 2.0 * std::f64::consts::PI * freq_hz / sr as f64;
    let coeff = 2.0 * omega.cos();
    let (mut q1, mut q2) = (0.0_f64, 0.0_f64);
    for &x in samples {
        let q0 = coeff * q1 - q2 + x;
        q2 = q1;
        q1 = q0;
    }
    q1 * q1 + q2 * q2 - q1 * q2 * coeff
}

fn has_onset_near(samples: &[f64], expected: usize, tol: usize) -> bool {
    let lo = expected.saturating_sub(tol);
    let hi = (expected + tol).min(samples.len());
    let local_peak = samples[lo..hi].iter().fold(0.0_f64, |m, &s| m.max(s.abs()));
    local_peak > 0.02
}

fn temp_dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(&format!("djmix-e2e-{name}-")).tempdir().unwrap()
}

fn write_pulse_flac(path: &std::path::Path, bpm: f64, sr: u32, secs: usize, freq_hz: f64) {
    let total = sr as usize * secs;
    let spb = (sr as f64 * 60.0 / bpm).round() as usize;
    let mut l = vec![0.0_f64; total];
    let mut r = vec![0.0_f64; total];
    for (i, (sl, sr_val)) in l.iter_mut().zip(r.iter_mut()).enumerate() {
        let p = i % spb;
        let v = if p < 1500 {
            0.5 * (-(p as f64) / 400.0).exp() * (2.0 * std::f64::consts::PI * freq_hz * p as f64 / sr as f64).sin()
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
    let tmp = temp_dir("full");
    let dir = tmp.path();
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
        .apply_ast_patch(AstPatch::UpdateKeyframe { origin, replacement: "55% at +4b".into(), value: None, beat: None })
        .unwrap();
    assert!(patched_snap.script_text.contains("55% at +4b"));

    // Render full mix to 24-bit FLAC
    let out_flac = dir.join("final_mix.flac");
    let opts = RenderOptions { block_size: 512, click_track: false, solo_deck: None, muted_decks: Vec::new() };
    svc.render_full(&out_flac, &opts, None).unwrap();

    let info = read_flac_info(&out_flac).unwrap();
    assert_eq!(info.sample_rate, 48_000);
    assert_eq!(info.bits_per_sample, 24);

    let rendered = decode_flac_stereo(&out_flac).unwrap();
    let expected_end_beat = total_mix_beats(&patched_snap.compiled);
    let expected_frames =
        (patched_snap.compiled.tempo_map.beat_to_seconds(expected_end_beat) * 48_000.0).round() as usize;
    assert_eq!(rendered.left.len(), expected_frames, "rendered duration mismatch");
    let peak = rendered.left.iter().chain(rendered.right.iter()).fold(0.0_f64, |m, &x| m.max(x.abs()));
    assert!(peak > 0.01, "rendered mix should not be silent");
    assert!(peak <= db_to_lin(-1.0) + 1e-4, "rendered mix exceeded -1 dBTP ceiling: {peak}");
    let lufs = measure_integrated_lufs(48_000, &rendered.left, &rendered.right).unwrap();
    assert!(
        (lufs - (-18.5)).abs() < 1.0,
        "expected LUFS near -18.5 (with -3 dB center crossfader + limiter), got {lufs}"
    );

    // A cancelled render fails and leaves no file, partial or otherwise.
    let cancelled_flac = dir.join("cancelled.flac");
    let cancel = std::sync::atomic::AtomicBool::new(true);
    let err = svc.render_to_flac(0.0, None, &cancelled_flac, &opts, None, Some(&cancel)).unwrap_err();
    assert!(err.to_string().contains(mix_engine::RENDER_CANCELLED), "{err}");
    let leftovers: Vec<_> = std::fs::read_dir(dir)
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
    let slice_info = read_flac_info(&slice_flac).unwrap();
    assert_eq!(slice_info.total_samples, Some(((8.0 - 3.0) * 48_000.0) as u64));

    // Export metadata
    let cue_path = dir.join("final_mix.cue");
    let json_path = dir.join("tracklist.json");
    let txt_path = dir.join("tracklist.txt");
    svc.export_metadata("final_mix.flac", Some(&cue_path), Some(&json_path), Some(&txt_path)).unwrap();
    let cue_text = std::fs::read_to_string(&cue_path).unwrap();
    assert!(cue_text.contains("TRACK 01 AUDIO"));
    assert!(cue_text.contains("TRACK 02 AUDIO"));
    let p2_start_sec =
        patched_snap.compiled.tempo_map.beat_to_seconds(patched_snap.compiled.placements[1].set_start_beat);
    let expected_idx = format!("INDEX 01 {}", format_cue_timestamp(p2_start_sec));
    assert!(cue_text.contains(&expected_idx), "missing '{expected_idx}' in:\n{cue_text}");
}

#[test]
fn mixes_mismatched_sample_rates_44100_and_48000_into_48000() {
    let tmp = temp_dir("src");
    let dir = tmp.path();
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
    let snap = svc.load_script(&script_path).unwrap();

    let out_flac = dir.join("out_48000.flac");
    svc.render_full(&out_flac, &RenderOptions::default(), None).unwrap();

    let info = read_flac_info(&out_flac).unwrap();
    assert_eq!(info.sample_rate, 48_000);
    let rendered = decode_flac_stereo(&out_flac).unwrap();
    let tm = &snap.compiled.tempo_map;
    let expected_frames = (tm.beat_to_seconds(total_mix_beats(&snap.compiled)) * 48_000.0).round() as usize;
    assert_eq!(rendered.left.len(), expected_frames);

    // Master TruePeakLimiter adds 5 ms (240 samples @ 48 kHz) look-ahead delay.
    let limiter_delay = (48_000.0_f64 * 0.005).round() as usize;
    let beat_samples = |b: f64| (tm.beat_to_seconds(b) * 48_000.0).round() as usize + limiter_delay;

    // Deck A alone (`44.1 -> 48 kHz`) over beats 0..4: retains 110 Hz pitch and aligns on grid.
    let deck_a_only = &rendered.left[beat_samples(0.0)..beat_samples(3.5)];
    let p_a110 = goertzel_power(deck_a_only, 48_000, 110.0);
    let p_a220 = goertzel_power(deck_a_only, 48_000, 220.0);
    assert!(p_a110 > p_a220 * 5.0, "expected 110 Hz dominance on 44.1kHz Deck A: 110={p_a110} vs 220={p_a220}");
    for b in [0.0, 1.0, 2.0, 3.0] {
        assert!(has_onset_near(&rendered.left, beat_samples(b), 96), "missing Deck A onset near beat {b}");
    }

    // Deck B alone (`48 kHz`) over beats 8..12: retains 220 Hz pitch and aligns on grid.
    let deck_b_only = &rendered.left[beat_samples(8.0)..beat_samples(11.5)];
    let p_b110 = goertzel_power(deck_b_only, 48_000, 110.0);
    let p_b220 = goertzel_power(deck_b_only, 48_000, 220.0);
    assert!(p_b220 > p_b110 * 5.0, "expected 220 Hz dominance on 48kHz Deck B: 220={p_b220} vs 110={p_b110}");
    for b in [8.0, 9.0, 10.0, 11.0] {
        assert!(has_onset_near(&rendered.left, beat_samples(b), 96), "missing Deck B onset near beat {b}");
    }
}

#[test]
fn loudness_normalization_hits_target_lufs_within_half_db() {
    let tmp = temp_dir("lufs");
    let dir = tmp.path();
    let track_path = dir.join("tone.flac");
    let sr = 48_000_u32;
    let total = sr as usize * 6;
    let tone: Vec<f64> =
        (0..total).map(|i| 0.2 * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / sr as f64).sin()).collect();
    encode_flac_24bit(&track_path, sr, &tone, &tone).unwrap();

    let script_path = dir.join("lufs.mix");
    std::fs::write(
        &script_path,
        r#"
set { sample_rate = 48000 target_lufs = -14.0 initial_bpm = 120.0 }
track t "tone.flac" { bpm = 120.0 downbeat = 0s }
timeline {
  play t on deck A at 0b { duration = 8b }
  set crossfader = -100% at 0b
}
"#,
    )
    .unwrap();
    let mut svc = EngineService::new(dir.join("cache")).unwrap();
    svc.load_script(&script_path).unwrap();
    let out_flac = dir.join("out_lufs.flac");
    svc.render_full(&out_flac, &RenderOptions::default(), None).unwrap();
    let rendered = decode_flac_stereo(&out_flac).unwrap();
    let lufs = measure_integrated_lufs(sr, &rendered.left, &rendered.right).unwrap();
    assert!((lufs - (-14.0)).abs() < 0.5, "expected -14.0 LUFS ±0.5, got {lufs}");
}

#[test]
fn independent_oracle_renderer_matches_analytical_tempo_integral_and_is_deterministic() {
    let tmp = temp_dir("oracle");
    let dir = tmp.path();
    let sr = 48_000_u32;
    let bpm_a = 120.0_f64;
    let bpm_b = 132.0_f64;

    // 20-beat click + carrier tracks at native BPMs (120 and 132 BPM), 220 Hz vs 440 Hz.
    let track_a = dir.join("oracle_a.flac");
    let track_b = dir.join("oracle_b.flac");
    write_pulse_flac(&track_a, bpm_a, sr, 20, 220.0);
    write_pulse_flac(&track_b, bpm_b, sr, 20, 440.0);

    // Linear tempo ramp from 120 BPM at beat 4 to 132 BPM at beat 12 (beats 0..4 @ 120, 12..16 @ 132).
    let script_path = dir.join("oracle.mix");
    std::fs::write(
        &script_path,
        r#"
set { sample_rate = 48000 target_lufs = -14.0 initial_bpm = 120.0 }
track a "oracle_a.flac" { bpm = 120.0 downbeat = 0s }
track b "oracle_b.flac" { bpm = 132.0 downbeat = 0s }
timeline {
  play a on deck A at 0b { duration = 12b }
  play b on deck B at 8b { duration = 8b }
  set crossfader = -100% at 0b
  ramp tempo from 120 at 4b to 132 at 12b
  ramp crossfader from -100% at 8b to 100% at 12b
}
"#,
    )
    .unwrap();

    let mut svc = EngineService::new(dir.join("cache")).unwrap();
    svc.load_script(&script_path).unwrap();
    let out1 = dir.join("out1.flac");
    let out2 = dir.join("out2.flac");
    svc.render_full(&out1, &RenderOptions::default(), None).unwrap();
    svc.render_full(&out2, &RenderOptions::default(), None).unwrap();

    // Bit-identical determinism across repeated renders.
    assert_eq!(std::fs::read(&out1).unwrap(), std::fs::read(&out2).unwrap(), "render must be deterministic");

    let rendered = decode_flac_stereo(&out1).unwrap();
    // Closed-form analytical time integral (independent of mix_types::TempoMap):
    // 0..4: t = b * 60 / 120
    // 4..12: linear ramp B(b) = 120 + (132-120)*(b-4)/8 => integral 60/B(b) db = 60*8/12 * ln(B(b)/120)
    // 12..16: t(12) + (b - 12) * 60 / 132
    let oracle_sec = |b: f64| -> f64 {
        if b <= 4.0 {
            b * 60.0 / 120.0
        } else if b <= 12.0 {
            let b4 = 4.0 * 60.0 / 120.0;
            let slope = (132.0 - 120.0) / 8.0;
            let bpm_at_b = 120.0 + slope * (b - 4.0);
            b4 + (60.0 / slope) * (bpm_at_b / 120.0).ln()
        } else {
            let b12 = 4.0 * 60.0 / 120.0 + (60.0 / 1.5) * (132.0_f64 / 120.0).ln();
            b12 + (b - 12.0) * 60.0 / 132.0
        }
    };

    // Master TruePeakLimiter adds 5 ms (240 samples @ 48 kHz) look-ahead delay.
    let limiter_delay = (sr as f64 * 0.005).round() as usize;
    for beat in [0, 2, 4, 6, 8, 10, 12, 14] {
        let expected_sample = (oracle_sec(beat as f64) * sr as f64).round() as usize + limiter_delay;
        assert!(
            has_onset_near(&rendered.left, expected_sample, 96),
            "beat {beat} onset missing near analytical oracle sample {expected_sample}"
        );
    }

    // Spectral check: Deck A dominates before beat 4 (220 Hz), Deck B dominates after beat 13 (440 Hz).
    let s0 = (oracle_sec(0.0) * sr as f64).round() as usize;
    let s3 = (oracle_sec(3.5) * sr as f64).round() as usize;
    assert!(
        goertzel_power(&rendered.left[s0..s3], sr, 220.0) > goertzel_power(&rendered.left[s0..s3], sr, 440.0) * 5.0
    );

    let s13 = (oracle_sec(13.0) * sr as f64).round() as usize;
    let s15 = (oracle_sec(15.5) * sr as f64).round() as usize;
    assert!(
        goertzel_power(&rendered.left[s13..s15], sr, 440.0) > goertzel_power(&rendered.left[s13..s15], sr, 220.0) * 5.0
    );
}
