// The idle lock's timer (test round 1, T30): after N minutes without input in the window, the app
// locks. Input only writes a timestamp, so a busy pointer costs nothing; one timer waits for the
// earliest moment the lock could be due and looks at the clock again when it fires.
//
// A timer cannot be trusted alone: the computer sleeps, the window sits hidden in the tray and its
// timers are throttled. So the deadline is judged against the clock, never against the timer:
// input that arrives after the deadline passed does not extend it (the app locks first), and a
// wake-up or a window coming back (`check`) locks at once when the deadline is behind.

export interface IdleTimerDeps {
  now(): number;
  setTimer(callback: () => void, ms: number): unknown;
  clearTimer(handle: unknown): void;
}

export interface IdleTimer {
  /**
   * Arms the timer for `minutes` of no input from now (0 disarms it). Called whenever the setting
   * changes and whenever the app becomes unlocked; a fired timer stays quiet until armed again.
   */
  arm(minutes: number): void;
  /** Input happened: the idle period starts over, unless its deadline had already passed. */
  activity(): void;
  /** The clock may have jumped (a wake-up, the window returning): locks now if the deadline passed. */
  check(): void;
  /** Stops the timer for good. */
  dispose(): void;
}

export function createIdleTimer(deps: IdleTimerDeps, onIdle: () => void): IdleTimer {
  let limitMs = 0;
  let lastActivity = 0;
  let handle: unknown = null;
  let armed = false;

  function stop() {
    if (handle !== null) deps.clearTimer(handle);
    handle = null;
  }

  function fire() {
    stop();
    armed = false;
    onIdle();
  }

  function due(): boolean {
    return armed && deps.now() - lastActivity >= limitMs;
  }

  function schedule() {
    stop();
    if (!armed) return;
    const remaining = Math.max(0, limitMs - (deps.now() - lastActivity));
    handle = deps.setTimer(() => {
      handle = null;
      if (due()) fire();
      else schedule();
    }, remaining);
  }

  return {
    arm(minutes) {
      stop();
      armed = minutes > 0;
      limitMs = minutes * 60_000;
      lastActivity = deps.now();
      schedule();
    },
    activity() {
      if (!armed) return;
      if (due()) {
        fire();
        return;
      }
      // The pending timer keeps its date; it looks at this timestamp when it fires.
      lastActivity = deps.now();
    },
    check() {
      if (due()) fire();
    },
    dispose() {
      armed = false;
      stop();
    },
  };
}
