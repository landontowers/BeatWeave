import {
  KEYSHIFT_MAX,
  setKeyshiftSnap,
  type KeyshiftMotion,
  type KeyshiftSnap,
} from '../lib/keyshift.ts';

const KEY = 'djmix.keyshift';

interface Saved {
  amount: number;
  snap: KeyshiftSnap;
  motion: KeyshiftMotion;
}

function load(): Saved {
  const fallback: Saved = { amount: 1, snap: 1, motion: 'jump' };
  try {
    const raw = JSON.parse(globalThis.localStorage?.getItem(KEY) ?? 'null') as Partial<Saved> | null;
    if (!raw) return fallback;
    return {
      amount: Number.isFinite(raw.amount) ? Math.max(-KEYSHIFT_MAX, Math.min(KEYSHIFT_MAX, raw.amount!)) : fallback.amount,
      snap: raw.snap === 0.5 || raw.snap === 0 ? raw.snap : 1,
      motion: raw.motion === 'glide' ? 'glide' : 'jump',
    };
  } catch {
    return fallback;
  }
}

/** The Keyshift effect's settings in the Effect Controls box: kept between sessions. */
class KeyshiftStore {
  /** Semitones the shift buttons apply. */
  amount = $state(1);
  /** What drawn and dragged keyshift points snap to. */
  snap = $state<KeyshiftSnap>(1);
  /** How keyshift you draw moves between points. */
  motion = $state<KeyshiftMotion>('jump');

  constructor() {
    const saved = load();
    this.amount = saved.amount;
    this.snap = saved.snap;
    this.motion = saved.motion;
    setKeyshiftSnap(saved.snap);
  }

  private save() {
    const saved: Saved = { amount: this.amount, snap: this.snap, motion: this.motion };
    globalThis.localStorage?.setItem(KEY, JSON.stringify(saved));
  }

  setAmount(st: number) {
    const step = this.snap > 0 ? this.snap : 0.01;
    const v = Math.round(Math.max(-KEYSHIFT_MAX, Math.min(KEYSHIFT_MAX, st)) / step) * step;
    this.amount = Number(v.toFixed(2)) + 0;
    this.save();
  }

  setSnap(snap: KeyshiftSnap) {
    this.snap = snap;
    setKeyshiftSnap(snap);
    if (snap > 0) this.setAmount(this.amount);
    this.save();
  }

  setMotion(motion: KeyshiftMotion) {
    this.motion = motion;
    this.save();
  }
}

export const keyshiftStore = new KeyshiftStore();
