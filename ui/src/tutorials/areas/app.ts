// Tutorial cards for the app's frame: the tutorial switch and the screen switch.

import type { GlossaryKey } from '../glossary.ts';
import type { Tutorial } from '../types.ts';
import { modKey } from '../../lib/platform.ts';

export const appTutorials = {
  'app.tutorials': {
    title: 'Tutorials',
    what: 'Shows a card like this one when you point at a feature.',
    how: 'Click to turn tutorials on or off, or press `?` anywhere outside a text box.',
  },
  'app.view-setlist': {
    title: 'Setlist',
    what: 'Shows your set as a list: songs in order, with transitions between them.',
    how: `Click or press \`${modKey}1\`. Start here to build a set.`,
    terms: ['setlist', 'transition'],
  },
  'app.view-transition': {
    title: 'Transition',
    what: 'Edits one transition on the timeline: its two songs, effects and extra audio.',
    how: `Open one with Edit in the setlist first. Then click here, or press \`${modKey}2\`, to come back to it.`,
    terms: ['transition', 'deck'],
  },
  'app.view-set': {
    title: 'Set',
    what: 'Shows the whole set on the timeline, built from your saved transitions.',
    how: `Click or press \`${modKey}3\`. Try changes freely: they are not kept here.`,
    terms: ['setlist', 'transition'],
  },
  'app.status': {
    title: 'Status bar',
    what: 'Reports what the app just did, and any error.',
    how: 'Read it after an action. Click a red error to dismiss it.',
  },
} satisfies Record<string, Tutorial<GlossaryKey>>;
