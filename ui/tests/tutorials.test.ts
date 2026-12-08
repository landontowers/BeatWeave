import assert from 'node:assert/strict';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

import { LIMITS, tutorialProblems, words } from '../src/tutorials/check.ts';
import { glossary, tutorials } from '../src/tutorials/index.ts';
import { EDGE, POINTER_DX, POINTER_DY, besidePointer, underElement } from '../src/tutorials/placement.ts';

const SRC = join(import.meta.dirname, '..', 'src');

function sources(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return name === 'tutorials' ? [] : sources(path);
    return /\.(svelte|ts)$/.test(name) ? [path] : [];
  });
}

test('every tutorial card and glossary term keeps to the writing rules', () => {
  assert.deepEqual(tutorialProblems(tutorials, glossary), []);
});

test('words are counted without key-cap backticks', () => {
  assert.equal(words('Press `Space` to play.'), 4);
  assert.equal(words('Click ⇄ then −'), 2);
  assert.ok(LIMITS.bodyWords >= LIMITS.whatWords);
});

test('every card is used on the page, and every tag names a card', () => {
  const text = sources(SRC).map((p) => readFileSync(p, 'utf8')).join('\n');
  const unused = Object.keys(tutorials).filter((id) => !text.includes(`'${id}'`));
  assert.deepEqual(unused, [], 'cards no element or canvas region shows');
  const tagged = [...text.matchAll(/use:tutorial=\{'([^']+)'\}/g)].map((m) => m[1]);
  const unknown = tagged.filter((id) => !(id in tutorials));
  assert.deepEqual(unknown, [], 'tags with no card');
});

test('the card sits below and right of the pointer, flipping at the window edges', () => {
  const card = { width: 300, height: 120 };
  const view = { width: 1200, height: 800 };
  assert.deepEqual(besidePointer(100, 100, card, view), { left: 100 + POINTER_DX, top: 100 + POINTER_DY });
  // Near the right edge it goes to the left of the pointer; near the bottom, above it.
  assert.equal(besidePointer(1100, 100, card, view).left, 1100 - POINTER_DX - 300);
  assert.equal(besidePointer(100, 760, card, view).top, 760 - 12 - 120);
  // Never off screen, even in a window smaller than the card.
  const tiny = besidePointer(5, 5, card, { width: 200, height: 100 });
  assert.deepEqual(tiny, { left: EDGE, top: EDGE });
  // Under a focused control, else above it.
  assert.deepEqual(underElement({ left: 50, top: 10, bottom: 30 }, card, view), { left: 50, top: 38 });
  assert.equal(underElement({ left: 50, top: 700, bottom: 720 }, card, view).top, 700 - 8 - 120);
});
