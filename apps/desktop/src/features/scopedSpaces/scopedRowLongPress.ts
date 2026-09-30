// The long press that starts a channel row's drag on a touch screen (test
// round 1, T29b): a finger that rests on a row for `LONG_PRESS_MS` without
// leaving a small circle starts the drag; one that moves first is scrolling the
// list, and one that lifts first is tapping the row. A mouse or a pen needs no
// wait. Pure over injected timers, so the rule is testable without a browser;
// `ScopedChannelMoveControls.tsx` wires it to the row's pointer events.

/** How long a finger rests on a row before the drag starts. */
export const LONG_PRESS_MS = 450;

/** How far the finger may drift, in pixels, and still be resting. */
export const LONG_PRESS_SLOP_PX = 8;

export interface LongPressTimers {
  set(callback: () => void, delayMs: number): number;
  clear(handle: number): void;
}

const browserTimers: LongPressTimers = {
  set: (callback, delayMs) => window.setTimeout(callback, delayMs),
  clear: (handle) => window.clearTimeout(handle),
};

export interface RowLongPress {
  /** The finger went down at `point`. */
  down(point: { x: number; y: number }): void;
  /** The finger moved to `point`: farther than the slop from where it went down, it is scrolling. */
  move(point: { x: number; y: number }): void;
  /** The finger lifted or the touch was cancelled: an unfinished press is dropped. */
  end(): void;
  /** Whether a press is waiting to complete. */
  pending(): boolean;
}

/** How long after a held finger lets go a click may still follow it. */
export const CLICK_AFTER_PRESS_MS = 400;

/** The part of the window `swallowNextClick` listens on. */
export interface ClickSurface {
  addEventListener(
    type: "click",
    listener: (event: Event) => void,
    options: { capture: boolean },
  ): void;
  removeEventListener(
    type: "click",
    listener: (event: Event) => void,
    options: { capture: boolean },
  ): void;
}

/**
 * Swallows the click a browser may raise when a finger that held a row lets
 * go, so a long press never also opens the channel or joins the call. Only the
 * next click is taken, and only for `CLICK_AFTER_PRESS_MS`: a touch the browser
 * took for a scroll or a menu raises none, and the tap after it must work.
 */
export function swallowNextClick(
  surface: ClickSurface,
  timers: LongPressTimers = browserTimers,
): void {
  let handle: number | null = null;
  function done() {
    surface.removeEventListener("click", swallow, { capture: true });
    if (handle !== null) timers.clear(handle);
    handle = null;
  }
  function swallow(event: Event) {
    event.preventDefault();
    event.stopPropagation();
    done();
  }
  surface.addEventListener("click", swallow, { capture: true });
  handle = timers.set(done, CLICK_AFTER_PRESS_MS);
}

/** A long press that calls `onHold` once the finger has rested long enough. */
export function createRowLongPress(
  onHold: () => void,
  timers: LongPressTimers = browserTimers,
): RowLongPress {
  let origin: { x: number; y: number } | null = null;
  let handle: number | null = null;

  function drop() {
    if (handle !== null) timers.clear(handle);
    handle = null;
    origin = null;
  }

  return {
    down(point) {
      drop();
      origin = point;
      handle = timers.set(() => {
        handle = null;
        origin = null;
        onHold();
      }, LONG_PRESS_MS);
    },
    move(point) {
      if (origin === null) return;
      if (Math.hypot(point.x - origin.x, point.y - origin.y) > LONG_PRESS_SLOP_PX) drop();
    },
    end: drop,
    pending: () => handle !== null,
  };
}
