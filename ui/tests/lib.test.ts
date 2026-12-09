import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

import { FLAC_FILTER, MIX_FILTER, SETLIST_FILTER } from '../src/lib/dialogFilters.ts';
import { barsLabel, bpmLabel, clock, fmtBars, formatDuration } from '../src/lib/format.ts';
import { parseNumberField } from '../src/lib/numberField.ts';
import {
  finishRulerDrag,
  hitCycleRange,
  placementHitAt,
  rulerGridStep,
  stepLoopRegionDrag,
  stepRulerDrag,
  stepTrimDrag,
} from '../src/lib/timeline/gestures.ts';
import { visibleKeyframeRange } from '../src/lib/timeline/draw/lanes.ts';
import { buildLibraryPathIndex } from '../src/lib/trackLabel.ts';
import {
  beatToX,
  distToCurve,
  evalMixBpmAtBeat,
  fmtBeats,
  songZeroBeat,
  valToY,
  xToBeat,
  yToNorm,
} from '../src/lib/timeline/geometry.ts';

import {
  childFolders,
  folderAndDescendants,
  folderCounts,
  folderPath,
  freeName,
  selectionExists,
  tracksInSelection,
} from '../src/lib/libraryOrg.ts';
import {
  curveShape,
  curveTypeForTension,
  draggedSCurveTension,
  formatDslCurveForTension,
  initialCurveTension,
  perpendicularDistToSegmentLine,
} from '../src/lib/curves.ts';
import {
  DECK_DEFAULT_HEIGHT,
  DECK_MAX_HEIGHT,
  DECK_MIN_HEIGHT,
  autoDeckHeight,
  clampDeckHeight,
  draggedDeckHeight,
  hitDeckBoundary,
} from '../src/lib/deckLayout.ts';
import {
  effectRuns,
  selectEffectsForSongs,
  selectEffectsInRange,
  targetDeck,
} from '../src/lib/effectRange.ts';
import {
  canDrawInitialPoints,
  clampBeatToSong,
  connectableNeighbors,
  connectedRegions,
  effectPlacementBounds,
  findCoveringPlacement,
  findNearestKeyframeHit,
  isKeyframeUnconnected,
  isSegmentConnected,
  keyframeDragBounds,
  pendingPlacementBounds,
} from '../src/lib/effectPlacement.ts';
import {
  computeSyncedMoves,
  selectPlacementsInBox,
  toggleSelectionId,
} from '../src/lib/placementSelection.ts';
import { encodePeakTexel, packedTextureDimensions, paddedTexels } from '../src/lib/glWaveform.ts';
import { PEAK_TEXEL, peakCount, peakValue } from '../src/lib/peakTexels.ts';
import type { PeakBucket } from '../src/ipc/types.ts';
import { buildSongColorMap, songColorByIndex } from '../src/lib/songColors.ts';
import {
  collectCombinableSplitSeams,
  findHitSplitSeam,
  isCombinableSplitPair,
} from '../src/lib/clipSplitSeam.ts';
import {
  formatDeckClipLabel,
  formatTrackDisplayName,
  parseTrackPath,
  resolveTrackNameParts,
} from '../src/lib/trackLabel.ts';
import {
  EFFECT_CONTROLS,
  applyFxSettingsSchema,
  MANIP_SPECS,
  RISER_STYLES,
  formatBarBeat,
  formatTimecode,
  noteName,
} from '../src/lib/manipSpecs.ts';
import { LINE_PX, WheelPanner, wheelDeltaPx } from '../src/lib/wheel.ts';

test('curveShape evaluates Linear, SCurve, Step, Exponential, and Logarithmic segments', () => {
  assert.equal(curveShape('Linear', -0.5), 0);
  assert.equal(curveShape('Linear', 0.25), 0.25);
  assert.equal(curveShape('Linear', 1.5), 1);

  assert.equal(curveShape('SCurve', 0), 0);
  assert.ok(Math.abs(curveShape('SCurve', 0.5) - 0.5) < 1e-12);
  assert.equal(curveShape('SCurve', 1), 1);

  assert.equal(curveShape('Step', 0), 0);
  assert.equal(curveShape('Step', 0.999), 0);
  assert.equal(curveShape('Step', 1), 1);

  assert.ok(Math.abs(curveShape({ Exponential: { tension: 2 } }, 0.5) - 0.25) < 1e-12);
  assert.ok(Math.abs(curveShape({ Logarithmic: { tension: 2 } }, 0.5) - 0.75) < 1e-12);

  assert.ok(Math.abs(curveShape({ SCurveWeighted: { tension: 1 } }, 0.25) - 0.25) < 1e-12);
  assert.ok(Math.abs(curveShape({ SCurveWeighted: { tension: 3 } }, 0.5) - 0.5) < 1e-12);
  assert.ok(curveShape({ SCurveWeighted: { tension: 3 } }, 0.25) < 0.05);
  assert.ok(curveShape({ SCurveWeighted: { tension: 3 } }, 0.75) > 0.95);

  // Dragging away from center increases S-curve tension; returning near center snaps back to Linear.
  assert.equal(initialCurveTension('Linear'), 1);
  assert.equal(perpendicularDistToSegmentLine(50, 50, 0, 100, 100, 0), 0);
  const tOut = draggedSCurveTension({
    initialTension: 1,
    startDistPx: 0,
    currentDistPx: 56,
  });
  assert.equal(tOut, 3);
  assert.deepEqual(curveTypeForTension(tOut), { SCurveWeighted: { tension: 3 } });
  assert.equal(formatDslCurveForTension(tOut), 's_curve(3.00)');

  const tBack = draggedSCurveTension({
    initialTension: 3,
    startDistPx: 56,
    currentDistPx: 3,
  });
  assert.equal(tBack, 1);
  assert.equal(curveTypeForTension(tBack), 'Linear');
  assert.equal(formatDslCurveForTension(tBack), null);
});

test('targetDeck identifies deck vs mix-wide targets', () => {
  assert.equal(targetDeck('MasterTempoBpm'), null);
  assert.equal(targetDeck('Crossfader'), null);
  assert.equal(targetDeck({ BusParam: { bus: 'reverb', param: 'size' } }), null);
  assert.equal(targetDeck({ DeckFader: { deck: 'A' } }), 'A');
  assert.equal(
    targetDeck({ DeckInsertFx: { deck: 'B', fx_id: 'echo', param: 'time' } }),
    'B',
  );
});

const kf = (beat: number, value: number, stmt_id: number, template_call_id: number | null = null) => ({
  time: { beat, seconds: beat * 0.5, sample: Math.round(beat * 24000) },
  value,
  curve: 'Linear' as const,
  origin: { node_id: stmt_id, byte_start: 0, byte_end: 1, template_call_id, stmt_id, song: null },
});

