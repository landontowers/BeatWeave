// Every term a tutorial card can define, once, so a word means the same on every card.
// Cards list these keys in `terms`; the definitions show in small type under the card.
// Rules: a definition is at most 15 words, with no jargon of its own.

import type { Term } from './types.ts';
import { consoleTerms } from './areas/console.ts';
import { timelineTerms } from './areas/timeline.ts';

export const glossary = {
  // ---- Mixing basics
  bpm: { term: 'BPM', def: 'Beats per minute: how fast a song is.' },
  beat: { term: 'Beat', def: 'One pulse of the music, like one kick drum hit.' },
  bar: { term: 'Bar', def: 'A group of four beats. Music phrases run 8, 16 or 32 bars.' },
  downbeat: { term: 'Downbeat', def: 'The first beat of a bar.' },
  beatgrid: { term: 'Beatgrid', def: "The app's map of where every beat falls in a song." },
  key: { term: 'Key', def: 'The musical scale a song is in. Close keys blend smoothly.' },
  'time-stretch': { term: 'Time-stretch', def: 'Changing a song’s speed without changing its pitch.' },
  'master-bpm': { term: 'Master BPM', def: 'The tempo songs play at unless a song sets its own.' },
  deck: { term: 'Deck', def: 'A player lane. Songs take turns on decks A and B.' },
  playhead: { term: 'Playhead', def: 'The line that marks what is playing right now.' },

  // ---- Setlists and transitions
  setlist: { term: 'Setlist', def: 'Your songs in play order, with a transition between each pair.' },
  transition: { term: 'Transition', def: 'How one song hands over to the next: timing plus effects.' },
  variant: { term: 'Variant', def: 'Another saved version of the same pair’s transition.' },
  'auto-transition': { term: 'Auto transition', def: 'A plain crossfade the app makes when no transition is saved.' },
  'pair-default': { term: 'Pair default', def: 'The version a song pair uses unless a setlist picks another.' },
  overlap: { term: 'Overlap', def: 'The stretch where both songs play at once.' },
  gap: { term: 'Gap', def: 'Silence between songs: the first stops before the next starts.' },
  clip: { term: 'Clip', def: 'Extra audio inside a transition, such as a vocal or a loop.' },
  'rendered-file': { term: 'Rendered file', def: 'One audio file made from several clips with Combine into file.' },
  locked: { term: 'Locked', def: 'Playing or up next: too late to change while the set plays.' },

  // ---- Effects
  effect: { term: 'Effect', def: 'A change to a song’s sound over time, such as a fade.' },
  keyframe: { term: 'Keyframe', def: 'A point that sets an effect’s value at one moment.' },
  ramp: { term: 'Ramp', def: 'A smooth change from one keyframe to the next.' },
  stems: { term: 'Stems', def: 'A song split into vocals, drums, bass and other parts.' },
  eq: { term: 'EQ', def: 'Separate volume controls for the bass, middle and treble.' },
  filter: { term: 'Filter', def: 'Removes the highs (low-pass) or the lows (high-pass) of a sound.' },
  fader: { term: 'Fader', def: 'A deck’s volume control.' },

  // ---- Library and files
  library: { term: 'Library', def: 'Every song the app knows about, analysed and ready to use.' },
  folder: { term: 'Folder', def: 'Where a song is filed in the library. Each song has one.' },
  crate: { term: 'Crate', def: 'A hand-picked list of songs. A song can be in many crates.' },
  analysis: { term: 'Analysis', def: 'The app measuring a song’s tempo, beats and key once.' },
  flac: { term: 'FLAC', def: 'A lossless audio file: full quality, about half the size of WAV.' },
  'cue-sheet': { term: 'CUE sheet', def: 'A small text file listing where each song starts in the mix.' },
  'mix-file': { term: '.mix file', def: 'A text script describing a whole mix. Import one to turn it into a setlist.' },
  cache: { term: 'Cache', def: 'Saved analysis, so songs open quickly next time.' },

  // Terms that only one screen's cards use.
  ...timelineTerms,
  ...consoleTerms,
} as const satisfies Record<string, Term>;

export type GlossaryKey = keyof typeof glossary;
