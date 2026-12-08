<script lang="ts">
  // Tutorial mode's one overlay: while tutorials are on, pointing at a tagged feature (see
  // tutorials/tutorial.ts) shows its card beside the pointer. One listener on the document,
  // attached only while the mode is on; the card never takes a click.

  import { uiStore } from '../stores/ui.svelte';
  import { termsOf, tutorialFor } from '../tutorials/index.ts';
  import { besidePointer, underElement } from '../tutorials/placement.ts';
  import { tutorialAt } from '../tutorials/tutorial.ts';
  import TutorialDiagram from './TutorialDiagram.svelte';

  /** How long a feature is pointed at before its card shows, and the grace before it hides. */
  const SHOW_MS = 350;
  const HIDE_MS = 150;

  let shownId = $state<string | null>(null);
  /** The card follows the pointer, or sits under a control reached with the keyboard. */
  let anchorRect = $state<{ left: number; top: number; bottom: number } | null>(null);
  let px = $state(0);
  let py = $state(0);
  let cardW = $state(300);
  let cardH = $state(120);
  let viewW = $state(1200);
  let viewH = $state(800);

  let pendingId: string | null = null;
  let showTimer: ReturnType<typeof setTimeout> | undefined;
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  /** After a click or Esc, the feature under the pointer stays quiet until the pointer leaves it. */
  let quietEl: Element | null = null;
  /** Native tooltips taken off while a card is due, so two popups never stack. */
  let parked: { el: Element; title: string }[] = [];
  let describedEl: Element | null = null;

  const card = $derived(shownId ? tutorialFor(shownId) : null);
  const terms = $derived(card ? termsOf(card) : []);
  const pos = $derived(
    anchorRect
      ? underElement(anchorRect, { width: cardW, height: cardH }, { width: viewW, height: viewH })
      : besidePointer(px, py, { width: cardW, height: cardH }, { width: viewW, height: viewH }),
  );

  function park(el: Element | null) {
    if (!el || parked.some((p) => p.el === el)) return;
    const title = el.getAttribute('title');
    if (title === null) return;
    parked.push({ el, title });
    el.removeAttribute('title');
  }

  function unpark() {
    for (const p of parked) if (!p.el.hasAttribute('title')) p.el.setAttribute('title', p.title);
    parked = [];
  }

  /** Parks the titles from `target` up to and including `el`, the tagged element. */
  function parkPath(target: Element, el: Element) {
    for (let n: Element | null = target; n; n = n.parentElement) {
      park(n);
      if (n === el) break;
    }
  }

  function clearTimers() {
    clearTimeout(showTimer);
    clearTimeout(hideTimer);
    showTimer = hideTimer = undefined;
  }

  function show(id: string) {
    clearTimers();
    pendingId = null;
    shownId = id;
  }

  function hide() {
    clearTimers();
    pendingId = null;
    shownId = null;
    anchorRect = null;
    unpark();
    describedEl?.removeAttribute('aria-describedby');
    describedEl = null;
  }

  function typingIn(el: Element): boolean {
    const tag = el.tagName;
    const editable = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (el as HTMLElement).isContentEditable;
    return editable && document.activeElement === el;
  }

  function onPointerMove(e: PointerEvent) {
    px = e.clientX;
    py = e.clientY;
    const target = e.target as Element | null;
    if (!target || e.buttons !== 0 || typingIn(target)) {
      if (shownId || pendingId) hide();
      return;
    }
    const hit = tutorialAt(target, e.clientX, e.clientY);
    const id = hit && tutorialFor(hit.id) ? hit.id : null;
    if (quietEl) {
      if (hit && hit.el === quietEl) return;
      quietEl = null;
    }
    if (!id || !hit) {
      clearTimeout(showTimer);
      pendingId = null;
      if (shownId && hideTimer === undefined) hideTimer = setTimeout(hide, HIDE_MS);
      else if (!shownId) unpark();
      return;
    }
    clearTimeout(hideTimer);
    hideTimer = undefined;
    anchorRect = null;
    if (id === shownId) {
      parkPath(target, hit.el);
      return;
    }
    if (shownId) {
      // Already reading: the next card shows at once.
      unpark();
      parkPath(target, hit.el);
      show(id);
      return;
    }
    if (pendingId !== id) {
      unpark();
      parkPath(target, hit.el);
      pendingId = id;
      clearTimeout(showTimer);
      showTimer = setTimeout(() => show(id), SHOW_MS);
    }
  }

  function quiet(el: Element | null) {
    quietEl = el;
    hide();
  }

  function onPointerDown(e: PointerEvent) {
    const hit = tutorialAt(e.target as Element | null, e.clientX, e.clientY);
    quiet(hit?.el ?? null);
  }

  function onKeyDown(e: KeyboardEvent) {
    if (e.key === 'Escape' && (shownId || pendingId)) quiet(document.elementFromPoint(px, py)?.closest('[data-tut]') ?? null);
  }

  function onPointerOut(e: PointerEvent) {
    // Left the window.
    if (!e.relatedTarget) hide();
  }

  /** A control reached with the keyboard shows its card under it. */
  function onFocusIn(e: FocusEvent) {
    const target = e.target as HTMLElement | null;
    if (!target?.matches?.(':focus-visible')) return;
    const el = target.closest('[data-tut]');
    const id = el?.getAttribute('data-tut');
    if (!el || !id || !tutorialFor(id)) return;
    hide();
    pendingId = id;
    showTimer = setTimeout(() => {
      anchorRect = el.getBoundingClientRect();
      parkPath(target, el);
      el.setAttribute('aria-describedby', 'tutorial-card');
      describedEl = el;
      show(id);
    }, SHOW_MS);
  }

  function onFocusOut() {
    if (anchorRect || pendingId) hide();
  }

  $effect(() => {
    if (!uiStore.tutorialMode) {
      hide();
      return;
    }
    const opts = { capture: true, passive: true } as const;
    document.addEventListener('pointermove', onPointerMove, opts);
    document.addEventListener('pointerdown', onPointerDown, opts);
    document.addEventListener('pointerout', onPointerOut, opts);
    document.addEventListener('keydown', onKeyDown, true);
    document.addEventListener('focusin', onFocusIn, true);
    document.addEventListener('focusout', onFocusOut, true);
    return () => {
      document.removeEventListener('pointermove', onPointerMove, opts);
      document.removeEventListener('pointerdown', onPointerDown, opts);
      document.removeEventListener('pointerout', onPointerOut, opts);
      document.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('focusin', onFocusIn, true);
      document.removeEventListener('focusout', onFocusOut, true);
      hide();
    };
  });

  /** Text with `backticks` around keys and mouse actions, as key caps. */
  function pieces(text: string): { text: string; key: boolean }[] {
    return text.split('`').map((t, i) => ({ text: t, key: i % 2 === 1 })).filter((p) => p.text);
  }