test('effectRuns splits runs at resting stretches and selectEffectsInRange respects boundaries & shared statements', () => {
  const eqTrack = {
    target: { DeckEq: { deck: 'A', band: 'Low' as const } },
    default_value: 1,
    keyframes: [
      kf(4, 1, 10),
      kf(8, 0, 10),
      kf(12, 1, 11),
      // Gap at rest (12 -> 20 both at 1) splits into a second effect run
      kf(20, 1, 12),
      kf(24, 0, 12),
    ],
  };

  const runs = effectRuns(eqTrack);
  assert.equal(runs.length, 2);
  assert.deepEqual([runs[0].start, runs[0].end], [4, 12]);
  assert.deepEqual([runs[1].start, runs[1].end], [20, 24]);

  // Statement 11 touches beat 12 (run 1), while statement 20 spans deck A & deck B (shared template call 50)
  const deckBTpl = {
    target: { DeckFader: { deck: 'B' } },
    default_value: 1,
    keyframes: [kf(6, 0.5, 21, 50), kf(30, 1.0, 22, 50)],
  };
  const deckATpl = {
    target: { DeckFader: { deck: 'A' } },
    default_value: 1,
    keyframes: [kf(6, 0.2, 23, 50), kf(10, 1.0, 24, 50)],
  };

  const mix = {
    sample_rate: 48000,
    initial_bpm: 128,
    target_lufs: -14,
    true_peak_ceiling_db: -1,
    tempo_mode: 'Manual' as const,
    default_echo_beats: 0.75,
    fx_defaults: {
      echo_beats: 0.75,
      echo_feedback: 0.5,
      echo_damping: 0.3,
      reverb_size: 0.8,
      reverb_damping: 0.3,
      gate_rate_beats: 0.5,
      gate_duty: 0.5,
      roll_beats: 0.25,
      crush_bits: 8,
      crush_downsample: 4,
      drive_amount: 3,
      flanger_rate_hz: 0.4,
      flanger_feedback: 0.4,
      phaser_rate_hz: 0.4,
      phaser_feedback: 0.4,
      chorus_rate_hz: 0.5,
      chorus_depth_ms: 4.0,
      duck_rate_beats: 1.0,
      duck_release: 0.5,
      autopan_rate_beats: 1.0,
      tremolo_rate_beats: 0.5,
      shimmer_beats: 0.5,
      shimmer_feedback: 0.4,
      riser_res: 2.0,
      riser_style: 0,
      riser_pitch: 0,
      riser_range: 12,
      lpf_res: 0.7,
      hpf_res: 0.7,
    },
    decks: ['A', 'B'],
    fx_buses: ['echo', 'reverb'],
    tracks: {},
    tempo_map: { segments: [] },
    placements: [],
    automations: [eqTrack, deckATpl, deckBTpl],
    markers: [],
  };

  // Range [14, 0] (reversed bounds) on deck A excludes template call 50 (only touches [6, 10] which is out,
  // and even on [4, 14] deck A's tpl run ends at 10 while deck B's tpl run ends at 30 so template call 50 stays whole!)
  const sel = selectEffectsInRange(mix, 4, 14, ['A'], () => true);
  assert.deepEqual(sel.ids, [10, 11]);
  assert.equal(sel.effects, 1);

  const reversed = selectEffectsInRange(mix, 26, 18, ['A'], () => true);
  assert.deepEqual(reversed.ids, [12]);
  assert.equal(reversed.effects, 1);
});

test('selectEffectsForSongs targets a specific song and optionally a specific effect', () => {
  const songKf = (
    beat: number,
    value: number,
    stmt_id: number,
    song: number | null,
    template_call_id: number | null = null,
  ) => ({
    time: { beat, seconds: beat * 0.5, sample: Math.round(beat * 24000) },
    value,
    curve: 'Linear' as const,
    origin: { node_id: stmt_id, byte_start: 0, byte_end: 1, template_call_id, stmt_id, song },
  });

  const placement = (id: number, deck: string, set_start_beat: number, duration_beats: number) => ({
    id,
    track_id: `song_${id}`,
    deck,
    set_start_beat,
    track_cue_in_beat: 0,
    duration_beats,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  });

  const song1 = placement(1, 'A', 0, 64);
  const song2SameDeck = placement(2, 'A', 48, 48); // Overlaps tail of song 1 on Deck A
  const song3OtherDeck = placement(3, 'B', 0, 64);

  const eqA = {
    target: { DeckEq: { deck: 'A', band: 'Low' as const } },
    default_value: 1,
    keyframes: [
      songKf(8, 0, 101, 1), // song 1 eq.low (region 1)
      songKf(16, 1, 101, 1),
      songKf(32, 0.2, 102, 1), // song 1 eq.low (region 2)
      songKf(52, 0.4, 103, null), // deck-level eq inside BOTH song 1 & song 2 span -> song 1 & 2 if wholly inside
      songKf(56, 0.5, 201, 2), // song 2 eq.low (even though < 64b, owned strictly by song 2!)
    ],
  };
  const echoA = {
    target: { DeckSend: { deck: 'A', bus: 'echo' } },
    default_value: 0,
    keyframes: [
      songKf(24, 0.5, 104, 1), // song 1 echo
      songKf(60, 0.7, 202, 2), // song 2 echo
    ],
  };
  const sharedTplA = {
    target: { DeckFader: { deck: 'A' } },
    default_value: 1,
    keyframes: [songKf(10, 0.5, 301, null, 99), songKf(70, 1.0, 302, null, 99)], // cross-song template
  };
  const eqB = {
    target: { DeckEq: { deck: 'B', band: 'Low' as const } },
    default_value: 1,
    keyframes: [songKf(8, 0, 401, 3)],
  };

  const mix = {
    sample_rate: 48000,
    initial_bpm: 128,
    target_lufs: -14,
    true_peak_ceiling_db: -1,
    tempo_mode: 'Manual' as const,
    default_echo_beats: 0.75,
    fx_defaults: {} as any,
    decks: ['A', 'B'],
    fx_buses: ['echo', 'reverb', 'shimmer'],
    tracks: {},
    tempo_map: { segments: [] },
    placements: [song1, song2SameDeck, song3OtherDeck],
    automations: [eqA, echoA, sharedTplA, eqB],
    markers: [],
  };

  const eqSpec = MANIP_SPECS.find((s) => s.kind === 'eq.low')!;
  const song1EqOnly = selectEffectsForSongs(mix, [song1], (t, s) => eqSpec.matches(t.target, s.deck));
  assert.deepEqual(song1EqOnly.ids, [101, 102, 103]);

  const song1All = selectEffectsForSongs(mix, [song1], () => true);
  assert.deepEqual(song1All.ids, [101, 102, 103, 104]);

  const song2EqOnly = selectEffectsForSongs(mix, [song2SameDeck], (t, s) =>
    eqSpec.matches(t.target, s.deck),
  );
  assert.deepEqual(song2EqOnly.ids, [103, 201]);

  const song3All = selectEffectsForSongs(mix, [song3OtherDeck], () => true);
  assert.deepEqual(song3All.ids, [401]);
});

test('wheelDeltaPx converts pixel/line/page modes and WheelPanner handles notches vs trackpad streams', () => {
  assert.equal(wheelDeltaPx(5, 0, 800), 5);
  assert.equal(wheelDeltaPx(2, 1, 800), 2 * LINE_PX);
  assert.equal(wheelDeltaPx(-1, 2, 600), -600);

  const panner = new WheelPanner();
  // Lone slow notch (large initial gap) gets boosted to at least LINE_PX keeping sign
  assert.equal(panner.panPx(-4, 0, 1000), -LINE_PX);
  // Continuous trackpad frame within 16ms is preserved 1:1
  assert.equal(panner.panPx(-4, 0, 1010), -4);
  // Diagonal trackpad motion (non-zero acrossPx) is always preserved 1:1 regardless of timestamp gap
  assert.equal(panner.panPx(7, 2, 5000), 7);
});

test('MANIP_SPECS normalization round-trips, EFFECT_CONTROLS presets, and time formatting', () => {
  for (const spec of MANIP_SPECS) {
    const n = spec.toNorm(spec.defaultPhysical);
    const back = spec.fromNorm(n);
    assert.ok(
      Math.abs(back - spec.defaultPhysical) < 1e-6,
      `${spec.kind} failed round-trip: ${spec.defaultPhysical} -> ${n} -> ${back}`,
    );
  }

  // echo.time has presets including 3/4 and formats known beat divisions nicely
  assert.equal(MANIP_SPECS.some((s) => (s.kind as string) === 'tempo'), false);
  const echoSpec = MANIP_SPECS.find((s) => s.kind === 'echo.time')!;
  assert.equal(echoSpec.formatDisplay(0.75), '3/4b');
  assert.equal(echoSpec.formatDisplay(0.333), '0.33b');
  assert.ok(EFFECT_CONTROLS['gate.mix']?.length === 2);
  assert.ok(EFFECT_CONTROLS['echo.time']?.some((c) => c.presets?.some((p) => p.label === '3/4')));
  const lpfSpec = MANIP_SPECS.find((s) => s.kind === 'lpf.mix')!;
  const hpfSpec = MANIP_SPECS.find((s) => s.kind === 'hpf.mix')!;
  assert.equal(lpfSpec.formatDisplay(0), '0% (Off)');
  assert.ok(lpfSpec.formatDisplay(0.5).includes('693 Hz'));
  assert.equal(hpfSpec.formatDisplay(0), '0% (Off)');
  assert.ok(hpfSpec.formatDisplay(0.5).includes('529 Hz'));
  assert.equal(EFFECT_CONTROLS['lpf.mix']?.[0]?.key, 'lpf_res');
  assert.equal(EFFECT_CONTROLS['hpf.mix']?.[0]?.key, 'hpf_res');

  const lpfRes = EFFECT_CONTROLS['lpf.mix']![0]!;
  const origMax = lpfRes.max;
  applyFxSettingsSchema([
    {
      key: 'lpf_res',
      field: 'lpf_res',
      param: 'lpf.res',
      min: 0.5,
      max: 12.0,
      suffix: '',
      round: false,
      default_value: 1.0,
    },
  ]);
  assert.equal(lpfRes.max, 12.0);
  lpfRes.max = origMax;

  assert.equal(formatTimecode(0), '00:00.00');
  assert.equal(formatTimecode(65.25), '01:05.25');
  assert.equal(formatTimecode(-5), '00:00.00');

  assert.equal(formatBarBeat(0), 'Bar 1.1');
  assert.equal(formatBarBeat(5.5), 'Bar 2.2.5');
});

