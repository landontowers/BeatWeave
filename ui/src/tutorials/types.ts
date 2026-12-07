// Tutorial mode: the shape of a card and of a glossary term.

/** The small drawings a card can carry (see components/TutorialDiagram.svelte). */
export type DiagramId = 'transition-anatomy' | 'ramp' | 'stems' | 'beatgrid' | 'tempo-ramp' | 'ripple';

/**
 * One card: what a feature does, how to use it, and the uncommon words in it.
 * Text may mark keys and mouse actions with backticks (`Space`), shown as key caps.
 */
export interface Tutorial<Term extends string = string> {
  /** The feature's name as the screen shows it. */
  title: string;
  /** One sentence, starting with a verb. */
  what: string;
  /** One sentence, or up to three short steps. */
  how: string | string[];
  /** Up to three glossary keys. */
  terms?: Term[];
  diagram?: DiagramId;
}

export interface Term {
  term: string;
  def: string;
}
