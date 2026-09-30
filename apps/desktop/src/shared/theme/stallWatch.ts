// Tells a window that shows no frames from one whose main thread is busy
// (design-system 2.10). A view transition in a window nobody can see (a
// WebView2 window behind others reports itself visible and gets no frames)
// never reaches `ready`, and until it ends every hit test lands on its root,
// so the switch skips it. A wall-clock bound from the start cannot make that
// call: a slow machine spends seconds in the update callback and in the frame
// after it, and a timer that ran late only proves that the thread was busy.
// So a stall needs both: the bound passed with no sign of progress, and every
// beat of a short heartbeat on time (the thread was free the whole while, yet
// nothing moved). A late beat pushes the deadline out instead.

/** The clock and timers the watch runs on (the browser's, or a fake in tests). */
export interface StallHost {
  now(): number;
  setTimer(callback: () => void, ms: number): number;
  clearTimer(id: number): void;
}

const browserHost: StallHost = {
  now: () => performance.now(),
  setTimer: (callback, ms) => window.setTimeout(callback, ms),
  clearTimer: (id) => window.clearTimeout(id),
};

/** How often the watch asks the main thread to answer. */
export const STALL_BEAT_MS = 250;
/** A beat later than this means the thread was busy at the time, not the window silent. */
export const STALL_BUSY_MS = 100;

export interface StallWatch {
  /**
   * Something moved (the update callback ran, `ready` came): the bound starts
   * again, `extraMs` longer for a phase that is allowed to take more.
   */
  progress(extraMs?: number): void;
  stop(): void;
}

/**
 * Calls `onStall` once when `boundMs` (plus what `progress` granted) passed
 * with no progress while the main thread stayed free. It never fires after
 * `stop()`, and a long task only delays it.
 */
export function watchStall(boundMs: number, onStall: () => void, host: StallHost = browserHost): StallWatch {
  let deadline = host.now() + boundMs;
  let due = 0;
  let timer = 0;
  let stopped = false;
  const arm = () => {
    due = host.now() + STALL_BEAT_MS;
    timer = host.setTimer(beat, STALL_BEAT_MS);
  };
  const beat = () => {
    if (stopped) return;
    const now = host.now();
    if (now - due > STALL_BUSY_MS) {
      deadline = Math.max(deadline, now + boundMs);
    } else if (now >= deadline) {
      stopped = true;
      onStall();
      return;
    }
    arm();
  };
  arm();
  return {
    progress(extraMs = 0) {
      deadline = host.now() + boundMs + extraMs;
    },
    stop() {
      stopped = true;
      host.clearTimer(timer);
    },
  };
}