test('deckLayout keeps all decks uniformly sized, clamps bounds, and tracks dragged boundaries', () => {
  assert.equal(clampDeckHeight(10), DECK_MIN_HEIGHT);
  assert.equal(clampDeckHeight(999), DECK_MAX_HEIGHT);
  assert.equal(clampDeckHeight(Number.NaN), DECK_DEFAULT_HEIGHT);

  assert.equal(autoDeckHeight(400, 2), 200);
  assert.equal(autoDeckHeight(100, 4), 124);
  assert.equal(autoDeckHeight(800, 2), 220);

  // Dragging Deck A (idx 0) moves 1:1; dragging Deck B (idx 1) moves 1:2 so B's bottom border tracks the cursor
  assert.equal(draggedDeckHeight(164, 40, 0), 204);
  assert.equal(draggedDeckHeight(164, 40, 1), 184);
  assert.equal(draggedDeckHeight(100, -500, 0), DECK_MIN_HEIGHT);

  // Hit-testing deck boundaries
  assert.equal(hitDeckBoundary(0, 2, 164), null);
  assert.equal(hitDeckBoundary(162, 2, 164), 0);
  assert.equal(hitDeckBoundary(330, 2, 164), 1);
  assert.equal(hitDeckBoundary(250, 2, 164), null);
});

test('buildSongColorMap assigns distinct colors per song across timeline, minimap, and tracks', () => {
  const mkAsset = (id: string) => ({
    id,
    path: `${id}.flac`,
    duration_samples: 48000,
    sample_rate: 48000,
    integrated_lufs: -14,
    beatgrid: { bpm: 120, first_downbeat_sec: 0, time_signature: [4, 4] as [number, number], key: null, custom_beats_sec: null },
  });
  const mkPlacement = (id: number, track_id: string, set_start_beat: number) => ({
    id,
    track_id,
    deck: 'A',
    set_start_beat,
    track_cue_in_beat: 0,
    duration_beats: 16,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  });

  const colors = buildSongColorMap({
    tracks: { song_a: mkAsset('song_a'), song_b: mkAsset('song_b'), unused: mkAsset('unused') },
    placements: [
      mkPlacement(2, 'song_b', 16),
      mkPlacement(1, 'song_a', 0),
      mkPlacement(3, 'song_a', 32), // Split second part of song_a gets the same color as placement 1
    ],
  });

  assert.equal(colors.get('song_a')?.hex, songColorByIndex(0).hex);
  assert.equal(colors.get('song_b')?.hex, songColorByIndex(1).hex);
  assert.equal(colors.get('unused')?.hex, songColorByIndex(2).hex);
  assert.notEqual(colors.get('song_a')?.hex, colors.get('song_b')?.hex);
});

test('glWaveform packs oversized peak counts into tiled 2D RGBA8 textures accurately', () => {
  assert.deepEqual(packedTextureDimensions(500, 2048), { width: 500, height: 1 });
  assert.deepEqual(packedTextureDimensions(32768, 4096), { width: 4096, height: 8 });
  assert.deepEqual(packedTextureDimensions(5000, 2048), { width: 2048, height: 3 });

  const buf = new Uint8Array(8);
  encodePeakTexel({ min: -0.5, max: 1.0, rms: 0.4, low: 1.0, mid_high: 0.5 }, buf, 4);
  // Decoded values = byte / 255 * 2.0
  assert.equal(Math.round((buf[4] / 255) * 200) / 100, 1.0);
  assert.equal(Math.round((buf[5] / 255) * 200) / 100, 0.5);
  assert.equal(Math.round((buf[6] / 255) * 200) / 100, 1.0);
  assert.equal(Math.round((buf[7] / 255) * 200) / 100, 0.4);

  // The backend sends the same bytes (`peak_texels` in mix-tauri, checked against this fixture).
  const fixture = JSON.parse(readFileSync(join(import.meta.dirname, 'fixtures', 'ipc', 'contract.json'), 'utf8'));
  const { buckets, bytes } = fixture.peakTexels;
  const packed = new Uint8Array(buckets.length * PEAK_TEXEL.size);
  buckets.forEach((b: PeakBucket, i: number) => encodePeakTexel(b, packed, i * PEAK_TEXEL.size));
  assert.deepEqual(Array.from(packed), bytes);
  assert.equal(peakCount(packed), 2);
  assert.equal(peakValue(packed, 0, PEAK_TEXEL.low), (128 / 255) * 2);

  // A texture with spare texels is zero-padded; one that fits exactly is used as it is.
  assert.equal(paddedTexels(packed, 2, 1), packed);
  assert.deepEqual(Array.from(paddedTexels(packed, 3, 1)), [...bytes, 0, 0, 0, 0]);
});

