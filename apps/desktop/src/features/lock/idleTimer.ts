// The idle lock's timer (test round 1, T30): after N minutes without input in the window, the app
// locks. Input only writes a timestamp, so a busy pointer costs nothing; one timer waits for the
// earliest moment the lock could be due and looks at the clock again when it fires.
//
// A timer cannot be trusted alone: the computer sleeps, the window sits hidden in the tray and its
// timers are throttled. So the deadline is judged against the clock, never against the timer:
// input that arrives after the deadline passed does not extend it (the app locks first), and a
// wake-up or a window coming back (`check`) locks at once when the deadline is behind.
//
// While this device is live (in a call, sharing its screen or camera, issue #133) the period is
// held: nothing locks, as in comparable apps, since a lock would end the stream. Being live counts
// as being there, so the period starts over from zero when the hold ends. A deadline that had
// already passed unnoticed when the hold began still locks (the clock is judged, as above).

/** The input that restarts the idle period: the app lock and the chat-lock session share it. */
export const ACTIVITY_EVENTS = ["pointerdown", "pointermove", "keydown", "wheel", "touchstart"] as const;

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
  /**
   * This device is live (`true`) or no longer is (`false`): while held nothing locks, and the
   * release starts the idle period over from zero. Repeating the same value does nothing.
   */
  hold(held: boolean): void;
  /** Stops the timer for good. */
  dispose(): void;
}

export function createIdleTimer(deps: IdleTimerDeps, onIdle: () => void): IdleTimer {
  let limitMs = 0;
  let lastActivity = 0;
  let handle: unknown = null;
  let armed = false;
  let held = false;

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
    return armed && !held && deps.now() - lastActivity >= limitMs;
  }

  function schedule() {
    stop();
    if (!armed || held) return;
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
      if (!armed || held) return;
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
    hold(next) {
      if (next === held) return;
      if (next && due()) {
        fire();
        held = true;
        return;
      }
      held = next;
      // Live time counts as presence: the period runs from the moment the hold ends.
      lastActivity = deps.now();
      schedule();
    },
    dispose() {
      armed = false;
      stop();
    },
  };
}
