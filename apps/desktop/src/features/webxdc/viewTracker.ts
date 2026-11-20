// The native view follows its content box on every layout change (note 33 section 8.3, review
// H5). A docked column opening beside the stage can move the pane without resizing it, which no
// resize observation sees, so the box is read once per frame while the pane is mounted and the
// change is reported only when a coordinate moved. One rectangle read per frame costs nothing
// next to the layout the frame already ran.

import type { ViewBox } from "./runnerVisibility";

export function sameBox(a: ViewBox | null, b: ViewBox | null): boolean {
  if (a === null || b === null) return a === b;
  return a.left === b.left && a.top === b.top && a.right === b.right && a.bottom === b.bottom;
}

export interface FrameScheduler {
  request(callback: () => void): number;
  cancel(handle: number): void;
}

const browserFrames: FrameScheduler = {
  request: (callback) => requestAnimationFrame(callback),
  cancel: (handle) => cancelAnimationFrame(handle),
};

/**
 * Read `measure` now and on every frame, and call `onChange` with each box that differs from
 * the last one reported (the first read always reports). Returns the stop function.
 */
export function trackViewBox(
  measure: () => ViewBox | null,
  onChange: (box: ViewBox | null) => void,
  frames: FrameScheduler = browserFrames,
): () => void {
  let last: ViewBox | null | undefined;
  let handle = 0;
  let stopped = false;
  const tick = () => {
    if (stopped) return;
    const next = measure();
    if (last === undefined || !sameBox(last, next)) {
      last = next;
      onChange(next);
    }
    handle = frames.request(tick);
  };
  tick();
  return () => {
    stopped = true;
    frames.cancel(handle);
  };
}
