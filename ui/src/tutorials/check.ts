// The writing rules for tutorial cards, as checks (run by the UI tests).

import type { Term, Tutorial } from './types.ts';

export const LIMITS = {
  titleWords: 6,
  whatWords: 15,
  howSentenceWords: 22,
  steps: 3,
  stepWords: 12,
  bodyWords: 40,
  terms: 3,
  defWords: 15,
} as const;

/** Words in `text`, key-cap backticks ignored. */
export function words(text: string): number {
  return text.replace(/`/g, ' ').split(/\s+/).filter((w) => /[\p{L}\p{N}]/u.test(w)).length;
}

/** What breaks the rules, one line each (empty when every card and term is fine). */
export function tutorialProblems(
  tutorials: Record<string, Tutorial>,
  glossary: Record<string, Term>,
): string[] {
  const out: string[] = [];
  for (const [id, t] of Object.entries(tutorials)) {
    const say = (msg: string) => out.push(`${id}: ${msg}`);
    if (!/^[a-z]+(\.[a-z0-9-]+)+$/.test(id)) say('ids look like `area.feature`, lower case');
    if (!t.title.trim()) say('no title');
    if (words(t.title) > LIMITS.titleWords) say(`title over ${LIMITS.titleWords} words`);
    if (words(t.what) > LIMITS.whatWords) say(`what is ${words(t.what)} words (max ${LIMITS.whatWords})`);
    if (!/[.!?]$/.test(t.what.trim())) say('what should be a sentence ending in a full stop');
    const steps = Array.isArray(t.how) ? t.how : null;
    if (steps) {
      if (steps.length < 2 || steps.length > LIMITS.steps) say(`how has ${steps.length} steps (2 to ${LIMITS.steps}, or one sentence)`);
      for (const s of steps) if (words(s) > LIMITS.stepWords) say(`step “${s}” is over ${LIMITS.stepWords} words`);
    } else if (words(t.how as string) > LIMITS.howSentenceWords) {
      say(`how is ${words(t.how as string)} words (max ${LIMITS.howSentenceWords})`);
    }
    const body = words(t.what) + (steps ? steps.reduce((n, s) => n + words(s), 0) : words(t.how as string));
    if (body > LIMITS.bodyWords) say(`body is ${body} words (max ${LIMITS.bodyWords})`);
    const terms = t.terms ?? [];
    if (terms.length > LIMITS.terms) say(`${terms.length} terms (max ${LIMITS.terms})`);
    for (const k of terms) if (!(k in glossary)) say(`unknown term “${k}”`);
    if (new Set(terms).size !== terms.length) say('a term is listed twice');
  }
  for (const [k, g] of Object.entries(glossary)) {
    if (words(g.def) > LIMITS.defWords) out.push(`glossary ${k}: definition over ${LIMITS.defWords} words`);
  }
  return out;
}
