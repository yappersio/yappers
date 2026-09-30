import { describe, expect, it } from "vitest";

import { STALL_BEAT_MS, STALL_BUSY_MS, watchStall, type StallHost } from "./stallWatch";

/** A clock and timers the test drives by hand; `block` lets time pass with no timer running. */
function manualHost() {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  const host: StallHost = {
    now: () => now,
    setTimer(callback, ms) {
      const id = nextId++;
      timers.set(id, { at: now + ms, callback });
      return id;
    },
    clearTimer(id) {
      timers.delete(id);
    },
  };
  /** Runs timers in order up to `to`, each at its own time. */
  const run = (to: number) => {
    for (;;) {
      const due = [...timers.entries()].filter(([, timer]) => timer.at <= to).sort((a, b) => a[1].at - b[1].at)[0];
      if (due === undefined) break;
      timers.delete(due[0]);
      now = Math.max(now, due[1].at);
      due[1].callback();
    }
    now = Math.max(now, to);
  };
  return {
    host,
    at: () => now,
    advance: (ms: number) => run(now + ms),
    /** The main thread is busy for `ms`: the clock runs, no timer does. */
    block: (ms: number) => {
      now += ms;
    },
    pending: () => timers.size,
  };
}

describe("watchStall", () => {
  it("fires once when the bound passes with a free main thread and no progress", () => {
    const clock = manualHost();
    let stalls = 0;
    watchStall(2_000, () => (stalls += 1), clock.host);
    clock.advance(1_999);
    expect(stalls).toBe(0);
    clock.advance(STALL_BEAT_MS);
    expect(stalls).toBe(1);
    clock.advance(10_000);
    expect(stalls).toBe(1);
    expect(clock.pending()).toBe(0);
  });

  it("progress starts the bound again, and grants what it is given", () => {
    const clock = manualHost();
    let stalls = 0;
    const watch = watchStall(2_000, () => (stalls += 1), clock.host);
    clock.advance(1_500);
    watch.progress();
    clock.advance(2_000 - STALL_BEAT_MS);
    expect(stalls).toBe(0);
    watch.progress(5_000);
    clock.advance(6_900);
    expect(stalls).toBe(0);
    clock.advance(600);
    expect(stalls).toBe(1);
  });

  it("a busy main thread is never a stall: a late beat pushes the deadline out", () => {
    const clock = manualHost();
    let stalls = 0;
    watchStall(2_000, () => (stalls += 1), clock.host);
    clock.advance(100);
    // A 9 s task: the beat due at 250 ms only runs after it.
    clock.block(9_000);
    clock.advance(STALL_BEAT_MS);
    expect(stalls).toBe(0);
    // The full bound starts again from the moment the thread was free.
    clock.advance(1_500);
    expect(stalls).toBe(0);
    clock.advance(500);
    expect(stalls).toBe(1);
  });

  it("a beat is busy only past STALL_BUSY_MS late", () => {
    const stalledAfter = (blockedMs: number) => {
      const clock = manualHost();
      let stalls = 0;
      watchStall(2_000, () => (stalls += 1), clock.host);
      // The beats ran on time up to 1750 ms; the one due at 2000 ms meets a task.
      clock.advance(1_900);
      clock.block(blockedMs);
      clock.advance(0);
      return stalls;
    };
    // The beat ran STALL_BUSY_MS - 1 late: the thread was free, and the bound has passed.
    expect(stalledAfter(100 + STALL_BUSY_MS - 1)).toBe(1);
    // STALL_BUSY_MS + 1 late: it was busy, nothing can be concluded.
    expect(stalledAfter(100 + STALL_BUSY_MS + 1)).toBe(0);
  });

  it("stop() ends the watch: nothing fires and no timer is left", () => {
    const clock = manualHost();
    let stalls = 0;
    const watch = watchStall(2_000, () => (stalls += 1), clock.host);
    clock.advance(1_000);
    watch.stop();
    clock.advance(10_000);
    expect(stalls).toBe(0);
    expect(clock.pending()).toBe(0);
  });
});
