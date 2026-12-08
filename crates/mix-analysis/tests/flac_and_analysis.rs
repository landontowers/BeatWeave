use mix_analysis::{
    ANALYSIS_VERSION, AnalysisCache, StreamingFlacReader, analyze_flac_track, decode_flac_stereo, encode_flac_24bit,
    read_flac_info,
};

fn temp_dir(name: &str) -> tempfile::TempDir {
    tempfile::Builder::new().prefix(&format!("djmix-{name}-")).tempdir().unwrap()
}

fn assert_beatgrid_close(actual: &mix_analysis::AnalyzedTrack, expected: &mix_analysis::AnalyzedTrack) {
    let a = &actual.asset.beatgrid;
    let b = &expected.asset.beatgrid;
    assert!((a.bpm - b.bpm).abs() < 1e-12, "bpm {} != {}", a.bpm, b.bpm);
    assert!(
        (a.first_downbeat_sec - b.first_downbeat_sec).abs() < 1e-12,
        "first_downbeat_sec {} != {}",
        a.first_downbeat_sec,
        b.first_downbeat_sec
    );
    assert_eq!(a.time_signature, b.time_signature);
    assert_eq!(a.key, b.key);
    match (&a.custom_beats_sec, &b.custom_beats_sec) {
        (Some(xs), Some(ys)) => {
            assert_eq!(xs.len(), ys.len());
            assert!(xs.iter().zip(ys.iter()).all(|(x, y)| (x - y).abs() < 1e-12));
        }
        (None, None) => {}
        _ => panic!("custom_beats_sec mismatch: {:?} vs {:?}", a.custom_beats_sec, b.custom_beats_sec),
    }
}

#[test]
fn flac_round_trip_streaming_and_analysis() {
    let tmp = temp_dir("m2");
    let dir = tmp.path();
    let flac_path = dir.join("kick_128bpm.flac");

    // Generate 12 seconds of a 128 BPM synthetic kick/click pulse at 48 kHz
    let sr = 48_000_u32;
    let duration_sec = 12;
    let total_frames = sr as usize * duration_sec;
    let samples_per_beat = (sr as f64 * 60.0 / 128.0).round() as usize;

    let mut left = vec![0.0_f64; total_frames];
    let mut right = vec![0.0_f64; total_frames];

    for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
        let pos_in_beat = i % samples_per_beat;
        let s = if pos_in_beat < 1200 {
            let env = (-(pos_in_beat as f64) / 300.0).exp();
            let tone = (2.0 * std::f64::consts::PI * 90.0 * pos_in_beat as f64 / sr as f64).sin();
            0.7 * env * tone
        } else {
            0.0
        };
        *l = s;
        *r = s;
    }

    encode_flac_24bit(&flac_path, sr, &left, &right).expect("encode 24-bit FLAC");

    let info = read_flac_info(&flac_path).expect("read info");
    assert_eq!(info.sample_rate, sr);
    assert_eq!(info.channels, 2);
    assert_eq!(info.bits_per_sample, 24);
    assert_eq!(info.total_samples, Some(total_frames as u64));

    // Full decode check
    let decoded = decode_flac_stereo(&flac_path).expect("decode FLAC");
    assert_eq!(decoded.left.len(), total_frames);
    let max_err = decoded.left.iter().zip(left.iter()).map(|(a, b)| (a - b).abs()).fold(0.0_f64, f64::max);
    assert!(max_err < 1e-6, "24-bit quantization error too high: {max_err}");

    // Streaming reader check
    let mut stream = StreamingFlacReader::open(&flac_path).expect("open stream");
    stream.skip_frames(1000).expect("skip 1000 frames");
    let mut sl = vec![0.0; 512];
    let mut sr_buf = vec![0.0; 512];
    let got = stream.read_frames(&mut sl, &mut sr_buf).expect("read stream");
    assert_eq!(got, 512);
    for (i, &sample) in sl.iter().enumerate() {
        assert!((sample - decoded.left[1000 + i]).abs() < 1e-9);
    }

    // Analysis + BLAKE3 cache check
    let cache = AnalysisCache::new(dir.join("cache")).expect("cache init");
    let analyzed = cache.load_or_analyze("kick".into(), &flac_path).expect("analyze track");
    assert_eq!(analyzed.analysis_version, ANALYSIS_VERSION);
    let grid = &analyzed.asset.beatgrid;
    assert_eq!(grid.bpm, 128.0, "steady kicks should give an exact integer BPM");
    assert!(grid.custom_beats_sec.is_none(), "constant grid needs no per-beat list");
    // Kicks start at 0 s, so the first downbeat must sit on a kick.
    let off = grid.first_downbeat_sec.rem_euclid(60.0 / 128.0);
    assert!(off.min(60.0 / 128.0 - off) < 0.010, "downbeat {}", grid.first_downbeat_sec);
    assert!(!analyzed.peaks.buckets.is_empty());

    // Second call should hit cache cleanly
    let cached = cache.load_or_analyze("kick2".into(), &flac_path).expect("cache hit");
    assert_eq!(cached.asset.id, "kick2");
    assert_beatgrid_close(&cached, &analyzed);

    // A current-version entry is served as stored; one from an older analyzer is recomputed.
    let cache_file = std::fs::read_dir(dir.join("cache"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    let tamper = |version: u32| {
        let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(&cache_file).unwrap()).unwrap();
        json["analysis_version"] = version.into();
        json["asset"]["beatgrid"]["bpm"] = 999.0.into();
        std::fs::write(&cache_file, serde_json::to_vec(&json).unwrap()).unwrap();
    };
    tamper(ANALYSIS_VERSION);
    let served = cache.load_or_analyze("kick".into(), &flac_path).unwrap();
    assert_eq!(served.asset.beatgrid.bpm, 999.0);
    tamper(0);
    let recomputed = cache.load_or_analyze("kick".into(), &flac_path).unwrap();
    assert_beatgrid_close(&recomputed, &analyzed);

    let cleared = cache.clear().expect("clear cache");
    assert_eq!(cleared, 1);
    assert_eq!(cache.clear().expect("clear empty cache"), 0);
}