</script>

<svelte:window bind:innerWidth={viewW} bind:innerHeight={viewH} />

{#snippet rich(text: string)}
  {#each pieces(text) as p, i (i)}{#if p.key}<kbd>{p.text}</kbd>{:else}{p.text}{/if}{/each}
{/snippet}

{#if card}
  <div
    class="tut-card"
    id="tutorial-card"
    role="tooltip"
    bind:offsetWidth={cardW}
    bind:offsetHeight={cardH}
    style:left={`${pos.left}px`}
    style:top={`${pos.top}px`}
  >
    {#if card.diagram}
      <div class="tut-diagram"><TutorialDiagram id={card.diagram} /></div>
    {/if}
    <div class="tut-title">{card.title}</div>
    <p class="tut-what">{@render rich(card.what)}</p>
    {#if Array.isArray(card.how)}
      <ol class="tut-steps">
        {#each card.how as step, i (i)}<li>{@render rich(step)}</li>{/each}
      </ol>
    {:else}
      <p class="tut-how">{@render rich(card.how)}</p>
    {/if}
    {#if terms.length > 0}
      <dl class="tut-terms">
        {#each terms as t (t.term)}
          <div><dt>{t.term}</dt><dd>{t.def}</dd></div>
        {/each}
      </dl>
    {/if}
  </div>
{/if}

<style>
  .tut-card {
    position: fixed;
    z-index: 10000;
    width: max-content;
    max-width: 300px;
    padding: 10px 12px 11px;
    border-radius: 8px;
    border: 1px solid color-mix(in srgb, var(--accent-bright) 45%, var(--border-strong));
    background: color-mix(in srgb, var(--bg-elevated) 96%, black);
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5);
    color: var(--text-secondary);
    font-size: 12px;
    line-height: 1.45;
    pointer-events: none;
    user-select: none;
  }

  .tut-diagram {
    margin: -2px -2px 8px;
    padding: 6px;
    border-radius: 6px;
    background: var(--bg-canvas);
  }

  .tut-title {
    color: var(--text-primary);
    font-size: 13px;
    font-weight: 600;
    margin-bottom: 2px;
  }

  .tut-what {
    margin: 0 0 6px;
    color: var(--text-primary);
  }

  .tut-how {
    margin: 0;
  }

  .tut-steps {
    margin: 0;
    padding-left: 18px;
  }

  .tut-steps li + li {
    margin-top: 1px;
  }

  .tut-terms {
    margin: 8px 0 0;
    padding-top: 7px;
    border-top: 1px solid var(--border-subtle);
    font-size: 11px;
    color: var(--text-muted);
  }

  .tut-terms div + div {
    margin-top: 3px;
  }

  .tut-terms dt {
    display: inline;
    color: var(--text-secondary);
    font-weight: 600;
  }

  .tut-terms dt::after {
    content: ': ';
  }

  .tut-terms dd {
    display: inline;
    margin: 0;
  }

  kbd {
    display: inline-block;
    padding: 0 4px;
    border: 1px solid var(--border-strong);
    border-bottom-width: 2px;
    border-radius: 3px;
    background: var(--bg-control);
    color: var(--text-primary);
    font-family: inherit;
    font-size: 10.5px;
    line-height: 1.4;
  }
</style>
