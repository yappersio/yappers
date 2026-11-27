// The phone's long press, pure of React: when a press may start one, and when its finger has moved
// too far for it to stay one (so a scroll or a swipe is never mistaken for it).

/** How long a press is held before it counts. */
export const LONG_PRESS_MS = 500;

/** How far the finger may drift, in pixels, before the press is a scroll or a swipe instead. */
export const LONG_PRESS_SLOP_PX = 10;

/** Whether a pointer going down may start a long press: a touch or pen contact, the first one, the main button. */
export function startsLongPress(pointer: { isPrimary: boolean; pointerType: string; button: number }): boolean {
  return pointer.isPrimary && pointer.pointerType !== "mouse" && pointer.button === 0;
}

/** Whether the pointer at `to` has moved past the slop from where it went down at `from`. */
export function movedPastSlop(
  from: { x: number; y: number },
  to: { x: number; y: number },
  slop: number = LONG_PRESS_SLOP_PX,
): boolean {
  return Math.hypot(to.x - from.x, to.y - from.y) > slop;
}
