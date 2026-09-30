import { describe, expect, it, vi } from "vitest";

import {
  CLICK_AFTER_PRESS_MS,
  createRowLongPress,
  LONG_PRESS_MS,
  LONG_PRESS_SLOP_PX,
  swallowNextClick,
  type ClickSurface,
  type LongPressTimers,
} from "./scopedRowLongPress";

/** A clock the test moves by hand. */
function fakeTimers() {
  let now = 0;
  let next = 1;
  const waiting = new Map<number, { at: number; callback: () => void }>();
  const timers: LongPressTimers = {
    set(callback, delayMs) {
      const handle = next;
      next += 1;
      waiting.set(handle, { at: now + delayMs, callback });
      return handle;
    },
    clear(handle) {
      waiting.delete(handle);
    },
  };
  return {
    timers,
    advance(ms: number) {
      now += ms;
      for (const [handle, timer] of [...waiting]) {
        if (timer.at <= now) {
          waiting.delete(handle);
          timer.callback();
        }
      }
    },
    waiting: () => waiting.size,
  };
}

describe("createRowLongPress", () => {
  it("starts the drag once the finger has rested for the long-press time", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 10, y: 10 });
    expect(press.pending()).toBe(true);
    clock.advance(LONG_PRESS_MS - 1);
    expect(onHold).not.toHaveBeenCalled();
    clock.advance(1);
    expect(onHold).toHaveBeenCalledTimes(1);
    expect(press.pending()).toBe(false);
  });

  it("is a tap when the finger lifts first", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 10, y: 10 });
    clock.advance(LONG_PRESS_MS - 100);
    press.end();
    clock.advance(1_000);
    expect(onHold).not.toHaveBeenCalled();
    expect(clock.waiting()).toBe(0);
  });

  it("is a scroll when the finger drifts beyond the slop before the time is up", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 10, y: 10 });
    press.move({ x: 10, y: 10 + LONG_PRESS_SLOP_PX + 1 });
    expect(press.pending()).toBe(false);
    clock.advance(1_000);
    expect(onHold).not.toHaveBeenCalled();
  });

  it("forgives a finger that only trembles within the slop", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 10, y: 10 });
    press.move({ x: 10 + 3, y: 10 - 4 });
    press.move({ x: 10, y: 10 + LONG_PRESS_SLOP_PX });
    clock.advance(LONG_PRESS_MS);
    expect(onHold).toHaveBeenCalledTimes(1);
  });

  it("measures the slop from where the finger went down, not from its last move", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 0, y: 0 });
    press.move({ x: 6, y: 0 });
    press.move({ x: 12, y: 0 });
    clock.advance(LONG_PRESS_MS);
    expect(onHold).not.toHaveBeenCalled();
  });

  it("restarts the wait when a new finger goes down, and holds only once", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.down({ x: 0, y: 0 });
    clock.advance(LONG_PRESS_MS - 10);
    press.down({ x: 0, y: 0 });
    clock.advance(LONG_PRESS_MS - 10);
    expect(onHold).not.toHaveBeenCalled();
    clock.advance(10);
    expect(onHold).toHaveBeenCalledTimes(1);
    clock.advance(5_000);
    expect(onHold).toHaveBeenCalledTimes(1);
  });

  it("ignores movement and lifting when no press is waiting", () => {
    const clock = fakeTimers();
    const onHold = vi.fn();
    const press = createRowLongPress(onHold, clock.timers);
    press.move({ x: 100, y: 100 });
    press.end();
    expect(press.pending()).toBe(false);
    expect(onHold).not.toHaveBeenCalled();
  });
});

/** A window that keeps its capture listeners, and delivers a click to them as the browser would. */
function fakeSurface() {
  const listeners = new Set<(event: Event) => void>();
  const surface: ClickSurface = {
    addEventListener: (_type, listener, options) => {
      expect(options.capture).toBe(true);
      listeners.add(listener);
    },
    removeEventListener: (_type, listener) => {
      listeners.delete(listener);
    },
  };
  return {
    surface,
    listening: () => listeners.size,
    click() {
      const event = { preventDefault: vi.fn(), stopPropagation: vi.fn() };
      for (const listener of [...listeners]) listener(event as unknown as Event);
      return event;
    },
  };
}

describe("swallowNextClick", () => {
  it("takes the click that follows a held finger, and only that one", () => {
    const clock = fakeTimers();
    const page = fakeSurface();
    swallowNextClick(page.surface, clock.timers);

    const first = page.click();
    expect(first.preventDefault).toHaveBeenCalledTimes(1);
    expect(first.stopPropagation).toHaveBeenCalledTimes(1);
    expect(page.listening()).toBe(0);
    expect(clock.waiting()).toBe(0);

    const second = page.click();
    expect(second.preventDefault).not.toHaveBeenCalled();
  });

  it("stops listening once the time is up, so a tap after a touch that raised no click works", () => {
    const clock = fakeTimers();
    const page = fakeSurface();
    swallowNextClick(page.surface, clock.timers);
    expect(page.listening()).toBe(1);

    clock.advance(CLICK_AFTER_PRESS_MS - 1);
    expect(page.listening()).toBe(1);
    clock.advance(1);
    expect(page.listening()).toBe(0);

    const tap = page.click();
    expect(tap.preventDefault).not.toHaveBeenCalled();
    expect(tap.stopPropagation).not.toHaveBeenCalled();
  });
});