test('effectPlacement requires a covering song for deck effects and bounds drags to that song', () => {
  const mkPlacement = (
    id: number,
    deck: string,
    set_start_beat: number,
    duration_beats: number,
    track_cue_in_beat = 0,
  ) => ({
    id,
    track_id: `t${id}`,
    deck,
    set_start_beat,
    track_cue_in_beat,
    duration_beats,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  });
  const mkKf = (beat: number, song: number | null) => ({
    time: { beat, sample: 0 },
    value: 0.5,
    curve: 'Linear' as const,
    origin:
      song === null
        ? null
        : { node_id: 1, byte_start: 0, byte_end: 10, template_call_id: null, stmt_id: 1, song },
  });

  const placements = [mkPlacement(1, 'A', 16, 48, 8), mkPlacement(2, 'A', 80, 32, 0)];

  assert.equal(findCoveringPlacement(placements, 'A', 8), undefined);
  assert.equal(findCoveringPlacement(placements, 'A', 70), undefined);
  assert.equal(findCoveringPlacement(placements, 'B', 24), undefined);
  assert.equal(effectPlacementBounds('eq.low', 'A', 8, placements, 160), null);
  assert.equal(effectPlacementBounds('fader', 'A', 70, placements, 160), null);
  assert.equal(effectPlacementBounds('eq.low', 'B', 24, placements, 160), null);

  assert.deepEqual(effectPlacementBounds('eq.low', 'A', 24, placements, 160), {
    minBeat: 16,
    maxBeat: 64,
    song: placements[0],
  });

  assert.deepEqual(keyframeDragBounds(placements[0], undefined, undefined, 160), {
    minBeat: 16,
    maxBeat: 64,
  });
  assert.deepEqual(keyframeDragBounds(placements[0], 20, 90, 160), {
    minBeat: 20.05,
    maxBeat: 64,
  });

  const eqTrack = {
    target: { DeckEq: { deck: 'A', band: 'Low' as const } },
    default_value: 1,
    keyframes: [mkKf(20, 1), mkKf(50, 1)],
  };
  // Inside existing connected region [20, 50]: must click the line, not empty space
  assert.equal(canDrawInitialPoints('eq.low', eqTrack, placements, 'A', 30, 160), null);
  // Beyond existing connected region on the SAME song [16, 64]: starts a new unconnected point
  assert.deepEqual(canDrawInitialPoints('eq.low', eqTrack, placements, 'A', 56, 160), {
    minBeat: 50.05,
    maxBeat: 64,
    song: placements[0],
  });
  assert.deepEqual(canDrawInitialPoints('eq.low', eqTrack, placements, 'A', 17, 160), {
    minBeat: 16,
    maxBeat: 19.95,
    song: placements[0],
  });
  assert.equal(canDrawInitialPoints('eq.low', eqTrack, placements, 'A', 70, 160), null);
  assert.deepEqual(canDrawInitialPoints('eq.low', eqTrack, placements, 'A', 90, 160), {
    minBeat: 80,
    maxBeat: 112,
    song: placements[1],
  });

  // Two disconnected regions + an isolated point in the middle
  const mkFlagKf = (beat: number, song: number | null, prev: boolean, next: boolean) => ({
    ...mkKf(beat, song),
    connect_prev: prev,
    connect_next: next,
  });
  const multiTrack = {
    target: { DeckEq: { deck: 'A', band: 'Low' as const } },
    default_value: 1,
    keyframes: [
      mkFlagKf(18, 1, false, true),
      mkFlagKf(24, 1, true, false),
      mkFlagKf(32, 1, false, false),
      mkFlagKf(44, 1, false, true),
      mkFlagKf(52, 1, true, false),
    ],
  };
  assert.deepEqual(connectedRegions(multiTrack), [
    { start: 18, end: 24 },
    { start: 44, end: 52 },
  ]);
  assert.equal(isSegmentConnected(multiTrack, 0), true);
  assert.equal(isSegmentConnected(multiTrack, 1), false);
  assert.equal(isSegmentConnected(multiTrack, 2), false);
  assert.equal(isSegmentConnected(multiTrack, 3), true);
  assert.equal(isKeyframeUnconnected(multiTrack, 2), true);
  assert.equal(isKeyframeUnconnected(multiTrack, 1), false);
  // Isolated point at 32 (index 2) can connect to 24 (left) or 44 (right) on the same song
  const cands = connectableNeighbors(multiTrack, 2);
  assert.deepEqual(
    cands.map((c) => [c.left.time.beat, c.right.time.beat]),
    [
      [24, 32],
      [32, 44],
    ],
  );
  // Inside gap [24, 44] around 32 -> allowed; inside [44, 52] -> rejected
  assert.deepEqual(canDrawInitialPoints('eq.low', multiTrack, placements, 'A', 36, 160), {
    minBeat: 32.05,
    maxBeat: 43.95,
    song: placements[0],
  });
  assert.equal(canDrawInitialPoints('eq.low', multiTrack, placements, 'A', 48, 160), null);
  assert.equal(effectRuns(multiTrack).length, 3);
  // Two-click anchor at 32 can move across [24.05, 43.95] without crossing neighboring regions
  assert.deepEqual(pendingPlacementBounds(multiTrack, placements[0], 32, 160), {
    minBeat: 24.05,
    maxBeat: 43.95,
  });

  assert.equal(clampBeatToSong(placements[0], 4), 16);
  assert.equal(clampBeatToSong(placements[0], 100), 64);
  assert.equal(clampBeatToSong(placements[0], 32), 32);
  assert.equal(clampBeatToSong(undefined, -5), 0);
});

test('placementSelection toggles ids and keeps multi-song moves rigidly in sync', () => {
  assert.deepEqual(toggleSelectionId([], 1), [1]);
  assert.deepEqual(toggleSelectionId([1, 2], 3), [1, 2, 3]);
  assert.deepEqual(toggleSelectionId([1, 2, 3], 2), [1, 3]);

  const mkP = (id: number, deck: string, set_start_beat: number) => ({
    id,
    track_id: `t${id}`,
    deck,
    set_start_beat,
    track_cue_in_beat: 0,
    duration_beats: 32,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  });

  const placements = [mkP(1, 'A', 16), mkP(2, 'B', 48), mkP(3, 'A', 96)];
  const decks4 = ['A', 'B', 'C', 'D'];

  // Select songs 1 (Deck A, 16) and 2 (Deck B, 48); drag song 2 +16b and down 1 deck (B -> C).
  const res = computeSyncedMoves(placements[1], 64, 'C', placements, [1, 2], decks4);
  assert.equal(res.deltaBeats, 16);
  assert.equal(res.deltaRow, 1);
  assert.deepEqual(res.moves, [
    { placementId: 1, newDeck: 'B', newStartBeat: 32 },
    { placementId: 2, newDeck: 'C', newStartBeat: 64 },
  ]);

  // Dragging left past beat 0 clamps the earliest selected song at 0b so relative spacing holds.
  const clampedLeft = computeSyncedMoves(placements[1], 10, 'B', placements, [1, 2], decks4);
  assert.equal(clampedLeft.deltaBeats, -16);
  assert.deepEqual(clampedLeft.moves, [
    { placementId: 1, newDeck: 'A', newStartBeat: 0 },
    { placementId: 2, newDeck: 'B', newStartBeat: 32 },
  ]);

  // Trying to drag group up when song 1 is already on the top deck clamps deltaRow to 0.
  const clampedTop = computeSyncedMoves(placements[1], 48, 'A', placements, [1, 2], decks4);
  assert.equal(clampedTop.deltaRow, 0);
  assert.deepEqual(clampedTop.moves, [
    { placementId: 1, newDeck: 'A', newStartBeat: 16 },
    { placementId: 2, newDeck: 'B', newStartBeat: 48 },
  ]);

  // Ripple mode drags every song starting strictly after anchor horizontally on its own deck.
  const sameBeatSibling = mkP(4, 'C', 48);
  const rippleSet = [...placements, sameBeatSibling];
  const rippled = computeSyncedMoves(placements[1], 64, 'C', rippleSet, [2], decks4, {
    rippleFollowing: true,
  });
  assert.deepEqual(rippled.moves, [
    { placementId: 2, newDeck: 'C', newStartBeat: 64 },
    { placementId: 3, newDeck: 'A', newStartBeat: 112 },
  ]);

  // A selection box takes only the songs wholly inside its beat range, on the decks it reaches
  // (10px per beat, 100px lanes, 4px clip padding). Songs: 1 = A 16..48, 2 = B 48..80, 3 = A 96..128.
  const toX = (b: number) => b * 10;
  const inBox = (x0: number, y0: number, x1: number, y1: number) =>
    selectPlacementsInBox(placements, decks4, { x0, y0, x1, y1 }, toX, 100, 4);
  assert.deepEqual(inBox(150, 50, 820, 150), [1, 2]);
  assert.deepEqual(inBox(820, 150, 150, 50), [1, 2]); // dragged up and to the left
  assert.deepEqual(inBox(150, 50, 700, 150), [1]); // song 2 sticks out past the box
  assert.deepEqual(inBox(150, 1, 1300, 3), []); // only the padding above deck A's clips
  assert.deepEqual(inBox(150, 1, 1300, 30), [1, 3]);
});

