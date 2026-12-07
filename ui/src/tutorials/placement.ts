// Where the tutorial card goes: beside the pointer, or under a focused control, always on screen.

export interface Size {
  width: number;
  height: number;
}

export interface Point {
  left: number;
  top: number;
}

/** Room kept between the card and the window's edges. */
export const EDGE = 8;
/** The card sits this far right of and below the pointer. */
export const POINTER_DX = 16;
export const POINTER_DY = 20;

function clamp(v: number, lo: number, hi: number): number {
  return Math.max(lo, Math.min(v, Math.max(lo, hi)));
}

/**
 * The card's top-left corner for a pointer at `x`, `y`: below and to the right of it, flipped
 * to the left or above when it would run past the window's edge.
 */
export function besidePointer(x: number, y: number, card: Size, view: Size): Point {
  let left = x + POINTER_DX;
  if (left + card.width > view.width - EDGE) left = x - POINTER_DX - card.width;
  let top = y + POINTER_DY;
  if (top + card.height > view.height - EDGE) top = y - 12 - card.height;
  return {
    left: clamp(left, EDGE, view.width - EDGE - card.width),
    top: clamp(top, EDGE, view.height - EDGE - card.height),
  };
}

/** The card's top-left corner for a focused control: under it, else above it. */
export function underElement(
  rect: { left: number; top: number; bottom: number },
  card: Size,
  view: Size,
): Point {
  let top = rect.bottom + 8;
  if (top + card.height > view.height - EDGE) top = rect.top - 8 - card.height;
  return {
    left: clamp(rect.left, EDGE, view.width - EDGE - card.width),
    top: clamp(top, EDGE, view.height - EDGE - card.height),
  };
}
