import { describe, expect, it, vi } from "vitest";

import { createIdleTimer } from "./idleTimer";

const MINUTE = 60_000;

/** A clock and its pending timers, moved by hand; `jump` moves the clock without firing anything (a sleep). */
function harness() {
  let now = 10_000_000;
  let nextHandle = 1;
  const pending = new Map<number, { at: number; run(): void }>();
  const onIdle = vi.fn();
  let timersSet = 0;
  const timer = createIdleTimer(
    {
      now: () => now,
      setTimer(run, ms) {
        const handle = nextHandle;
        nextHandle += 1;
        timersSet += 1;
        pending.set(handle, { at: now + ms, run });
        return handle;
      },
      clearTimer: (handle) => void pending.delete(handle as number),
    },
    onIdle,
  );
  return {
    timer,
    onIdle,
    timersSet: () => timersSet,
    pendingCount: () => pending.size,
    /** Time passes and due timers fire, in order. */
    advance(ms: number) {
      const end = now + ms;
      for (;;) {
        const due = [...pending.entries()]
          .filter(([, entry]) => entry.at <= end)
          .sort((a, b) => a[1].at - b[1].at)[0];
        if (due === undefined) break;
        pending.delete(due[0]);
        now = due[1].at;
        due[1].run();
      }
      now = end;
    },
    /** The clock moves and no timer runs: the computer slept, or the window was throttled. */
    jump(ms: number) {
      now += ms;
    },
  };
}

describe("the idle lock", () => {
  it("locks after the minutes without input", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(5);
    advance(5 * MINUTE - 1);
    expect(onIdle).not.toHaveBeenCalled();
    advance(1);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("starts the period over with every input", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(5);
    advance(4 * MINUTE);
    timer.activity();
    advance(4 * MINUTE);
    expect(onIdle).not.toHaveBeenCalled();
    advance(MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("costs a timestamp per input, not a timer", () => {
    const { timer, timersSet, pendingCount, advance } = harness();
    timer.arm(5);
    for (let i = 0; i < 1000; i += 1) {
      advance(100);
      timer.activity();
    }
    expect(pendingCount()).toBe(1);
    // One timer to begin with and one each time it fired early to look at the clock again.
    expect(timersSet()).toBeLessThan(5);
  });

  it("locks when input comes after the deadline passed unnoticed (the computer slept)", () => {
    const { timer, onIdle, jump } = harness();
    timer.arm(5);
    jump(2 * 60 * MINUTE);
    // The first key after the wake-up must not count as being there all along.
    timer.activity();
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("locks at once on a wake-up or a window coming back when the deadline is behind", () => {
    const { timer, onIdle, jump } = harness();
    timer.arm(15);
    timer.check();
    expect(onIdle).not.toHaveBeenCalled();
    jump(16 * MINUTE);
    timer.check();
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("is off at 0 minutes, and turning it off disarms a running period", () => {
    const { timer, onIdle, advance, pendingCount } = harness();
    timer.arm(0);
    advance(600 * MINUTE);
    timer.activity();
    timer.check();
    expect(onIdle).not.toHaveBeenCalled();
    expect(pendingCount()).toBe(0);
    timer.arm(1);
    timer.arm(0);
    advance(600 * MINUTE);
    expect(onIdle).not.toHaveBeenCalled();
  });

  it("fires once, and stays quiet until armed again", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(1);
    advance(10 * MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
    timer.activity();
    timer.check();
    advance(10 * MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
    timer.arm(1);
    advance(MINUTE);
    expect(onIdle).toHaveBeenCalledTimes(2);
  });

  it("takes a new setting from the moment it changes", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(60);
    advance(30 * MINUTE);
    timer.arm(5);
    advance(4 * MINUTE);
    expect(onIdle).not.toHaveBeenCalled();
    advance(MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("stops for good when disposed", () => {
    const { timer, onIdle, advance, pendingCount } = harness();
    timer.arm(1);
    timer.dispose();
    expect(pendingCount()).toBe(0);
    advance(10 * MINUTE);
    timer.activity();
    timer.check();
    expect(onIdle).not.toHaveBeenCalled();
  });

  it("never locks while held (a call, a stream), and starts over from zero when the hold ends", () => {
    const { timer, onIdle, advance, pendingCount } = harness();
    timer.arm(5);
    advance(4 * MINUTE);
    timer.hold(true);
    expect(pendingCount()).toBe(0);
    advance(120 * MINUTE);
    timer.activity();
    timer.check();
    expect(onIdle).not.toHaveBeenCalled();
    timer.hold(false);
    advance(5 * MINUTE - 1);
    expect(onIdle).not.toHaveBeenCalled();
    advance(1);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("ignores a repeated hold or release", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(5);
    timer.hold(true);
    timer.hold(true);
    advance(10 * MINUTE);
    timer.hold(false);
    advance(3 * MINUTE);
    // A second release does not start the period over again.
    timer.hold(false);
    advance(2 * MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("stays held across a new setting, and an arm while held waits for the release", () => {
    const { timer, onIdle, advance } = harness();
    timer.arm(5);
    timer.hold(true);
    timer.arm(1);
    advance(30 * MINUTE);
    expect(onIdle).not.toHaveBeenCalled();
    timer.hold(false);
    advance(MINUTE);
    expect(onIdle).toHaveBeenCalledOnce();
  });

  it("still locks when the deadline had passed unnoticed before the hold began", () => {
    const { timer, onIdle, jump, advance } = harness();
    timer.arm(5);
    jump(10 * MINUTE);
    timer.hold(true);
    expect(onIdle).toHaveBeenCalledOnce();
    timer.hold(false);
    advance(60 * MINUTE);
    // Fired once; quiet until armed again, as after any lock.
    expect(onIdle).toHaveBeenCalledOnce();
  });
});