test('findNearestKeyframeHit selects the closest point even when points sit within 12px', () => {
  const song = {
    id: 1,
    track_id: 'track_a',
    deck: 'A',
    set_start_beat: 16,
    track_cue_in_beat: 0,
    duration_beats: 48,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  };
  const eqLowSpec = MANIP_SPECS.find((s) => s.kind === 'eq.low')!;
  const track = {
    target: { DeckEq: { deck: 'A', band: 'Low' as const } },
    default_value: 1,
    keyframes: [
      {
        time: { beat: 20, seconds: 10, sample: 480000 },
        value: 1,
        curve: 'Linear' as const,
        origin: { node_id: 1, byte_start: 0, byte_end: 1, template_call_id: null, stmt_id: 1, song: 1 },
      },
      {
        time: { beat: 24, seconds: 12, sample: 576000 },
        value: 0,
        curve: 'Linear' as const,
        origin: { node_id: 2, byte_start: 0, byte_end: 1, template_call_id: null, stmt_id: 2, song: 1 },
      },
    ],
  };

  // At 2 px/beat, points at beat 20 (x=40) and beat 24 (x=48) are only 8px apart (< 12px hit radius).
  const pxPerBeat = 2;
  const beatToX = (b: number) => b * pxPerBeat;
  const valToY = (y0: number, h: number, norm: number) => y0 + (1 - norm) * h;

  // Clicking near the final point (x=50, bottom of lane where norm=0) must pick k1 (index 1), not k0.
  const hit = findNearestKeyframeHit(
    [track],
    [eqLowSpec],
    'A',
    beatToX(24) + 2,
    valToY(0, 100, eqLowSpec.toNorm(0)),
    0,
    100,
    beatToX,
    valToY,
  );
  assert.ok(hit);
  if (!hit) throw new Error('expected keyframe hit');
  assert.equal(hit.kfIndex, 1);

  const bounds = keyframeDragBounds(
    song,
    hit.kfIndex > 0 ? track.keyframes[hit.kfIndex - 1].time.beat : undefined,
    hit.kfIndex + 1 < track.keyframes.length
      ? track.keyframes[hit.kfIndex + 1].time.beat
      : undefined,
    160,
  );
  assert.deepEqual(bounds, { minBeat: 20.05, maxBeat: 64 });

  // Clicking on the same y level at x=47 (1px from k1, 7px from k0) also picks k1.
  const sameRowTrack = {
    ...track,
    keyframes: [
      { ...track.keyframes[0], value: 0.5 },
      { ...track.keyframes[1], value: 0.5 },
    ],
  };
  const closeHit = findNearestKeyframeHit(
    [sameRowTrack],
    [eqLowSpec],
    'A',
    beatToX(23.5),
    valToY(0, 100, eqLowSpec.toNorm(0.5)),
    0,
    100,
    beatToX,
    valToY,
  );
  assert.ok(closeHit);
  if (!closeHit) throw new Error('expected close keyframe hit');
  assert.equal(closeHit.kfIndex, 1);

  // Farther than maxDist (12px) returns null.
  const miss = findNearestKeyframeHit(
    [sameRowTrack],
    [eqLowSpec],
    'A',
    beatToX(24) + 15,
    valToY(0, 100, eqLowSpec.toNorm(0.5)),
    0,
    100,
    beatToX,
    valToY,
  );
  assert.equal(miss, null);
});

test('trackLabel formats aesthetic <song_name> - <artist_name> - <bpm> - <key> labels and stem names', () => {
  assert.deepEqual(parseTrackPath('/music/Tinashe - Melatonin.flac'), {
    title: 'Melatonin',
    artist: 'Tinashe',
    stemLabel: null,
  });
  assert.deepEqual(parseTrackPath('/cache/stems/abc123/vocals.flac'), {
    title: null,
    artist: null,
    stemLabel: 'Vocals',
  });

  const label = formatDeckClipLabel({
    trackId: 'tinashe___melatonin__explicit__4',
    asset: {
      id: 'tinashe___melatonin__explicit__4',
      path: '/music/Tinashe - Melatonin.flac',
      title: 'Melatonin',
      artist: 'Tinashe',
      duration_samples: 44100 * 180,
      sample_rate: 44100,
      integrated_lufs: -9.5,
      beatgrid: {
        bpm: 124.0,
        first_downbeat_sec: 0.1,
        time_signature: [4, 4],
        key: '8A',
        custom_beats_sec: null,
      },
    },
    mixBpm: 140.0,
  });

  assert.equal(label.displayName, 'Melatonin - Tinashe');
  assert.equal(label.bpmLabel, '124.0 → 140.0 BPM (+12.9%)');
  assert.equal(label.keyLabel, '8A');
  assert.equal(label.fullText, 'Melatonin - Tinashe - 124.0 → 140.0 BPM (+12.9%) - 8A');

  const stemClip = formatDeckClipLabel({
    trackId: 'tinashe___melatonin_vocals',
    asset: {
      id: 'tinashe___melatonin_vocals',
      path: '/cache/stems/abc123/vocals.flac',
      title: 'vocals',
      artist: null,
      duration_samples: 44100 * 180,
      sample_rate: 44100,
      integrated_lufs: -12.0,
      beatgrid: {
        bpm: 124.0,
        first_downbeat_sec: 0.1,
        time_signature: [4, 4],
        key: '8A',
        custom_beats_sec: null,
      },
    },
    mixBpm: 124.0,
    libraryTracks: [
      {
        path: '/music/Tinashe - Melatonin.flac',
        title: 'Melatonin',
        artist: 'Tinashe',
        duration_sec: 180,
        bpm: 124.0,
        first_downbeat_sec: 0.1,
        key: '8A',
        integrated_lufs: -9.5,
        status: 'Ready',
        error: null,
        added_at_ms: 1,
        stem_status: 'Ready',
        stem_files: {
          vocals: '/cache/stems/abc123/vocals.flac',
        },
      },
    ],
  });

  assert.equal(stemClip.displayName, 'Melatonin (Vocals) - Tinashe');
  assert.equal(stemClip.fullText, 'Melatonin (Vocals) - Tinashe - 124.0 BPM - 8A');
  assert.equal(
    formatTrackDisplayName({
      trackId: 'solo_track',
      asset: {
        id: 'solo_track',
        path: '/music/Untitled Jam.flac',
        duration_samples: 0,
        sample_rate: 44100,
        integrated_lufs: -14,
        beatgrid: { bpm: 128, first_downbeat_sec: 0, time_signature: [4, 4], key: null, custom_beats_sec: null },
      },
    }),
    'Untitled Jam',
  );
  assert.equal(
    resolveTrackNameParts({ trackId: 'my_custom_clip_2' }).songName,
    'my custom clip 2',
  );
});

test('clipSplitSeam identifies continuous split pairs and ignores looped or mismatched clips', () => {
  const base = {
    track_id: 'song_a',
    deck: 'A',
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: { stmt_id: 1, node_id: 1, byte_start: 0, byte_end: 10, song: null, template_call_id: null },
  };
  const left = { ...base, id: 1, set_start_beat: 0, track_cue_in_beat: 0, duration_beats: 32 };
  const right = {
    ...base,
    id: 2,
    set_start_beat: 32,
    track_cue_in_beat: 32,
    duration_beats: 64,
    origin: { stmt_id: 2, node_id: 2, byte_start: 20, byte_end: 30, song: null, template_call_id: null },
  };
  const loopRepeat = {
    ...right,
    id: 3,
    set_start_beat: 96,
    track_cue_in_beat: 32,
    duration_beats: 64,
  };
  const shiftedBpm = { ...right, id: 4, target_bpm: 132 };

  assert.equal(isCombinableSplitPair(left, right), true);
  assert.equal(isCombinableSplitPair(right, loopRepeat), false);
  assert.equal(isCombinableSplitPair(left, shiftedBpm), false);

  const seams = collectCombinableSplitSeams([left, right, loopRepeat], 'A');
  assert.equal(seams.length, 1);
  assert.equal(seams[0].seamBeat, 32);

  const hit = findHitSplitSeam([left, right, loopRepeat], 'A', 324, (b) => b * 10, 8);
  assert.ok(hit);
  if (!hit) throw new Error('expected split seam hit');
  assert.equal(hit.left.id, 1);
  assert.equal(hit.right.id, 2);
  assert.equal(findHitSplitSeam([left, right], 'A', 340, (b) => b * 10, 8), null);
});

