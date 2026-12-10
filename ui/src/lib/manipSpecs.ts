import type { ManipulationKind } from '../stores/project.svelte';
import type { FxDefaults, FxSettingSchema, ParamTarget } from '../ipc/types';
import { BEATS_PER_BAR } from './format.ts';
import { formatSemitones, snapSemitones } from './keyshift.ts';

export type ManipCategory = 'Core' | 'Stems' | '3-Band EQ' | 'Filter' | 'FX & Sends';

export interface ManipSpec {
  kind: Exclude<ManipulationKind, 'all'>;
  category: ManipCategory;
  label: string;
  shortLabel: string;
  color: string;
  pointColor: string;
  defaultPhysical: number;
  defaultLabel: string;
  rangeLabel: string;
  matches: (target: ParamTarget, deckId: string) => boolean;
  toNorm: (val: number) => number;
  fromNorm: (norm: number) => number;
  formatDsl: (val: number) => string;
  formatDisplay: (val: number) => string;
}

export const MANIP_CATEGORIES: ManipCategory[] = ['Core', 'Stems', '3-Band EQ', 'Filter', 'FX & Sends'];

export interface FxControl {
  /** Key written into the `.mix` `set { }` block. */
  key: string;
  /** Field read back from `CompiledMix.fx_defaults`. */
  field: keyof FxDefaults;
  label: string;
  min: number;
  max: number;
  step: number;
  format: (v: number) => string;
  presets?: { label: string; value: number }[];
  /** A pick from `presets` (shown as buttons only), not a value on a slider. */
  choices?: boolean;
  /** Shown only when this holds for the mix's current settings. */
  visible?: (fx: FxDefaults) => boolean;
  /** Intentional UI slider lower bound narrower than Rust's compiler range. */
  uiMin?: number;
  /** Intentional UI slider upper bound narrower than Rust's compiler range. */
  uiMax?: number;
}

/** The riser's sounds, numbered as the script writes them (`riser_style = 1`). */
export const RISER_STYLES = [
  { value: 0, label: 'Noise', name: 'Noise sweep' },
  { value: 1, label: 'Snare', name: 'Snare roll' },
  { value: 2, label: 'Synth', name: 'Synth rise' },
  { value: 3, label: 'Siren', name: 'Siren' },
  { value: 4, label: 'Shepard', name: 'Shepard tone' },
  { value: 5, label: 'Whoosh', name: 'Whoosh' },
];

const NOTE_NAMES = ['A', 'A♯', 'B', 'C', 'C♯', 'D', 'D♯', 'E', 'F', 'F♯', 'G', 'G♯'];

/** The note `semitones` above A3 (`-2` is G3, `3` is C4). */
export function noteName(semitones: number): string {
  const n = Math.round(semitones);
  const octave = 3 + Math.floor((n + 9) / 12);
  return `${NOTE_NAMES[((n % 12) + 12) % 12]}${octave}`;
}

const riserStyleIn = (...styles: number[]) => (fx: FxDefaults) =>
  styles.includes(Math.round(fx.riser_style ?? 0));

const beatLabel = (b: number): string => {
  const known: [number, string][] = [
    [0.0625, '1/16 beat'],
    [0.125, '1/8 beat'],
    [0.25, '1/4 beat'],
    [0.5, '1/2 beat'],
    [0.75, '3/4 beat'],
    [1, '1 beat'],
    [2, '2 beats'],
  ];
  for (const [v, l] of known) if (Math.abs(b - v) < 0.008) return l;
  return `${b.toFixed(3)} beats`;
};

const BEAT_PRESETS = [
  { label: '1/8', value: 0.125 },
  { label: '1/4', value: 0.25 },
  { label: '1/2', value: 0.5 },
  { label: '3/4', value: 0.75 },
  { label: '1b', value: 1 },
  { label: '2b', value: 2 },
];

const pct = (v: number) => `${Math.round(v * 100)}%`;

