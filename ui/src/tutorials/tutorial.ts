// Tagging the page for tutorial mode.
//
//   <button use:tutorial={'setlist.export'}>Export…</button>
//
// writes `data-tut` on the element; components/TutorialLayer.svelte does everything else, so a
// tag costs nothing while tutorial mode is off. Parts of a canvas are not elements: a canvas
// registers a resolver instead, which names the part under the pointer.
//
//   <canvas use:tutorialRegions={(x, y) => (overClip(x, y) ? 'timeline.clip' : 'timeline.lanes')}>

import type { TutorialId } from './index.ts';

export function tutorial(node: HTMLElement | SVGElement, id: TutorialId) {
  node.setAttribute('data-tut', id);
  return {
    update(next: TutorialId) {
      node.setAttribute('data-tut', next);
    },
    destroy() {
      node.removeAttribute('data-tut');
    },
  };
}

/**
 * Names the part of `node` under the pointer: `x`, `y` are relative to its top-left corner.
 * Return a literal id per part (the tests look for each id in the source), or null for none.
 */
export type RegionResolver = (x: number, y: number) => TutorialId | null;

const resolvers = new WeakMap<Element, RegionResolver>();

export function tutorialRegions(node: HTMLElement, resolve: RegionResolver) {
  resolvers.set(node, resolve);
  return {
    update(next: RegionResolver) {
      resolvers.set(node, next);
    },
    destroy() {
      resolvers.delete(node);
    },
  };
}

/**
 * The tutorial for the pointer at `clientX`, `clientY` over `target`: the innermost tagged
 * element or canvas part, and the element that carries it.
 */
export function tutorialAt(target: Element | null, clientX: number, clientY: number): { id: string; el: Element } | null {
  for (let el = target; el; el = el.parentElement) {
    const resolve = resolvers.get(el);
    if (resolve) {
      const r = el.getBoundingClientRect();
      const id = resolve(clientX - r.left, clientY - r.top);
      if (id) return { id, el };
    }
    const id = el.getAttribute('data-tut');
    if (id) return { id, el };
  }
  return null;
}