test('riser settings show the style picker and only the settings each style uses', () => {
  assert.deepEqual([-12, -2, 0, 2, 3, 12].map(noteName), ['A2', 'G3', 'A3', 'B3', 'C4', 'A4']);
  const controls = EFFECT_CONTROLS['riser.mix'] ?? [];
  assert.equal(controls[0].key, 'riser_style');
  assert.ok(controls[0].choices);
  assert.equal(controls[0].presets?.length, RISER_STYLES.length);
  const shown = (style: number) =>
    controls
      .filter((c) => !c.visible || c.visible({ riser_style: style } as never))
      .map((c) => c.key);
  assert.deepEqual(shown(0), ['riser_style', 'riser_res']);
  assert.deepEqual(shown(2), ['riser_style', 'riser_pitch', 'riser_range', 'riser_res']);
  assert.deepEqual(shown(4), ['riser_style', 'riser_pitch']);
});

import { liveZones, lockBeats, moveTarget, runAround } from '../src/lib/setlistMoves.ts';

test('a run follows saved transitions on both sides of a joint', () => {
  const joints = ['saved', 'auto', 'saved', 'saved', 'fallback'].map((kind) => ({ kind }));
  // songs 0..5; joint 2 (songs 2→3) is chained to 3 (3→4) but not to 1 (auto)
  assert.deepEqual(runAround(joints, 2), [2, 4]);
  assert.deepEqual(runAround(joints, 0), [0, 1]);
  assert.deepEqual(runAround(joints, 4), [2, 5], 'the songs around a joint bring their saved neighbours');
});

test('moving songs into a gap names the song they go before', () => {
  const uids = [10, 11, 12, 13, 14];
  assert.equal(moveTarget(uids, 1, 2, 5), null, 'to the end');
  assert.equal(moveTarget(uids, 1, 2, 0), 10, 'to the start');
  assert.equal(moveTarget(uids, 3, 4, 1), 11);
  assert.equal(moveTarget(uids, 1, 2, 1), undefined, 'onto itself: no move');
  assert.equal(moveTarget(uids, 1, 2, 3), undefined, 'just after itself: no move');
});

test('a playing set is split into played, playing, armed and future', () => {
  // a 0–208, b 192–400, c 384–600; transitions at 192 and 384, 16 beats each.
  const songs = [
    { start_beat: 0, duration_beats: 208 },
    { start_beat: 192, duration_beats: 208 },
    { start_beat: 384, duration_beats: 216 },
  ];
  const joints = [
    { at_beat: 192, transition: { length: 16 } },
    { at_beat: 384, transition: { length: 16 } },
  ];
  assert.equal(lockBeats(120), 16);
  assert.equal(lockBeats(150), 20);
  let z = liveZones(songs, joints, 100, 120);
  assert.deepEqual(z.songs, ['playing', 'future', 'future']);
  assert.deepEqual(z.joints, ['future', 'future']);
  assert.equal(z.current, 0);
  z = liveZones(songs, joints, 180, 120);
  assert.deepEqual(z.songs, ['playing', 'armed', 'future'], 'the next song is armed inside the lock margin');
  assert.deepEqual(z.joints, ['armed', 'future']);
  z = liveZones(songs, joints, 200, 120);
  assert.deepEqual(z.songs, ['playing', 'playing', 'future']);
  assert.deepEqual(z.joints, ['playing', 'future']);
  assert.equal(z.current, 1, 'during a transition the incoming song is current');
  z = liveZones(songs, joints, 300, 120);
  assert.deepEqual(z.songs, ['played', 'playing', 'future']);
  assert.deepEqual(z.joints, ['played', 'future']);
  const customRules = { lock_min_beats: 32, lock_min_sec: 12, started_guard_beats: 4 };
  assert.equal(lockBeats(120, customRules), 32);
  assert.equal(liveZones(songs, joints, 189, 120, customRules).songs[1], 'playing');
});

import { autoMutedStems, isolationStatusNote, stemIsolationSteps } from '../src/lib/stemIsolation.ts';

/** A one-song mix (placement 7 on deck A, beats 0–256) with stem keyframes. */
function stemMix(keys: Record<string, [beat: number, value: number, stmt: number][]>) {
  let node = 0;
  return {
    placements: [{ id: 7, deck: 'A', set_start_beat: 0, duration_beats: 256 }],
    automations: Object.entries(keys).map(([stem, kfs]) => ({
      target: { DeckStem: { deck: 'A', stem } },
      default_value: 1,
      keyframes: kfs.map(([beat, value, stmt]) => ({
        time: { beat, sample: 0 },
        value,
        curve: 'Linear',
        origin: { node_id: node++, byte_start: 0, byte_end: 0, template_call_id: null, stmt_id: stmt, song: 7 },
      })),
    })),
  } as never;
}

test('one stem with an effect mutes the others over its span', () => {
  const none = stemMix({});
  const point = stemMix({ vocals: [[32, 0.5, 1]] });
  const vocals = stemMix({ vocals: [[32, 0, 1], [64, 1, 1]] });
  assert.deepEqual(stemIsolationSteps(none, point), [], 'a single point has no span yet');
  assert.deepEqual(stemIsolationSteps(point, vocals), [
    { placementId: 7, deck: 'A', deleteIds: [], mute: { stems: ['drums', 'bass', 'other'], from: 32, to: 64 } },
  ]);
  // Done again with nothing changed: nothing to do.
  const isolated = stemMix({
    vocals: [[32, 0, 1], [64, 1, 1]],
    drums: [[32, 0, 2], [64, 0, 3]],
    bass: [[32, 0, 4], [64, 0, 5]],
    other: [[32, 0, 6], [64, 0, 7]],
  });
  assert.deepEqual(autoMutedStems(isolated, 7), ['drums', 'bass', 'other']);
  assert.deepEqual(stemIsolationSteps(vocals, isolated), []);
  // A stem the user already set is left alone.
  const drumsSet = stemMix({ drums: [[0, 0.3, 9], [256, 0.3, 9]] });
  const withVocals = stemMix({ drums: [[0, 0.3, 9], [256, 0.3, 9]], vocals: [[32, 0, 1], [64, 1, 1]] });
  assert.deepEqual(stemIsolationSteps(drumsSet, withVocals), [], 'two stems shaped: no mutes');
  const drumsMuted = stemMix({ drums: [[0, 0, 9], [256, 0, 9]] });
  const muteAndVocals = stemMix({ drums: [[0, 0, 9], [256, 0, 9]], vocals: [[32, 0, 1], [64, 1, 1]] });
  assert.deepEqual(stemIsolationSteps(drumsMuted, muteAndVocals)[0].mute?.stems, ['bass', 'other']);
});

test('the automatic mutes follow the effect and go when a second stem gets one', () => {
  const isolated = stemMix({
    vocals: [[32, 0, 1], [64, 1, 1]],
    drums: [[32, 0, 2], [64, 0, 3]],
    bass: [[32, 0, 4], [64, 0, 5]],
    other: [[32, 0, 6], [64, 0, 7]],
  });
  // The vocals effect grows to beat 96: the mutes are rewritten over the new span.
  const longer = stemMix({
    vocals: [[32, 0, 1], [64, 1, 1], [96, 1, 1]],
    drums: [[32, 0, 2], [64, 0, 3]],
    bass: [[32, 0, 4], [64, 0, 5]],
    other: [[32, 0, 6], [64, 0, 7]],
  });
  assert.deepEqual(stemIsolationSteps(isolated, longer), [
    { placementId: 7, deck: 'A', deleteIds: [2, 3, 4, 5, 6, 7], mute: { stems: ['drums', 'bass', 'other'], from: 32, to: 96 } },
  ]);
  // Drums get an effect of their own: the remaining automatic mutes are lifted.
  const twoStems = stemMix({
    vocals: [[32, 0, 1], [64, 1, 1]],
    drums: [[32, 0, 2], [48, 1, 2], [64, 0, 3]],
    bass: [[32, 0, 4], [64, 0, 5]],
    other: [[32, 0, 6], [64, 0, 7]],
  });
  assert.deepEqual(stemIsolationSteps(isolated, twoStems), [
    { placementId: 7, deck: 'A', deleteIds: [4, 5, 6, 7], mute: null },
  ]);
  // The vocals effect is deleted: its mutes go with it.
  const gone = stemMix({
    drums: [[32, 0, 2], [64, 0, 3]],
    bass: [[32, 0, 4], [64, 0, 5]],
    other: [[32, 0, 6], [64, 0, 7]],
  });
  assert.deepEqual(stemIsolationSteps(isolated, gone)[0].deleteIds, [2, 3, 4, 5, 6, 7]);
  // A mute the user made by hand over the whole song is not automatic and stays.
  const handMuted = stemMix({ vocals: [[32, 0, 1], [64, 1, 1]], drums: [[0, 0, 2], [256, 0, 3]] });
  assert.deepEqual(autoMutedStems(handMuted, 7), []);
  assert.equal(isolationStatusNote(stemMix({}), isolated), 'One stem has an effect: the other stems are muted under it');
  assert.equal(isolationStatusNote(isolated, stemMix({})), 'Stem mutes lifted: with effects on two stems, set each stem yourself');
});