/** Effect-specific controls shown in the permanent Effect Controls box. */
export const EFFECT_CONTROLS: Partial<Record<ManipSpec['kind'], FxControl[]>> = {
  'send.echo': [
    { key: 'echo_time', field: 'echo_beats', label: 'Delay Time', min: 0.0625, max: 4, step: 0.0625, format: beatLabel, presets: BEAT_PRESETS },
    { key: 'echo_feedback', field: 'echo_feedback', label: 'Feedback', min: 0, max: 0.95, step: 0.01, format: pct },
    { key: 'echo_damping', field: 'echo_damping', label: 'Damping', min: 0, max: 0.95, step: 0.01, format: pct },
  ],
  'echo.time': [
    { key: 'echo_time', field: 'echo_beats', label: 'Delay Time', min: 0.0625, max: 4, step: 0.0625, format: beatLabel, presets: BEAT_PRESETS },
    { key: 'echo_feedback', field: 'echo_feedback', label: 'Feedback', min: 0, max: 0.95, step: 0.01, format: pct },
    { key: 'echo_damping', field: 'echo_damping', label: 'Damping', min: 0, max: 0.95, step: 0.01, format: pct },
  ],
  'send.reverb': [
    { key: 'reverb_size', field: 'reverb_size', label: 'Room Size', min: 0.1, max: 0.96, step: 0.01, format: pct },
    { key: 'reverb_damping', field: 'reverb_damping', label: 'Damping', min: 0, max: 0.95, step: 0.01, format: pct },
  ],
  'gate.mix': [
    { key: 'gate_rate', field: 'gate_rate_beats', label: 'Gate Rate', min: 0.0625, max: 4, step: 0.0625, format: beatLabel, presets: BEAT_PRESETS },
    { key: 'gate_duty', field: 'gate_duty', label: 'Open Time (Duty)', min: 0.1, max: 0.9, step: 0.01, format: pct },
  ],
  'roll.active': [
    { key: 'roll_beats', field: 'roll_beats', label: 'Roll Length', min: 0.0625, max: 4, step: 0.0625, format: beatLabel, presets: BEAT_PRESETS },
  ],
  'crush.mix': [
    { key: 'crush_bits', field: 'crush_bits', label: 'Bit Depth', min: 2, max: 24, step: 1, format: (v) => `${Math.round(v)} bit` },
    { key: 'crush_downsample', field: 'crush_downsample', label: 'Downsample', min: 1, max: 32, step: 1, format: (v) => `÷${Math.round(v)}` },
  ],
  'drive.mix': [
    { key: 'drive_amount', field: 'drive_amount', label: 'Drive Amount', min: 1, max: 10, step: 0.1, format: (v) => `${v.toFixed(1)}×` },
  ],
  'flanger.mix': [
    { key: 'flanger_rate', field: 'flanger_rate_hz', label: 'LFO Rate', min: 0.05, max: 5, step: 0.05, format: (v) => `${v.toFixed(2)} Hz` },
    { key: 'flanger_feedback', field: 'flanger_feedback', label: 'Feedback', min: -0.85, max: 0.85, step: 0.01, format: pct },
  ],
  'phaser.mix': [
    { key: 'phaser_rate', field: 'phaser_rate_hz', label: 'Phaser Rate', min: 0.05, max: 5, step: 0.05, format: (v) => `${v.toFixed(2)} Hz` },
    { key: 'phaser_feedback', field: 'phaser_feedback', label: 'Feedback', min: -0.85, max: 0.85, step: 0.01, format: pct },
  ],
  'chorus.mix': [
    { key: 'chorus_rate', field: 'chorus_rate_hz', label: 'Chorus Rate', min: 0.05, max: 5, step: 0.05, format: (v) => `${v.toFixed(2)} Hz` },
    { key: 'chorus_depth', field: 'chorus_depth_ms', label: 'Depth', min: 0.5, max: 12, step: 0.25, format: (v) => `${v.toFixed(1)} ms` },
  ],
  'duck.mix': [
    { key: 'duck_rate', field: 'duck_rate_beats', label: 'Duck Interval', min: 0.25, max: 4, step: 0.25, format: beatLabel, presets: BEAT_PRESETS.filter((p) => p.value >= 0.25) },
    { key: 'duck_release', field: 'duck_release', label: 'Release Curve', min: 0.15, max: 0.95, step: 0.01, format: pct },
  ],
  'autopan.mix': [
    { key: 'autopan_rate', field: 'autopan_rate_beats', label: 'Sweep Period', min: 0.25, max: 8, step: 0.25, format: beatLabel, presets: BEAT_PRESETS.filter((p) => p.value >= 0.25) },
  ],
  'tremolo.mix': [
    { key: 'tremolo_rate', field: 'tremolo_rate_beats', label: 'Tremolo Rate', min: 0.125, max: 4, step: 0.125, format: beatLabel, presets: BEAT_PRESETS },
  ],
  'send.shimmer': [
    { key: 'shimmer_beats', field: 'shimmer_beats', label: 'Shimmer Time', min: 0.0625, max: 4, step: 0.0625, format: beatLabel, presets: BEAT_PRESETS },
    { key: 'shimmer_feedback', field: 'shimmer_feedback', label: 'Shimmer Feedback', min: 0, max: 0.95, step: 0.01, format: pct },
  ],
  'riser.mix': [
    {
      key: 'riser_style',
      field: 'riser_style',
      label: 'Sound',
      min: 0,
      max: RISER_STYLES.length - 1,
      step: 1,
      format: (v) => RISER_STYLES[Math.round(v)]?.name ?? 'Noise sweep',
      presets: RISER_STYLES.map(({ value, label }) => ({ label, value })),
      choices: true,
    },
    {
      key: 'riser_pitch',
      field: 'riser_pitch',
      label: 'Start Note',
      min: -12,
      max: 12,
      uiMin: -12,
      uiMax: 12,
      step: 1,
      format: noteName,
      visible: riserStyleIn(1, 2, 3, 4),
    },
    {
      key: 'riser_range',
      field: 'riser_range',
      label: 'Rise',
      min: 0,
      max: 36,
      uiMin: 0,
      uiMax: 36,
      step: 1,
      format: (v) =>
        v === 0 ? 'No rise' : v % 12 === 0 ? `${v / 12} octave${v === 12 ? '' : 's'}` : `${Math.round(v)} semitones`,
      presets: [
        { label: '5th', value: 7 },
        { label: '1 oct', value: 12 },
        { label: '2 oct', value: 24 },
        { label: '3 oct', value: 36 },
      ],
      visible: riserStyleIn(1, 2, 3),
    },
    {
      key: 'riser_res',
      field: 'riser_res',
      label: 'Resonance Q',
      min: 0.5,
      max: 8,
      step: 0.1,
      format: (v) => v.toFixed(1),
      visible: riserStyleIn(0, 1, 2, 5),
    },
  ],
  'lpf.mix': [
    { key: 'lpf_res', field: 'lpf_res', label: 'LPF Resonance Q', min: 0.5, max: 8, step: 0.1, format: (v) => `${v.toFixed(1)} Q` },
  ],
  'hpf.mix': [
    { key: 'hpf_res', field: 'hpf_res', label: 'HPF Resonance Q', min: 0.5, max: 8, step: 0.1, format: (v) => `${v.toFixed(1)} Q` },
  ],
};

