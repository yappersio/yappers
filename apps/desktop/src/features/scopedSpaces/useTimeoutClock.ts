// The clock the members' timeout badges count down by: one timer for every badge on screen, ticking
// once a second while any badge is mounted and gone with the last (never one timer per row).

import { useSyncExternalStore } from "react";

let now = Date.now();
let timer: ReturnType<typeof setInterval> | null = null;
const listeners = new Set<() => void>();

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  if (timer === null) {
    now = Date.now();
    timer = setInterval(() => {
      now = Date.now();
      for (const notify of [...listeners]) notify();
    }, 1_000);
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0 && timer !== null) {
      clearInterval(timer);
      timer = null;
    }
  };
}

function snapshot(): number {
  return now;
}

/** The current time in milliseconds, renewed every second while a component holds it. */
export function useTimeoutClock(): number {
  return useSyncExternalStore(subscribe, snapshot, snapshot);
}
