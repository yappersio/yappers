import { describe, expect, it, vi } from "vitest";

import { PREPARE_INTENT_MS, createPrepareIntent, type IntentTimers } from "./usePortalPrepare";

function fakeTimers() {
  let now = 0;
  let next = 1;
  const scheduled = new Map<number, { at: number; callback: () => void }>();
  const timers: IntentTimers = {
    set(callback, ms) {
      const handle = next;
      next += 1;
      scheduled.set(handle, { at: now + ms, callback });
      return handle;
    },
    clear(handle) {
      scheduled.delete(handle);
    },
  };
  return {
    timers,
    advance(ms: number) {
      now += ms;
      for (const [handle, entry] of [...scheduled]) {
        if (entry.at > now) continue;
        scheduled.delete(handle);
        entry.callback();
      }
    },
    pending: () => scheduled.size,
  };
}

describe("portal prepare intent", () => {
  it("prepares once the pointer has rested for the intent time", () => {
    const clock = fakeTimers();
    const prepare = vi.fn();
    const intent = createPrepareIntent(prepare, clock.timers);
    intent.pointerEnter();
    clock.advance(PREPARE_INTENT_MS - 1);
    expect(prepare).not.toHaveBeenCalled();
    clock.advance(1);
    expect(prepare).toHaveBeenCalledOnce();
    expect(clock.pending()).toBe(0);
  });

  it("prepares nothing when the pointer passes over", () => {
    const clock = fakeTimers();
    const prepare = vi.fn();
    const intent = createPrepareIntent(prepare, clock.timers);
    intent.pointerEnter();
    clock.advance(40);
    intent.pointerLeave();
    clock.advance(200);
    expect(prepare).not.toHaveBeenCalled();
    expect(clock.pending()).toBe(0);
  });

  it("prepares at once on keyboard focus and drops a pending pointer intent", () => {
    const clock = fakeTimers();
    const prepare = vi.fn();
    const intent = createPrepareIntent(prepare, clock.timers);
    intent.pointerEnter();
    intent.focus();
    expect(prepare).toHaveBeenCalledOnce();
    clock.advance(200);
    expect(prepare).toHaveBeenCalledOnce();
  });

  it("leaves no timer behind after disposal", () => {
    const clock = fakeTimers();
    const prepare = vi.fn();
    const intent = createPrepareIntent(prepare, clock.timers);
    intent.pointerEnter();
    intent.dispose();
    expect(clock.pending()).toBe(0);
    clock.advance(200);
    expect(prepare).not.toHaveBeenCalled();
  });
});