/** Synchronizes `EFFECT_CONTROLS` bounds and fields from the backend `FX_SETTINGS` schema. */
export function applyFxSettingsSchema(schema: FxSettingSchema[]): void {
  const byKey = new Map(schema.map((s) => [s.key, s]));
  for (const controls of Object.values(EFFECT_CONTROLS)) {
    if (!controls) continue;
    for (const control of controls) {
      const entry = byKey.get(control.key);
      if (!entry) continue;
      control.field = entry.field;
      control.min = control.uiMin !== undefined ? Math.max(entry.min, control.uiMin) : entry.min;
      control.max = control.uiMax !== undefined ? Math.min(entry.max, control.uiMax) : entry.max;
    }
  }
}

export const MANIP_SPECS: ManipSpec[] = [
  {
    kind: 'fader',
    category: 'Core',
    label: 'Fader',
    shortLabel: 'Fader',
    color: '#f59e0b',
    pointColor: '#fbbf24',
    defaultPhysical: 1,
    defaultLabel: '100% (Unity)',
    rangeLabel: '0–100%',
    matches: (t, d) => typeof t === 'object' && 'DeckFader' in t && t.DeckFader.deck === d,
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'pan',
    category: 'Core',
    label: 'Stereo Pan',
    shortLabel: 'Pan',
    color: '#06b6d4',
    pointColor: '#22d3ee',
    defaultPhysical: 0,
    defaultLabel: '0% (Center)',
    rangeLabel: '-100%..+100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'pan',
    toNorm: (v) => Math.min(1, Math.max(0, (v + 1) * 0.5)),
    fromNorm: (n) => Math.min(1, Math.max(-1, n * 2 - 1)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => {
      const pct = Math.round(v * 100);
      return pct === 0 ? 'C' : pct < 0 ? `${Math.abs(pct)}L` : `${pct}R`;
    },
  },
  {
    kind: 'pitch.shift',
    category: 'Core',
    label: 'Pitch Keyshift',
    shortLabel: 'Keyshift',
    color: '#a3e635',
    pointColor: '#bef264',
    defaultPhysical: 0,
    defaultLabel: '0 st (Original)',
    rangeLabel: '-12..+12 st',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'pitch' &&
      t.DeckInsertFx.param === 'shift',
    toNorm: (st) => Math.min(1, Math.max(0, (st + 12) / 24)),
    // Drawn and dragged points land on the snap chosen in the Effect Controls box.
    fromNorm: (n) => snapSemitones(Math.min(1, Math.max(0, n)) * 24 - 12),
    formatDsl: (st) => `${Number(st.toFixed(2)) + 0}`,
    formatDisplay: formatSemitones,
  },
  {
    kind: 'eq.low',
    category: '3-Band EQ',
    label: 'EQ Low',
    shortLabel: 'EQ Low',
    color: '#10b981',
    pointColor: '#34d399',
    defaultPhysical: 1,
    defaultLabel: '100% (Flat)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckEq' in t && t.DeckEq.deck === d && t.DeckEq.band === 'Low',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'eq.mid',
    category: '3-Band EQ',
    label: 'EQ Mid',
    shortLabel: 'EQ Mid',
    color: '#14b8a6',
    pointColor: '#2dd4bf',
    defaultPhysical: 1,
    defaultLabel: '100% (Flat)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckEq' in t && t.DeckEq.deck === d && t.DeckEq.band === 'Mid',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'eq.high',
    category: '3-Band EQ',
    label: 'EQ High',
    shortLabel: 'EQ High',
    color: '#38bdf8',
    pointColor: '#7dd3fc',
    defaultPhysical: 1,
    defaultLabel: '100% (Flat)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckEq' in t && t.DeckEq.deck === d && t.DeckEq.band === 'High',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'lpf.mix',
    category: 'Filter',
    label: 'Low Pass Filter',
    shortLabel: 'Low Pass',
    color: '#22d3ee',
    pointColor: '#67e8f9',
    defaultPhysical: 0,
    defaultLabel: '0% (16 kHz Open)',
    rangeLabel: '0–100% (16k→30 Hz)',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'lpf' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => {
      if (v < 0.005) return '0% (Off)';
      const hz = 16000 * Math.pow(30 / 16000, Math.min(1, Math.max(0, v)));
      const freq = hz >= 1000 ? `${(hz / 1000).toFixed(2)} kHz` : `${Math.round(hz)} Hz`;
      return `${Math.round(v * 100)}% • ${freq}`;
    },
  },
  {
    kind: 'hpf.mix',
    category: 'Filter',
    label: 'High Pass Filter',
    shortLabel: 'High Pass',
    color: '#f472b6',
    pointColor: '#f9a8d4',
    defaultPhysical: 0,
    defaultLabel: '0% (20 Hz Open)',
    rangeLabel: '0–100% (20→14k Hz)',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'hpf' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => {
      if (v < 0.005) return '0% (Off)';
      const hz = 20 * Math.pow(14000 / 20, Math.min(1, Math.max(0, v)));
      const freq = hz >= 1000 ? `${(hz / 1000).toFixed(2)} kHz` : `${Math.round(hz)} Hz`;
      return `${Math.round(v * 100)}% • ${freq}`;
    },
  },
  {
    kind: 'filter.cutoff',
    category: 'Filter',
    label: 'Filter Cutoff',
    shortLabel: 'Cutoff',
    color: '#a855f7',
    pointColor: '#c084fc',
    defaultPhysical: 1000,
    defaultLabel: '1000 Hz',
    rangeLabel: '20–18k Hz',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckFilter' in t &&
      t.DeckFilter.deck === d &&
      t.DeckFilter.param === 'CutoffHz',
    toNorm: (hz) => {
      const clamped = Math.min(18000, Math.max(20, hz));
      return Math.log(clamped / 20) / Math.log(18000 / 20);
    },
    fromNorm: (n) => 20 * Math.pow(18000 / 20, Math.min(1, Math.max(0, n))),
    formatDsl: (hz) => `${Math.round(hz)}Hz`,
    formatDisplay: (hz) => (hz >= 1000 ? `${(hz / 1000).toFixed(2)} kHz` : `${Math.round(hz)} Hz`),
  },
  {
    kind: 'filter.resonance',
    category: 'Filter',
    label: 'Filter Resonance',
    shortLabel: 'Reso Q',
    color: '#8b5cf6',
    pointColor: '#a78bfa',
    defaultPhysical: 0.707,
    defaultLabel: '0.71 Q',
    rangeLabel: '0.5–12.0 Q',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckFilter' in t &&
      t.DeckFilter.deck === d &&
      t.DeckFilter.param === 'ResonanceQ',
    toNorm: (q) => Math.min(1, Math.max(0, (q - 0.5) / 11.5)),
    fromNorm: (n) => 0.5 + Math.min(1, Math.max(0, n)) * 11.5,
    formatDsl: (q) => q.toFixed(2),
    formatDisplay: (q) => `${q.toFixed(2)} Q`,
  },
  {
    kind: 'filter.mix',
    category: 'Filter',
    label: 'Filter Mix',
    shortLabel: 'Flt Mix',
    color: '#6366f1',
    pointColor: '#818cf8',
    defaultPhysical: 1,
    defaultLabel: '100%',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckFilter' in t &&
      t.DeckFilter.deck === d &&
      t.DeckFilter.param === 'Mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'color_filter',
    category: 'Filter',
    label: 'Color Filter (LPF/HPF)',
    shortLabel: 'Color',
    color: '#d946ef',
    pointColor: '#e879f9',
    defaultPhysical: 0,
    defaultLabel: '0% (Bypass)',
    rangeLabel: '-100%..+100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'color_filter',
    toNorm: (v) => Math.min(1, Math.max(0, (v + 1) * 0.5)),
    fromNorm: (n) => Math.min(1, Math.max(-1, n * 2 - 1)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => {
      const pct = Math.round(v * 100);
      return pct === 0 ? '0%' : pct < 0 ? `LPF ${Math.abs(pct)}%` : `HPF ${pct}%`;
    },
  },
  {
    kind: 'gate.mix',
    category: 'FX & Sends',
    label: 'Tempo Gate',
    shortLabel: 'Gate',
    color: '#eab308',
    pointColor: '#facc15',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'gate',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'crush.mix',
    category: 'FX & Sends',
    label: 'Bitcrusher',
    shortLabel: 'Crush',
    color: '#84cc16',
    pointColor: '#a3e635',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'crush',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'drive.mix',
    category: 'FX & Sends',
    label: 'Drive / Saturator',
    shortLabel: 'Drive',
    color: '#f97316',
    pointColor: '#fb923c',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'drive',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'flanger.mix',
    category: 'FX & Sends',
    label: 'Flanger',
    shortLabel: 'Flanger',
    color: '#22c55e',
    pointColor: '#4ade80',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'flanger',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'roll.active',
    category: 'FX & Sends',
    label: 'Beat Roll',
    shortLabel: 'Roll',
    color: '#fb7185',
    pointColor: '#fda4af',
    defaultPhysical: 0,
    defaultLabel: 'Off (0)',
    rangeLabel: 'Off / On',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'roll',
    toNorm: (v) => (v >= 0.5 ? 1 : 0),
    fromNorm: (n) => (n >= 0.5 ? 1 : 0),
    formatDsl: (v) => (v >= 0.5 ? '1' : '0'),
    formatDisplay: (v) => (v >= 0.5 ? 'ON' : 'OFF'),
  },
  {
    kind: 'send.echo',
    category: 'FX & Sends',
    label: 'Echo Send',
    shortLabel: 'Echo',
    color: '#ec4899',
    pointColor: '#f472b6',
    defaultPhysical: 0,
    defaultLabel: '0% (Dry)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckSend' in t &&
      t.DeckSend.deck === d &&
      t.DeckSend.bus === 'echo',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'echo.time',
    category: 'FX & Sends',
    label: 'Echo Time (Beats)',
    shortLabel: 'Echo Time',
    color: '#60a5fa',
    pointColor: '#93c5fd',
    defaultPhysical: 0.75,
    defaultLabel: '3/4b (0.75b)',
    rangeLabel: '1/16b – 2.0b',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'echo' &&
      t.DeckInsertFx.param === 'time',
    toNorm: (beats) => {
      const clamped = Math.min(2.0, Math.max(0.0625, beats));
      return Math.log(clamped / 0.0625) / Math.log(2.0 / 0.0625);
    },
    fromNorm: (n) => 0.0625 * Math.pow(2.0 / 0.0625, Math.min(1, Math.max(0, n))),
    formatDsl: (b) => `${Number(b.toFixed(4))}`,
    formatDisplay: (b) => {
      const divs: [number, string][] = [
        [0.0625, '1/16b'],
        [0.125, '1/8b'],
        [0.25, '1/4b'],
        [0.5, '1/2b'],
        [0.75, '3/4b'],
        [1.0, '1b'],
        [1.5, '1.5b'],
        [2.0, '2b'],
      ];
      for (const [val, lbl] of divs) {
        if (Math.abs(b - val) < 0.015) return lbl;
      }
      return `${b.toFixed(2)}b`;
    },
  },
  {
    kind: 'send.reverb',
    category: 'FX & Sends',
    label: 'Reverb Send',
    shortLabel: 'Reverb',
    color: '#f43f5e',
    pointColor: '#fda4af',
    defaultPhysical: 0,
    defaultLabel: '0% (Dry)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckSend' in t &&
      t.DeckSend.deck === d &&
      t.DeckSend.bus === 'reverb',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'phaser.mix',
    category: 'FX & Sends',
    label: 'Phaser Mix',
    shortLabel: 'Phaser',
    color: '#34d399',
    pointColor: '#6ee7b7',
    defaultPhysical: 0,
    defaultLabel: '0% (Bypass)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'phaser' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'chorus.mix',
    category: 'FX & Sends',
    label: 'Chorus Mix',
    shortLabel: 'Chorus',
    color: '#2dd4bf',
    pointColor: '#5eead4',
    defaultPhysical: 0,
    defaultLabel: '0% (Dry)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'chorus' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'duck.mix',
    category: 'FX & Sends',
    label: 'Sidechain Ducking',
    shortLabel: 'Ducking',
    color: '#fb923c',
    pointColor: '#fdba74',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'duck' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'autopan.mix',
    category: 'FX & Sends',
    label: 'Tempo Auto-Pan',
    shortLabel: 'Auto-Pan',
    color: '#22d3ee',
    pointColor: '#67e8f9',
    defaultPhysical: 0,
    defaultLabel: '0% (Center)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'autopan' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'tremolo.mix',
    category: 'FX & Sends',
    label: 'Tempo Tremolo',
    shortLabel: 'Tremolo',
    color: '#c084fc',
    pointColor: '#d8b4fe',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'tremolo' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'send.shimmer',
    category: 'FX & Sends',
    label: 'Shimmer Delay',
    shortLabel: 'Shimmer',
    color: '#f0abfc',
    pointColor: '#f5d0fe',
    defaultPhysical: 0,
    defaultLabel: '0% (Dry)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckSend' in t &&
      t.DeckSend.deck === d &&
      t.DeckSend.bus === 'shimmer',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'riser.mix',
    category: 'FX & Sends',
    label: 'Riser',
    shortLabel: 'Riser',
    color: '#fde047',
    pointColor: '#fef08a',
    defaultPhysical: 0,
    defaultLabel: '0% (Off)',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' &&
      'DeckInsertFx' in t &&
      t.DeckInsertFx.deck === d &&
      t.DeckInsertFx.fx_id === 'riser' &&
      t.DeckInsertFx.param === 'mix',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'stem.vocals',
    category: 'Stems',
    label: 'Vocals Stem',
    shortLabel: 'Vocals',
    color: '#ec4899',
    pointColor: '#f472b6',
    defaultPhysical: 1,
    defaultLabel: '100%',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckStem' in t && t.DeckStem.deck === d && t.DeckStem.stem === 'vocals',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'stem.drums',
    category: 'Stems',
    label: 'Drums Stem',
    shortLabel: 'Drums',
    color: '#f59e0b',
    pointColor: '#fbbf24',
    defaultPhysical: 1,
    defaultLabel: '100%',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckStem' in t && t.DeckStem.deck === d && t.DeckStem.stem === 'drums',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'stem.bass',
    category: 'Stems',
    label: 'Bass Stem',
    shortLabel: 'Bass',
    color: '#8b5cf6',
    pointColor: '#a78bfa',
    defaultPhysical: 1,
    defaultLabel: '100%',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckStem' in t && t.DeckStem.deck === d && t.DeckStem.stem === 'bass',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
  {
    kind: 'stem.other',
    category: 'Stems',
    label: 'Other / Melody Stem',
    shortLabel: 'Other',
    color: '#14b8a6',
    pointColor: '#2dd4bf',
    defaultPhysical: 1,
    defaultLabel: '100%',
    rangeLabel: '0–100%',
    matches: (t, d) =>
      typeof t === 'object' && 'DeckStem' in t && t.DeckStem.deck === d && t.DeckStem.stem === 'other',
    toNorm: (v) => Math.min(1, Math.max(0, v)),
    fromNorm: (n) => Math.min(1, Math.max(0, n)),
    formatDsl: (v) => `${Math.round(v * 100)}%`,
    formatDisplay: (v) => `${Math.round(v * 100)}%`,
  },
];

export function formatTimecode(sec: number): string {
  const safe = Math.max(0, Number.isFinite(sec) ? sec : 0);
  const mins = Math.floor(safe / 60);
  const rem = safe - mins * 60;
  const wholeSecs = Math.floor(rem);
  const centis = Math.floor((rem - wholeSecs) * 100 + 1e-6);
  return `${String(mins).padStart(2, '0')}:${String(wholeSecs).padStart(2, '0')}.${String(Math.min(99, centis)).padStart(2, '0')}`;
}

export function formatBarBeat(beat: number): string {
  const safe = Math.max(0, Number.isFinite(beat) ? beat : 0);
  const bar = Math.floor(safe / BEATS_PER_BAR) + 1;
  const beatInBar = (safe % BEATS_PER_BAR) + 1;
  const beatStr = Number.isInteger(Math.round(beatInBar * 100) / 100)
    ? String(Math.floor(beatInBar))
    : beatInBar.toFixed(1);
  return `Bar ${bar}.${beatStr}`;
}
