// Every tutorial card, by id. Each screen keeps its cards in `areas/`; ids start with the area.

import { glossary, type GlossaryKey } from './glossary.ts';
import type { Term, Tutorial } from './types.ts';
import { setlistTutorials } from './areas/setlist.ts';
import { consoleTutorials } from './areas/console.ts';
import { timelineTutorials } from './areas/timeline.ts';
import { appTutorials } from './areas/app.ts';

export const tutorials = {
  ...appTutorials,
  ...setlistTutorials,
  ...timelineTutorials,
  ...consoleTutorials,
} satisfies Record<string, Tutorial<GlossaryKey>>;

export type TutorialId = keyof typeof tutorials;

/** The card for `id`, if there is one (ids from the page are plain strings). */
export function tutorialFor(id: string): Tutorial<GlossaryKey> | null {
  return (tutorials as Record<string, Tutorial<GlossaryKey>>)[id] ?? null;
}

/** The definitions a card shows, in its order. */
export function termsOf(t: Tutorial<GlossaryKey>): Term[] {
  return (t.terms ?? []).map((k) => glossary[k]);
}

export { glossary };
export type { GlossaryKey };
