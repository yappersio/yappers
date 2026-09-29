// A draggable dialog's bounds (pure numbers, no DOM): the window may go
// anywhere the user takes it as long as a strip of its header stays on
// screen to grab it back by.

export interface Box {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Offset {
  x: number;
  y: number;
}

/** How much of the window's width stays on screen at either side. */
export const KEEP_INLINE = 96;
/** How much of the window's height stays on screen below its top (the header). */
export const KEEP_BLOCK = 48;

/** `value` between `a` and `b`, whichever is the lower. */
function between(value: number, a: number, b: number): number {
  return Math.min(Math.max(value, Math.min(a, b)), Math.max(a, b));
}

/**
 * `delta` (how far the pointer moved since the drag began) limited so the
 * window `start` (its box when the drag began) keeps `KEEP_INLINE` of its
 * width on screen sideways and its header row between the viewport's top and
 * bottom edges.
 */
export function clampDragDelta(
  start: Box,
  delta: Offset,
  viewport: { width: number; height: number },
): Offset {
  const farLeft = KEEP_INLINE - (start.left + start.width);
  const farRight = viewport.width - KEEP_INLINE - start.left;
  return {
    x: between(delta.x, farLeft, farRight),
    y: between(delta.y, -start.top, viewport.height - KEEP_BLOCK - start.top),
  };
}
