import { describe, expect, it } from "vitest";

import { createIdleScheduler, type IdleEnvironment } from "./idleCallback";

/** A hand-driven clock with one pending frame, task and timer list. */
function fakeEnvironment() {
  let now = 0;
  let hidden = false;
  const frames: Array<(time: number) => void> = [];
  const tasks: Array<() => void> = [];
  const timers: Array<{ at: number; callback: () => void }> = [];
  const env: IdleEnvironment = {
    now: () => now,
    requestFrame: (callback) => frames.push(callback),
    afterTask: (callback) => tasks.push(callback),
    delay: (callback, ms) => timers.push({ at: now + ms, callback }),
    hidden: () => hidden,
  };
  return {
    env,
    /** Draws a frame that took `work` ms, then runs the task queued after it. */
    frame(work: number) {
      const start = now;
      for (const callback of frames.splice(0)) callback(start);
      now += work;
      for (const task of tasks.splice(0)) task();
    },
    advance(ms: number) {
      now += ms;
    },
    runTimers() {
      for (const timer of timers.splice(0)) {
        now = Math.max(now, timer.at);
        timer.callback();
      }
    },
    setHidden(value: boolean) {
      hidden = value;
    },
    pendingFrames: () => frames.length,
  };
}

describe("the idle scheduler for engines without requestIdleCallback", () => {
  it("hands out only the rest of a drawn frame, never a made-up budget", () => {
    const fake = fakeEnvironment();
    const scheduler = createIdleScheduler(fake.env);
    let remaining = -1;
    scheduler.request((deadline) => {
      remaining = deadline.timeRemaining();
    });
    expect(remaining).toBe(-1);
    fake.frame(6);
    expect(remaining).toBeGreaterThan(0);
    expect(remaining).toBeLessThanOrEqual(1000 / 60 - 6);
  });

  it("waits for the next frame when a frame left no time, unless the timeout passed", () => {
    const fake = fakeEnvironment();
    const scheduler = createIdleScheduler(fake.env);
    const calls: boolean[] = [];
    scheduler.request((deadline) => calls.push(deadline.didTimeout));
    scheduler.request((deadline) => calls.push(deadline.didTimeout), { timeout: 10 });
    fake.frame(16);
    expect(calls).toEqual([true]);
    expect(fake.pendingFrames()).toBe(1);
    fake.frame(2);
    expect(calls).toEqual([true, false]);
  });

  it("never runs a cancelled callback, and slices by timer while the window is hidden", () => {
    const fake = fakeEnvironment();
    const scheduler = createIdleScheduler(fake.env);
    fake.setHidden(true);
    const ran: string[] = [];
    const cancelled = scheduler.request(() => ran.push("cancelled"));
    scheduler.request((deadline) => ran.push(`hidden ${deadline.timeRemaining() > 0}`));
    scheduler.cancel(cancelled);
    expect(fake.pendingFrames()).toBe(0);
    fake.runTimers();
    expect(ran).toEqual(["hidden true"]);
  });
});
