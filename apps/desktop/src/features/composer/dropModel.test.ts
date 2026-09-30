import { describe, expect, it } from "vitest";

import type { FileDropEvent } from "../../bridge/fileDropBridge";

import { NO_DROP, nextDropState, pagePoint } from "./dropModel";

const AT = { x: 100, y: 200 };
const enter = (count: number): FileDropEvent => ({
  type: "enter",
  paths: Array.from({ length: count }, (_, index) => `C:\\file-${index}.txt`),
  position: AT,
});

describe("a file dragged over the conversation", () => {
  it("lights up when it enters over the conversation, with the number of files", () => {
    expect(nextDropState(NO_DROP, enter(3), true)).toEqual({ state: { over: true, count: 3 }, dropped: null });
  });

  it("does not light up when it enters elsewhere, and follows the pointer in and out", () => {
    const outside = nextDropState(NO_DROP, enter(2), false);
    expect(outside.state).toEqual({ over: false, count: 2 });
    const moved = nextDropState(outside.state, { type: "over", position: AT }, true);
    expect(moved.state).toEqual({ over: true, count: 2 });
    const away = nextDropState(moved.state, { type: "over", position: AT }, false);
    expect(away.state).toEqual({ over: false, count: 2 });
  });

  it("keeps the same state object while nothing changes, so nothing re-renders", () => {
    const lit = { over: true, count: 1 };
    expect(nextDropState(lit, { type: "over", position: AT }, true).state).toBe(lit);
  });

  it("hands over the paths when let go over the conversation, and puts the light out", () => {
    const lit = { over: true, count: 2 };
    const drop: FileDropEvent = { type: "drop", paths: ["C:\\a.txt", "C:\\b.txt"], position: AT };
    expect(nextDropState(lit, drop, true)).toEqual({ state: NO_DROP, dropped: ["C:\\a.txt", "C:\\b.txt"] });
  });

  it("hands over nothing when let go elsewhere or with no file", () => {
    const lit = { over: true, count: 1 };
    expect(nextDropState(lit, { type: "drop", paths: ["C:\\a.txt"], position: AT }, false)).toEqual({
      state: NO_DROP,
      dropped: null,
    });
    expect(nextDropState(lit, { type: "drop", paths: [], position: AT }, true).dropped).toBeNull();
  });

  it("puts the light out when the drag leaves the window", () => {
    expect(nextDropState({ over: true, count: 4 }, { type: "leave" }, true)).toEqual({
      state: NO_DROP,
      dropped: null,
    });
  });
});

describe("where the pointer is on the page", () => {
  it("divides the physical position by the display scale", () => {
    expect(pagePoint({ x: 300, y: 150 }, 1.5)).toEqual({ x: 200, y: 100 });
    expect(pagePoint({ x: 300, y: 150 }, 1)).toEqual({ x: 300, y: 150 });
  });

  it("takes an unusable scale as none", () => {
    expect(pagePoint({ x: 30, y: 15 }, 0)).toEqual({ x: 30, y: 15 });
    expect(pagePoint({ x: 30, y: 15 }, Number.NaN)).toEqual({ x: 30, y: 15 });
  });
});
