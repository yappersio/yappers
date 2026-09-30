// One run at a time: a press on a button whose work is still going (a double click, a key held
// down, a stale window) does nothing instead of starting the work again. The button also shows
// its busy state; this is what holds when the press comes anyway, before that state is drawn or
// from somewhere that does not look at it.

import { useCallback, useRef } from "react";

/**
 * Runs `task` unless `running` says a run is going, and lets the next press in once it ends,
 * however it ends. Resolves when this call's own run ends, at once for a call that did nothing.
 */
export async function runOnce(
  running: { current: boolean },
  task: () => Promise<void>,
): Promise<void> {
  if (running.current) return;
  running.current = true;
  try {
    await task();
  } finally {
    running.current = false;
  }
}

/** `task` as a function that runs it once at a time (see {@link runOnce}). */
export function useSingleFlight(task: () => Promise<void>): () => Promise<void> {
  const running = useRef(false);
  return useCallback(() => runOnce(running, task), [task]);
}