test('library folders show their subfolders\' songs, crates keep their order', () => {
  const song = (hash: string, title: string) =>
    ({ path: `/m/${title}.flac`, title, content_hash: hash }) as unknown as import('../src/ipc/types.ts').LibraryEntry;
  const tracks = [song('a', 'Alpha'), song('b', 'Bravo'), song('c', 'Charlie'), song('d', 'Delta')];
  const lib = {
    tracks,
    folders: [
      { id: 'house', name: 'House', parent: null },
      { id: 'deep', name: 'Deep', parent: 'house' },
      { id: 'acid', name: 'acid', parent: null },
    ],
    crates: [{ id: 'peak', name: 'Peak', songs: ['c', 'a', 'gone'] }],
    song_folders: { a: 'house', b: 'deep', c: 'acid' },
  } as unknown as import('../src/ipc/types.ts').LibrarySnapshot;
  const titles = (sel: Parameters<typeof tracksInSelection>[1]) => tracksInSelection(lib, sel, tracks).map((t) => t.title);

  assert.deepEqual(titles({ kind: 'all' }), ['Alpha', 'Bravo', 'Charlie', 'Delta']);
  assert.deepEqual(titles({ kind: 'unfiled' }), ['Delta']);
  assert.deepEqual(titles({ kind: 'folder', id: 'house' }), ['Alpha', 'Bravo']);
  assert.deepEqual(titles({ kind: 'folder', id: 'deep' }), ['Bravo']);
  assert.deepEqual(titles({ kind: 'crate', id: 'peak' }), ['Charlie', 'Alpha'], 'crate order; a missing song is skipped');

  assert.deepEqual(childFolders(lib.folders, null).map((f) => f.name), ['acid', 'House']);
  assert.deepEqual([...folderAndDescendants(lib.folders, 'house')].sort(), ['deep', 'house']);
  assert.equal(folderPath(lib.folders, 'deep'), 'House / Deep');
  assert.deepEqual(Object.fromEntries(folderCounts(lib)), { house: 2, deep: 1, acid: 1 });
  assert.equal(selectionExists(lib, { kind: 'crate', id: 'gone' }), false);
  assert.equal(freeName('New folder', ['new folder', 'New folder 2']), 'New folder 3');
});

test('parseNumberField rejects blank or invalid inputs and dialog filters cover upper/lower extensions', () => {
  assert.equal(parseNumberField(''), null);
  assert.equal(parseNumberField('   \t '), null);
  assert.equal(parseNumberField('abc'), null);
  assert.equal(parseNumberField('NaN'), null);
  assert.equal(parseNumberField('Infinity'), null);
  assert.equal(parseNumberField('128.5'), 128.5);
  assert.equal(parseNumberField(' 0 '), 0);
  assert.equal(parseNumberField('-4'), -4);

  assert.ok(FLAC_FILTER.extensions.includes('flac') && FLAC_FILTER.extensions.includes('FLAC'));
  assert.ok(FLAC_FILTER.extensions.includes('mp3') && FLAC_FILTER.extensions.includes('MP3'));
  assert.ok(FLAC_FILTER.extensions.includes('wav') && FLAC_FILTER.extensions.includes('WAV'));
  assert.deepEqual(SETLIST_FILTER.extensions, ['set', 'SET']);
  assert.deepEqual(MIX_FILTER.extensions, ['mix', 'MIX']);

  assert.equal(clock(65), '1:05');
  assert.equal(clock(3661), '1:01:01');
  assert.equal(bpmLabel(null), '—');
  assert.equal(bpmLabel(124), '124');
  assert.equal(bpmLabel(124.5), '124.5');
  assert.equal(barsLabel(0), 'cut');
  assert.equal(barsLabel(-16), '4 bars gap');
  assert.equal(fmtBars(4), '1 bar');
  assert.equal(formatDuration(null), '--:--');
  assert.equal(formatDuration(90), '1:30');
});

test('timeline geometry transforms coordinates, measures curve distance, and evaluates BPM', () => {
  assert.equal(beatToX(12, 4, 20), 160);
  assert.equal(xToBeat(160, 4, 20), 12);
  assert.equal(songZeroBeat({ set_start_beat: 16, track_cue_in_beat: 4 }), 12);
  assert.equal(fmtBeats(0), '0b');
  assert.equal(fmtBeats(150.5), '150.5b');
  assert.equal(fmtBeats(-1.5), '-1.5b');

  const yTop = valToY(10, 100, 1);
  const yBot = valToY(10, 100, 0);
  assert.equal(yToNorm(10, 100, yTop), 1);
  assert.equal(yToNorm(10, 100, yBot), 0);

  const spec = { toNorm: (v: number) => v };
  const k0 = { time: { beat: 0, sec: 0, sample: 0 }, value: 0, curve: 'Linear' as const, origin: null };
  const k1 = { time: { beat: 10, sec: 5, sample: 240_000 }, value: 1, curve: 'Linear' as const, origin: null };
  assert.ok(distToCurve(50, (yTop + yBot) / 2, spec, 10, 100, k0, k1, 0, 10) < 1e-6);

  assert.equal(
    evalMixBpmAtBeat(
      {
        initial_bpm: 120,
        tempo_mode: 'AutoCrossfade',
        placements: [],
        tempo_map: {
          segments: [
            { start_beat: 0, end_beat: 8, start_bpm: 120, end_bpm: 128, curve: 'SCurve' },
            { start_beat: 8, end_beat: null, start_bpm: 128, end_bpm: 128, curve: 'Linear' },
          ],
        },
        automations: [],
      } as unknown as import('../src/ipc/types.ts').CompiledMix,
      4,
    ),
    124,
  );
  assert.equal(
    evalMixBpmAtBeat(
      {
        initial_bpm: 120,
        tempo_mode: 'AutoCrossfade',
        placements: [],
        automations: [
          {
            target: 'MasterTempoBpm',
            keyframes: [
              { time: { beat: 0, sec: 0, sample: 0 }, value: 120, curve: 'Linear', origin: null },
              { time: { beat: 8, sec: 4, sample: 192_000 }, value: 128, curve: 'Linear', origin: null },
            ],
          },
        ],
      } as unknown as import('../src/ipc/types.ts').CompiledMix,
      4,
    ),
    124,
  );
});

