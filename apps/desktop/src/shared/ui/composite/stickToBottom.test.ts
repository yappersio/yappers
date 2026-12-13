import { describe, expect, it } from "vitest";

import {
  INITIAL_STICK,
  PIN_THRESHOLD_PX,
  bottomTop,
  distanceFromBottom,
  stickOnAppend,
  stickOnResize,
  stickOnScroll,
  stickRelease,
  stickToNewest,
  tailGrowth,
  tailMark,
  type ScrollMetrics,
  type StickState,
  type TailAccessors,
} from "./stickToBottom";

const HEIGHT = 600;

function at(scrollTop: number, scrollHeight = 5_000): ScrollMetrics {
  return { scrollTop, scrollHeight, clientHeight: HEIGHT };
}

const bottom = 5_000 - HEIGHT;

describe("metrics", () => {
  it("measures the distance to the newest message", () => {
    expect(distanceFromBottom(at(bottom))).toBe(0);
    expect(distanceFromBottom(at(bottom - 100))).toBe(100);
    expect(bottomTop(at(0))).toBe(bottom);
    expect(bottomTop({ scrollTop: 0, scrollHeight: 300, clientHeight: HEIGHT })).toBe(0);
  });
});

describe("stickOnScroll", () => {
  it("stays pinned for a scroll that ends within 24 px of the bottom", () => {
    const state = stickOnScroll({ ...INITIAL_STICK, lastTop: bottom }, at(bottom - PIN_THRESHOLD_PX));
    expect(state.pinned).toBe(true);
  });

  it("unpins when the reader scrolls up past the threshold", () => {
    const state = stickOnScroll({ ...INITIAL_STICK, lastTop: bottom }, at(bottom - PIN_THRESHOLD_PX - 1));
    expect(state.pinned).toBe(false);
  });

  it("never unpins on a scroll event that did not move up (content grew under it)", () => {
    const pinned: StickState = { ...INITIAL_STICK, lastTop: bottom };
    const grown = stickOnScroll(pinned, { scrollTop: bottom, scrollHeight: 5_400, clientHeight: HEIGHT });
    expect(grown.pinned).toBe(true);
  });

  it("stays pinned when content shrank under it without the reader scrolling", () => {
    // A group re-keyed by an older page starts at its placeholder height: the content collapses
    // and the browser clamps scrollTop to 0. Nobody scrolled; the reader still follows the newest.
    const pinned: StickState = { ...INITIAL_STICK, lastTop: 627 };
    const clamped = { scrollTop: 0, scrollHeight: 1_847, clientHeight: 690 };
    expect(stickOnScroll(pinned, clamped, false).pinned).toBe(true);
    expect(stickOnScroll(pinned, clamped, true).pinned).toBe(false);
  });

  it("does not clear unseen messages when a shorter layout clamps a reader to the bottom", () => {
    const reading = { pinned: false, lastTop: 800, unseen: 3 };
    expect(stickOnScroll(reading, at(400, 1000), false)).toEqual({ ...reading, lastTop: 400 });
  });

  it("re-pins and clears the count on reaching the bottom", () => {
    const away: StickState = { pinned: false, lastTop: 1_000, unseen: 4 };
    expect(stickOnScroll(away, at(bottom - 10))).toEqual({ pinned: true, lastTop: bottom - 10, unseen: 0 });
  });

  it("stays unpinned while scrolling down short of the bottom", () => {
    const away: StickState = { pinned: false, lastTop: 1_000, unseen: 2 };
    expect(stickOnScroll(away, at(2_000))).toEqual({ pinned: false, lastTop: 2_000, unseen: 2 });
  });
});

describe("stickOnResize", () => {
  it("writes the bottom while pinned", () => {
    expect(stickOnResize(INITIAL_STICK, at(bottom - 300))).toBe(bottom);
  });

  it("writes nothing when already at the bottom", () => {
    expect(stickOnResize(INITIAL_STICK, at(bottom))).toBeNull();
  });

  it("leaves an unpinned reader alone", () => {
    expect(stickOnResize({ ...INITIAL_STICK, pinned: false }, at(100))).toBeNull();
  });
});

describe("stickOnAppend", () => {
  it("follows others' messages while pinned", () => {
    expect(stickOnAppend(INITIAL_STICK, { fromOthers: 2, own: false })).toEqual({ state: INITIAL_STICK, follow: true });
  });

  it("counts others' messages while unpinned and stays put", () => {
    const away: StickState = { pinned: false, lastTop: 100, unseen: 1 };
    expect(stickOnAppend(away, { fromOthers: 3, own: false })).toEqual({
      state: { pinned: false, lastTop: 100, unseen: 4 },
      follow: false,
    });
  });

  it("follows an own send even when unpinned", () => {
    const away: StickState = { pinned: false, lastTop: 100, unseen: 3 };
    expect(stickOnAppend(away, { fromOthers: 0, own: true })).toEqual({
      state: { pinned: true, lastTop: 100, unseen: 0 },
      follow: true,
    });
  });
});

describe("explicit moves", () => {
  it("jumping to the newest pins and clears the count", () => {
    expect(stickToNewest({ pinned: false, lastTop: 5, unseen: 9 })).toEqual({ pinned: true, lastTop: 5, unseen: 0 });
  });

  it("a jump to a message stops following", () => {
    expect(stickRelease(INITIAL_STICK).pinned).toBe(false);
  });
});

interface Group {
  key: string;
  count: number;
  own?: boolean;
}

const accessors: TailAccessors<Group> = {
  keyOf: (group) => group.key,
  countOf: (group) => group.count,
  isOwn: (group) => group.own === true,
};

describe("tailGrowth", () => {
  const groups: Group[] = [
    { key: "a", count: 3 },
    { key: "b", count: 2 },
  ];

  it("reports nothing on the first render", () => {
    expect(tailGrowth(null, groups, accessors)).toEqual({ fromOthers: 0, own: false });
  });

  it("counts rows added to the tail group and new groups", () => {
    const previous = tailMark(groups, accessors);
    const next: Group[] = [{ key: "a", count: 3 }, { key: "b", count: 4 }, { key: "c", count: 1 }];
    expect(tailGrowth(previous, next, accessors)).toEqual({ fromOthers: 3, own: false });
  });

  it("marks an own append", () => {
    const previous = tailMark(groups, accessors);
    const next: Group[] = [...groups, { key: "c", count: 1, own: true }];
    expect(tailGrowth(previous, next, accessors)).toEqual({ fromOthers: 0, own: true });
  });

  it("ignores prepended older pages", () => {
    const previous = tailMark(groups, accessors);
    const next: Group[] = [{ key: "z", count: 50 }, ...groups];
    expect(tailGrowth(previous, next, accessors)).toEqual({ fromOthers: 0, own: false });
  });

  it("treats an unknown tail (another conversation) as no growth", () => {
    expect(tailGrowth({ key: "gone", count: 1 }, groups, accessors)).toEqual({ fromOthers: 0, own: false });
  });

  it("has no tail for no groups", () => {
    expect(tailMark([], accessors)).toBeNull();
  });
});
