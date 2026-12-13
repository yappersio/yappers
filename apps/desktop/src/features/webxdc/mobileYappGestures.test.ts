import { afterEach, expect, it, vi } from "vitest";
import { bubblePress, drawerSwipe, HOLD_MS, snapBubble, type Point } from "./mobileYappGestures";

afterEach(() => { vi.useRealTimers(); });

it("closes to the right and opens from the right edge without stealing vertical scrolling", () => {
  const origin = { x: 90, y: 100 };
  expect(drawerSwipe(origin, 162, 112)).toBe("close");
  expect(drawerSwipe(origin, 20, 100)).toBe("open");
  expect(drawerSwipe(origin, 150, 180)).toBeNull();
  expect(drawerSwipe(origin, 110, 100)).toBeNull();
});

it("snaps to the nearest edge within the safe area and separates multiple sessions", () => {
  const taken: Point[] = [];
  const at = (x: number, y: number) => snapBubble({ x, y }, 360, 640, taken);
  expect(at(-12, 700)).toEqual({ x: 0, y: 588 });
  expect(at(420, -100)).toEqual({ x: 308, y: 0 });
  for (let n = 0; n < 4; n++) taken.push(at(290, 320));
  expect(new Set(taken.map(({ y }) => y)).size).toBe(4);
  expect(taken.every(({ x }) => x === 308)).toBe(true);
});

it("distinguishes taps, drags and a single long press", () => {
  vi.useFakeTimers();
  const close = vi.fn();
  const tap = bubblePress(close);
  expect(tap.move(3, 2)).toBe(false);
  expect(tap.end()).toBe("tap");
  const drag = bubblePress(close);
  expect(drag.move(10, 12)).toBe(true);
  vi.advanceTimersByTime(HOLD_MS);
  expect(drag.end()).toBe("drag");
  expect(close).not.toHaveBeenCalled();
  const held = bubblePress(close);
  vi.advanceTimersByTime(HOLD_MS * 2);
  expect(held.end()).toBe("hold");
  expect(close).toHaveBeenCalledOnce();
});