test('timeline gesture state transitions compute ruler intents, trim bounds, and hit tests cleanly', () => {
  assert.equal(rulerGridStep(2), 0.25);
  assert.equal(rulerGridStep(24), 1);
  assert.equal(rulerGridStep(128), 16);

  // Cycle range hit testing & ruler state transitions
  assert.equal(hitCycleRange(100, 4, true, 10, 20, 0, 10), 'in');
  assert.equal(hitCycleRange(200, 4, true, 10, 20, 0, 10), 'out');
  assert.equal(hitCycleRange(150, 4, true, 10, 20, 0, 10), 'body');
  assert.equal(hitCycleRange(150, 20, true, 10, 20, 0, 10), null);

  const pressStart = { mode: 'press' as const, anchorBeat: 8, x0: 80 };
  const pressMoved = stepRulerDrag(pressStart, {
    x: 120,
    rawBeat: 12,
    snappedBeat: 12,
    step: 1,
    totalBeats: 128,
    inBeat: null,
    outBeat: null,
    snapShift: (b) => b,
  });
  assert.deepEqual(pressMoved.nextDrag, { mode: 'inout', anchorBeat: 8 });
  assert.deepEqual(pressMoved.intent, { kind: 'setInOut', inBeat: 8, outBeat: 12 });
  assert.deepEqual(finishRulerDrag(pressStart, 8, false, false), { kind: 'seek', beat: 8 });
  assert.deepEqual(finishRulerDrag(pressMoved.nextDrag, 12, true, false), { kind: 'setLoopTrue' });

  // A short drag never snaps to an empty range: it is one snap step long, toward the pointer.
  const ruler = (x: number, rawBeat: number, snappedBeat: number) => ({
    x,
    rawBeat,
    snappedBeat,
    step: 4,
    totalBeats: 128,
    inBeat: null,
    outBeat: null,
    snapShift: (b: number) => b,
  });
  assert.deepEqual(stepRulerDrag(pressStart, ruler(90, 9, 8)).intent, { kind: 'setInOut', inBeat: 8, outBeat: 12 });
  assert.deepEqual(stepRulerDrag(pressStart, ruler(70, 7, 8)).intent, { kind: 'setInOut', inBeat: 4, outBeat: 8 });
  assert.deepEqual(stepRulerDrag({ mode: 'inout', anchorBeat: 2 }, ruler(10, 1, 0)).intent, {
    kind: 'setInOut',
    inBeat: 0,
    outBeat: 4,
  });

  // A click on an edge of the range acts as a click beside it; a drag resizes.
  const edge = { mode: 'cycle-edge' as const, edge: 'in' as const, x0: 100, moved: false, click: { kind: 'toggleLoop' as const } };
  const edgeRuler = { ...ruler(101, 10, 10), step: 1, inBeat: 10, outBeat: 20 };
  const still = stepRulerDrag(edge, edgeRuler);
  assert.deepEqual(still.intent, { kind: 'none' });
  assert.deepEqual(finishRulerDrag(still.nextDrag, 0, true, false), { kind: 'toggleLoop' });
  const dragged = stepRulerDrag(edge, { ...edgeRuler, x: 80, rawBeat: 8, snappedBeat: 8 });
  assert.deepEqual(dragged.intent, { kind: 'setInOut', inBeat: 8, outBeat: 20 });
  assert.deepEqual(finishRulerDrag(dragged.nextDrag, 0, true, true), { kind: 'refreshLoop' });

  const placement = {
    id: 1,
    track_id: 'song',
    deck: 'A',
    set_start_beat: 16,
    track_cue_in_beat: 4,
    duration_beats: 32,
    target_bpm: null,
    pitch_mode: 'KeyLock' as const,
    sync_mode: 'Beatmatched' as const,
    gain_trim_db: 0,
    origin: null,
  };
  assert.equal(placementHitAt(200, 50, [placement], ['A', 'B'], 100, 0, 10)?.id, 1);
  assert.equal(placementHitAt(200, 2, [placement], ['A', 'B'], 100, 0, 10), null);

  const trimmedRight = stepTrimDrag(
    {
      placement,
      side: 'right',
      startBeat: 16,
      cueInBeat: 4,
      durationBeats: 32,
      minFullBeat: 12,
      maxFullBeat: 60,
      startX: 480,
      hasDragged: false,
      combineSeam: null,
    },
    520,
    52,
    64,
    0,
  );
  assert.equal(trimmedRight?.durationBeats, 36);

  const looped = stepLoopRegionDrag(
    { placement, anchorBeat: 24, startBeat: 24, endBeat: 24 },
    10,
  );
  assert.deepEqual({ startBeat: looped.startBeat, endBeat: looped.endBeat }, { startBeat: 16, endBeat: 24 });
});

test('visibleKeyframeRange culls off-screen keyframes while keeping connecting neighbors', () => {
  const kfs = [0, 10, 25, 32, 40, 64, 96, 128].map((beat) => ({
    time: { beat, seconds: beat * 0.5, sample: Math.round(beat * 24000) },
    value: 1,
    curve: 'Linear' as const,
    connected_to_next: true,
    origin: null,
  }));
  assert.deepEqual(visibleKeyframeRange([], 0, 100), { start: 0, end: 0 });
  assert.deepEqual(visibleKeyframeRange(kfs, 30, 50), { start: 2, end: 6 });
  assert.deepEqual(visibleKeyframeRange(kfs, 0, 10), { start: 0, end: 3 });
  assert.deepEqual(visibleKeyframeRange(kfs, 90, 200), { start: 5, end: 8 });
});

test('buildLibraryPathIndex resolves main and stem paths in O(1)', () => {
  const entries = [
    {
      path: '/music/Artist - Track.flac',
      title: 'Track',
      artist: 'Artist',
      bpm: 126,
      key: '8A',
      duration_sec: 180,
      first_downbeat_sec: 0,
      integrated_lufs: -12,
      status: 'Ready' as const,
      error: null,
      added_at_ms: 0,
      content_hash: 'abc',
      stem_status: 'Ready' as const,
      stem_error: null,
      stem_files: { vocals: '/cache/stems/abc/vocals.flac' },
      stem_progress: null,
      stem_stage: null,
      stem_provider: null,
    },
  ];
  const index = buildLibraryPathIndex(entries);
  const mainLabel = formatDeckClipLabel({
    trackId: 't1',
    asset: { path: '/music/Artist - Track.flac' } as never,
    libraryIndex: index,
  });
  assert.equal(mainLabel.displayName, 'Track - Artist');
  assert.equal(mainLabel.keyLabel, '8A');

  const stemLabel = formatDeckClipLabel({
    trackId: 't1_vocals',
    asset: { path: '/cache/stems/abc/vocals.flac' } as never,
    libraryIndex: index,
  });
  assert.equal(stemLabel.displayName, 'Track (Vocals) - Artist');
});

test('keyshift snaps to the chosen step, formats as semitones, and finds songs to make jump', async () => {
  const { formatSemitones, snapSemitones, songKeyshiftMotion, songsToJump } = await import('../src/lib/keyshift.ts');
  assert.equal(snapSemitones(2.3, 1), 2);
  assert.equal(snapSemitones(2.3, 0.5), 2.5);
  assert.equal(snapSemitones(2.337, 0), 2.34);
  assert.equal(snapSemitones(-0.2, 1), 0);
  assert.equal(snapSemitones(40, 1), 12);
  assert.equal(formatSemitones(2), '+2 st');
  assert.equal(formatSemitones(-1.5), '-1.5 st');
  assert.equal(formatSemitones(0), '0 st');

  const kf = (beat: number, value: number, song: number, curve: unknown = 'Linear') => ({
    time: { beat, sample: beat * 1000 },
    value,
    curve,
    origin: { node_id: 0, byte_start: 0, byte_end: 0, template_call_id: null, stmt_id: 0, song },
  });
  const mix = (keyframes: unknown[]) =>
    ({
      automations: [
        { target: { DeckInsertFx: { deck: 'A', fx_id: 'pitch', param: 'shift' } }, default_value: 0, keyframes },
        { target: { DeckFader: { deck: 'A' } }, default_value: 1, keyframes: [kf(0, 1, 1), kf(4, 0, 1)] },
      ],
    }) as never;
  const jumping = mix([kf(0, 2, 1, 'Step'), kf(8, 0, 1)]);
  assert.equal(songKeyshiftMotion(jumping, 1), 'jump');
  assert.equal(songKeyshiftMotion(jumping, 2), null);
  // A point added to song 1 glides into it: song 1 must be made to jump; song 2 is untouched.
  const drawn = mix([kf(0, 2, 1, 'Step'), kf(8, 0, 1), kf(12, 3, 1), kf(40, 1, 2), kf(48, 0, 2)]);
  assert.equal(songKeyshiftMotion(drawn, 1), 'glide');
  const before = mix([kf(0, 2, 1, 'Step'), kf(8, 0, 1), kf(40, 1, 2), kf(48, 0, 2)]);
  assert.deepEqual(songsToJump(before, drawn), [1]);
  assert.deepEqual(songsToJump(drawn, drawn), []);
});
