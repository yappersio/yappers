// The playout delay of a watched stream (test 0.0.1 #47): decoded pictures are shown on the
// sharer's own clock, a short, adaptive moment after they could be, so frames that arrive unevenly
// still play evenly. The moment follows the arrival jitter (RFC 3550's running estimate) between
// `PLAYOUT_MIN_MS` and `PLAYOUT_MAX_MS`; the clock offset is the quickest transit seen lately, the
// path with no queue on it, renewed every `FLOOR_WINDOW_MS` so a drifting clock or a slower path
// is followed. Pure: the decode runtime feeds it arrival times and asks it when to show a picture.

/** The least and the most a picture waits past its quickest possible showing. */
export const PLAYOUT_MIN_MS = 40;
export const PLAYOUT_MAX_MS = 120;
/** How long the quickest transit seen stands before the next window's replaces it. */
export const FLOOR_WINDOW_MS = 5_000;
/** How much the delay holds per millisecond of measured jitter. */
const JITTER_FACTOR = 3;

export interface PlayoutDelay {
  /** An encoded frame of `timestampUs` (the sharer's clock) arrived at `nowMs` (this one's). */
  arrived(timestampUs: number, nowMs: number): void;
  /** How long the picture of `timestampUs` waits at `nowMs` before it shows; `0`: show it now. */
  wait(timestampUs: number, nowMs: number): number;
  /** The delay aimed for now, in milliseconds. */
  target(): number;
  /** A new stream, or a decoder started over: nothing measured holds any more. */
  reset(): void;
}

export function createPlayoutDelay(): PlayoutDelay {
  let jitter = 0;
  let previous: number | null = null;
  /** The quickest transit of the current and the last window. */
  let floor = Number.POSITIVE_INFINITY;
  /** The quickest transit of the current window, which becomes the floor when it ends. */
  let windowFloor = Number.POSITIVE_INFINITY;
  let windowStart: number | null = null;

  const target = () =>
    Math.min(PLAYOUT_MAX_MS, Math.max(PLAYOUT_MIN_MS, Math.round(JITTER_FACTOR * jitter)));

  return {
    arrived(timestampUs, nowMs) {
      if (!Number.isFinite(timestampUs)) return;
      const transit = nowMs - timestampUs / 1_000;
      if (previous !== null) jitter += (Math.abs(transit - previous) - jitter) / 16;
      previous = transit;
      if (windowStart === null || nowMs - windowStart >= FLOOR_WINDOW_MS) {
        if (windowStart !== null) floor = windowFloor;
        windowFloor = Number.POSITIVE_INFINITY;
        windowStart = nowMs;
      }
      windowFloor = Math.min(windowFloor, transit);
      floor = Math.min(floor, transit);
    },
    wait(timestampUs, nowMs) {
      if (!Number.isFinite(timestampUs) || !Number.isFinite(floor)) return 0;
      const due = timestampUs / 1_000 + floor + target();
      return Math.min(PLAYOUT_MAX_MS, Math.max(0, due - nowMs));
    },
    target,
    reset() {
      jitter = 0;
      previous = null;
      floor = Number.POSITIVE_INFINITY;
      windowFloor = Number.POSITIVE_INFINITY;
      windowStart = null;
    },
  };
}