/// A 140 BPM track shaped like dance music: an 8-bar beatless intro, a drop, a breakdown and
/// a second drop, with bar 1 at 0.25 s. Beat trackers drift through the intro, so their own
/// first downbeat is unreliable; the analyzer must land on the real bar grid.
#[test]
fn analyzer_finds_bar_grid_of_structured_track() {
    let tmp = temp_dir("structured");
    let dir = tmp.path();
    let path = dir.join("structured_140.flac");
    let sr = 44_100_u32;
    let period = 60.0 / 140.0;
    let bar1 = 0.25;
    let drums_in_bar = |bar: i64| (8..16).contains(&bar) || (20..28).contains(&bar);
    let total = ((bar1 + 28.0 * 4.0 * period + 1.0) * sr as f64) as usize;
    let tau = 2.0 * std::f64::consts::PI;
    let (mut left, mut right) = (vec![0.0_f64; total], vec![0.0_f64; total]);
    for i in 0..total {
        let t = i as f64 / sr as f64;
        let pad = 0.06 * ((tau * 220.0 * t).sin() + (tau * 277.18 * t).sin() + (tau * 329.63 * t).sin());
        let beat = ((t - bar1) / period).floor() as i64;
        let in_beat = t - (bar1 + beat as f64 * period);
        let drums = t >= bar1 && drums_in_bar(beat.div_euclid(4));
        let (kick, bass, hat) = if drums {
            let kick = 0.6 * (-in_beat / 0.04).exp() * (tau * 55.0 * in_beat).sin();
            let bass = 0.25 * (tau * 41.2 * t).sin();
            // Off-beat hat: a short high-frequency burst halfway through each beat.
            let h = in_beat - 0.5 * period;
            let hat = if (0.0..0.02).contains(&h) { 0.1 * (-h / 0.004).exp() * (tau * 7_000.0 * h).sin() } else { 0.0 };
            (kick, bass, hat)
        } else {
            (0.0, 0.0, 0.0)
        };
        left[i] = pad + kick + bass + hat;
        right[i] = pad + kick + bass - hat;
    }
    encode_flac_24bit(&path, sr, &left, &right).expect("encode");

    let analyzed = analyze_flac_track("structured".into(), &path).expect("analyze");
    let grid = &analyzed.asset.beatgrid;
    assert_eq!(grid.bpm, 140.0);
    assert!(grid.custom_beats_sec.is_none());
    assert!(
        (grid.first_downbeat_sec - bar1).abs() < 0.010,
        "first downbeat {:.4}s, expected {bar1}s",
        grid.first_downbeat_sec
    );
}

