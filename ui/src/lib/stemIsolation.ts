/**
 * Automatic stem isolation for a song.
 *
 * When a song's only stem effect is on one stem (say vocals), the other stems are muted over
 * that effect's span, so you hear just that stem there without muting the other three by
 * hand. Once a second stem gets an effect, those automatic mutes go and each stem is set on
 * its own; removing the lone effect removes them too.
 *
 * The mutes are ordinary `0%` stem keyframes written into the script (the same ones the M
 * button writes), so playback and export need nothing new. This module only works out what
 * to change after an edit; the store applies it.
 */

import type { CompiledMix, StemKind } from '../ipc/types';

export const STEMS: StemKind[] = ['vocals', 'drums', 'bass', 'other'];

/** Levels at or below this count as silent. */
const SILENT = 0.01;
const EPS = 1e-6;

interface StemKeys {
  beats: number[];
  values: number[];
  /** Statement ids that can be deleted (written directly, not by a template). */
  stmtIds: number[];
}

/** The stem keyframes song `pid` owns, by stem. */
function ownStemKeys(mix: CompiledMix, pid: number): Map<StemKind, StemKeys> | null {
  const p = mix.placements.find((x) => x.id === pid);
  if (!p) return null;
  const out = new Map<StemKind, StemKeys>();
  for (const auto of mix.automations) {
    const t = auto.target;
    if (typeof t !== 'object' || !('DeckStem' in t) || t.DeckStem.deck !== p.deck) continue;
    const stem = t.DeckStem.stem;
    for (const kf of auto.keyframes) {
      if (kf.origin?.song !== pid) continue;
      let k = out.get(stem);
      if (!k) out.set(stem, (k = { beats: [], values: [], stmtIds: [] }));
      k.beats.push(kf.time.beat);
      k.values.push(kf.value);
      if (kf.origin.template_call_id === null && !k.stmtIds.includes(kf.origin.stmt_id)) {
        k.stmtIds.push(kf.origin.stmt_id);
      }
    }
  }
  return out;
}

const isMute = (k: StemKeys) => k.values.every((v) => v <= SILENT);
const span = (k: StemKeys): [number, number] => [Math.min(...k.beats), Math.max(...k.beats)];
const sameSpan = (a: [number, number], b: [number, number]) =>
  Math.abs(a[0] - b[0]) <= EPS && Math.abs(a[1] - b[1]) <= EPS;

interface SongStems {
  keys: Map<StemKind, StemKeys>;
  /** Stems with an effect: own keyframes that are not just a mute. */
  shaped: StemKind[];
}

function songStems(mix: CompiledMix, pid: number): SongStems | null {
  const keys = ownStemKeys(mix, pid);
  if (!keys) return null;
  return { keys, shaped: STEMS.filter((s) => keys.has(s) && !isMute(keys.get(s)!)) };
}

/**
 * The automatic mutes in `s`: with exactly one stem shaped, the other stems that are muted
 * exactly over its span.
 */
function autoMutes(s: SongStems): StemKind[] {
  if (s.shaped.length !== 1) return [];
  const lone = span(s.keys.get(s.shaped[0])!);
  return STEMS.filter((t) => {
    const k = s.keys.get(t);
    return t !== s.shaped[0] && k !== undefined && isMute(k) && sameSpan(span(k), lone);
  });
}

/** Statements to delete and mutes to write for one song. */
export interface IsolationStep {
  placementId: number;
  deck: string;
  deleteIds: number[];
  /** Write a `0%` keyframe at both ends of `[from, to]` on each of these stems. */
  mute: { stems: StemKind[]; from: number; to: number } | null;
}

/**
 * What to change after an edit took the mix from `before` to `after`. Only songs present in
 * both whose shaped stems or lone-effect span changed are touched, so other edits (moves,
 * pastes, the M and S buttons, which write only mutes) leave everything as it is.
 */
export function stemIsolationSteps(before: CompiledMix, after: CompiledMix): IsolationStep[] {
  const steps: IsolationStep[] = [];
  for (const p of after.placements) {
    const was = songStems(before, p.id);
    const now = songStems(after, p.id);
    if (!was || !now) continue;
    const wasAuto = new Set(autoMutes(was));
    const wasLone = was.shaped.length === 1 ? was.shaped[0] : null;
    const nowLone = now.shaped.length === 1 ? now.shaped[0] : null;

    if (nowLone) {
      const nowSpan = span(now.keys.get(nowLone)!);
      const unchanged =
        wasLone === nowLone && sameSpan(span(was.keys.get(wasLone)!), nowSpan);
      if (unchanged || nowSpan[1] - nowSpan[0] <= EPS) continue;
      // Mute the other stems that have nothing of their own, or only last state's auto mute.
      const stems = STEMS.filter(
        (t) => t !== nowLone && (!now.keys.has(t) || (wasAuto.has(t) && isMute(now.keys.get(t)!))),
      );
      const deleteIds = stems.flatMap((t) => now.keys.get(t)?.stmtIds ?? []);
      if (stems.length === 0) continue;
      steps.push({
        placementId: p.id,
        deck: p.deck,
        deleteIds,
        mute: { stems, from: nowSpan[0], to: nowSpan[1] },
      });
    } else if (wasLone && wasAuto.size > 0) {
      // A second stem got an effect, or the lone one went: the automatic mutes go too.
      const deleteIds = [...wasAuto].flatMap((t) => {
        const k = now.keys.get(t);
        return k && isMute(k) ? k.stmtIds : [];
      });
      if (deleteIds.length > 0) {
        steps.push({ placementId: p.id, deck: p.deck, deleteIds, mute: null });
      }
    }
  }
  return steps;
}

/** The stems of song `pid` muted automatically now (for the stem mixer's labels). */
export function autoMutedStems(mix: CompiledMix, pid: number): StemKind[] {
  const s = songStems(mix, pid);
  return s ? autoMutes(s) : [];
}

/** Human-readable status note describing stem auto-isolation changes between two compiled mixes. */
export function isolationStatusNote(before: CompiledMix, after: CompiledMix): string | null {
  let muted = 0;
  let lifted = 0;
  for (const p of after.placements) {
    const was = songStems(before, p.id);
    const now = songStems(after, p.id);
    if (!was || !now) continue;
    const wasAuto = autoMutes(was);
    const nowAuto = autoMutes(now);
    const nowLone = now.shaped.length === 1 ? now.shaped[0] : null;
    if (nowAuto.length > 0) {
      const wasLone = was.shaped.length === 1 ? was.shaped[0] : null;
      const spanChanged =
        wasLone !== nowLone ||
        !sameSpan(span(was.keys.get(wasLone!)!), span(now.keys.get(nowLone!)!));
      if (spanChanged) muted += nowAuto.length;
    } else if (wasAuto.length > 0) {
      lifted += wasAuto.length;
    }
  }
  if (muted > 0) return 'One stem has an effect: the other stems are muted under it';
  if (lifted > 0) return 'Stem mutes lifted: with effects on two stems, set each stem yourself';
  return null;
}
