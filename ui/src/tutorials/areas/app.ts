// Tutorial cards for the app's frame: the tutorial switch and the screen switch.

import type { GlossaryKey } from '../glossary.ts';
import type { Tutorial } from '../types.ts';

export const appTutorials = {
  'app.tutorials': {
    title: 'Tutorials',
    what: 'Shows a card like this one when you point at a feature.',
    how: 'Click to turn tutorials on or off, or press `?` anywhere outside a text box.',
  },
  'app.view-setlist': {
    title: 'Setlist',
    what: 'Shows your set as a list: songs in order, with transitions between them.',
    how: 'Click to switch to the Setlist screen. Start here to build a set.',
    terms: ['setlist', 'transition'],
  },
  'app.view-timeline': {
    title: 'Timeline',
    what: 'Shows songs and effects on a timeline, beat by beat.',
    how: 'Click to switch. Use it to fine-tune a transition, or to work on a .mix file.',
    terms: ['mix-file'],
  },
  'app.status': {
    title: 'Status bar',
    what: 'Reports what the app just did, and any error.',
    how: 'Read it after an action. Click a red error to dismiss it.',
  },
} satisfies Record<string, Tutorial<GlossaryKey>>;