/// Pins beat-tracker accuracy across tempos (72–172 BPM), sample rates, downbeat offsets, and
/// swing, explicitly recording any octave fold so regressions are caught immediately (`TEST-16`).
#[test]
fn analyzer_synthetic_table_pins_bpm_range_swing_offset_and_octave_behavior() {
    struct Case {
        label: &'static str,
        sr: u32,
        true_bpm: f64,
        expected_bpm: f64,
        downbeat_sec: f64,
        swing_ratio: f64, // 0.5 = straight 8ths, 0.6 = swung 8ths
    }

    let cases = [
        Case {
            label: "downtempo_85",
            sr: 44_100,
            true_bpm: 85.0,
            expected_bpm: 85.0,
            downbeat_sec: 0.0,
            swing_ratio: 0.5,
        },
        Case {
            label: "house_124",
            sr: 44_100,
            true_bpm: 124.0,
            expected_bpm: 124.0,
            downbeat_sec: 0.0,
            swing_ratio: 0.5,
        },
        Case {
            label: "offset_122_48k",
            sr: 48_000,
            true_bpm: 122.0,
            expected_bpm: 122.0,
            downbeat_sec: 0.375,
            swing_ratio: 0.5,
        },
        Case {
            label: "swing_126",
            sr: 44_100,
            true_bpm: 126.0,
            expected_bpm: 126.0,
            downbeat_sec: 0.1,
            swing_ratio: 0.6,
        },
        Case {
            label: "techno_140",
            sr: 48_000,
            true_bpm: 140.0,
            expected_bpm: 140.0,
            downbeat_sec: 0.0,
            swing_ratio: 0.5,
        },
        // Known octave fold: tempos above ~160 BPM fold to half-time (86.0 instead of 172.0).
        Case { label: "dnb_172", sr: 44_100, true_bpm: 172.0, expected_bpm: 86.0, downbeat_sec: 0.0, swing_ratio: 0.5 },
    ];

    let tmp = temp_dir("table");
    let tau = 2.0 * std::f64::consts::PI;

    for c in cases {
        let period = 60.0 / c.true_bpm;
        let total = ((c.downbeat_sec + 32.0 * period + 0.5) * c.sr as f64) as usize;
        let mut left = vec![0.0_f64; total];
        let mut right = vec![0.0_f64; total];
        for i in 0..total {
            let t = i as f64 / c.sr as f64;
            if t < c.downbeat_sec {
                continue;
            }
            let beat = ((t - c.downbeat_sec) / period).floor() as i64;
            let in_beat = t - (c.downbeat_sec + beat as f64 * period);
            let is_downbeat = beat.rem_euclid(4) == 0;
            let kick_amp = if is_downbeat { 0.85 } else { 0.6 };
            let kick = kick_amp * (-in_beat / 0.035).exp() * (tau * 58.0 * in_beat).sin();
            let h = in_beat - c.swing_ratio * period;
            let hat =
                if (0.0..0.018).contains(&h) { 0.18 * (-h / 0.004).exp() * (tau * 6_500.0 * h).sin() } else { 0.0 };
            left[i] = kick + hat;
            right[i] = kick - hat;
        }
        let path = tmp.path().join(format!("{}.flac", c.label));
        encode_flac_24bit(&path, c.sr, &left, &right).expect("encode");
        let analyzed = analyze_flac_track(c.label.into(), &path).expect("analyze");
        let grid = &analyzed.asset.beatgrid;
        assert!(
            (grid.bpm - c.expected_bpm).abs() <= 1.0,
            "{}: got BPM {:.2}, expected {:.2} (true {:.2})",
            c.label,
            grid.bpm,
            c.expected_bpm,
            c.true_bpm
        );
        // Downbeat phase check modulo one beat period
        let phase_err = ((grid.first_downbeat_sec - c.downbeat_sec).rem_euclid(period))
            .min(period - ((grid.first_downbeat_sec - c.downbeat_sec).rem_euclid(period)));
        assert!(
            phase_err < 0.025,
            "{}: beat phase error {:.4}s (first_downbeat={:.4}s, expected={:.4}s)",
            c.label,
            phase_err,
            grid.first_downbeat_sec,
            c.downbeat_sec
        );
    }
}
