import { describe, expect, it } from "vitest";

import {
  ESTIMATED_GROUP_HEIGHT_PX,
  HeightCache,
  WINDOW_THRESHOLD_MESSAGES,
  allSlices,
  arrivalsToSettle,
  centredTop,
  createAnnouncer,
  firstIndexBelow,
  groupIndexOf,
  heightScope,
  jumpPlan,
  mountedIndexes,
  pruneSettled,
  resolveAnchorIndex,
  shouldLoadOlder,
  shouldWindow,
  windowSlices,
  type ItemBox,
  type ReaderAnchor,
} from "./timelineWindow";

describe("shouldWindow", () => {
  it("windows above 400 loaded messages", () => {
    expect(shouldWindow(WINDOW_THRESHOLD_MESSAGES)).toBe(false);
    expect(shouldWindow(WINDOW_THRESHOLD_MESSAGES + 1)).toBe(true);
  });
});

describe("HeightCache", () => {
  it("keys heights by experience, width bucket and group", () => {
    const cache = new HeightCache();
    const narrow = heightScope("sky", 700);
    cache.set(narrow, "g1", 120);
    expect(cache.estimate(narrow, "g1")).toBe(120);
    expect(cache.estimate(heightScope("sky", 710), "g1")).toBe(120);
    expect(cache.estimate(heightScope("sky", 1200), "g1")).toBe(ESTIMATED_GROUP_HEIGHT_PX);
    expect(cache.estimate(heightScope("relay", 700), "g1")).toBe(ESTIMATED_GROUP_HEIGHT_PX);
  });

  it("forgets its oldest entries beyond its limit", () => {
    const cache = new HeightCache(2);
    cache.set("s", "a", 1);
    cache.set("s", "b", 2);
    cache.set("s", "a", 3);
    cache.set("s", "c", 4);
    expect(cache.size).toBe(2);
    expect(cache.get("s", "b")).toBeUndefined();
    expect(cache.get("s", "a")).toBe(3);
  });
});

describe("mountedIndexes", () => {
  it("adds the kept groups to the range, sorted and unique", () => {
    expect(mountedIndexes([10, 11, 12], [3, 11, 40, 99], 50)).toEqual([3, 10, 11, 12, 40]);
  });
});

describe("windowSlices", () => {
  const boxes: ItemBox[] = Array.from({ length: 10 }, (_, index) => ({ start: 50 + index * 100, end: 150 + index * 100 }));
  const box = (index: number) => boxes[index];

  it("puts spacers before, between and after the mounted groups", () => {
    const slices = windowSlices([2, 3, 7], box, 50, 1_000);
    expect(slices).toEqual([
      { kind: "spacer", key: "before-2", height: 200 },
      { kind: "item", index: 2 },
      { kind: "item", index: 3 },
      { kind: "spacer", key: "before-7", height: 300 },
      { kind: "item", index: 7 },
      { kind: "spacer", key: "end", height: 200 },
    ]);
  });

  it("keeps the list's total height", () => {
    const slices = windowSlices([4, 5], box, 50, 1_000);
    const height = slices.reduce((sum, slice) => sum + (slice.kind === "spacer" ? slice.height : 100), 0);
    expect(height).toBe(1_000);
  });

  it("is one spacer before the engine has a range", () => {
    expect(windowSlices([], box, 50, 1_000)).toEqual([{ kind: "spacer", key: "end", height: 1_000 }]);
  });

  it("mounts everything unwindowed", () => {
    expect(allSlices(3)).toEqual([
      { kind: "item", index: 0 },
      { kind: "item", index: 1 },
      { kind: "item", index: 2 },
    ]);
  });
});

describe("shouldLoadOlder", () => {
  it("loads within one viewport of the top while idle", () => {
    expect(shouldLoadOlder({ hasOlder: true, status: "idle", scrollTop: 600, clientHeight: 600 })).toBe(true);
    expect(shouldLoadOlder({ hasOlder: true, status: "idle", scrollTop: 601, clientHeight: 600 })).toBe(false);
  });

  it("waits while loading, after an error and at the beginning", () => {
    expect(shouldLoadOlder({ hasOlder: true, status: "loading", scrollTop: 0, clientHeight: 600 })).toBe(false);
    expect(shouldLoadOlder({ hasOlder: true, status: "error", scrollTop: 0, clientHeight: 600 })).toBe(false);
    expect(shouldLoadOlder({ hasOlder: false, status: "idle", scrollTop: 0, clientHeight: 600 })).toBe(false);
  });

  it("decides on measured heights only: groups still at their placeholder height wait", () => {
    // A conversation just opened: every group stands at 96 px, so the content looks one viewport
    // short however long it is. Nothing loads until the groups are drawn.
    const opened = { hasOlder: true, status: "idle" as const, scrollTop: 0, clientHeight: 600 };
    expect(shouldLoadOlder({ ...opened, placeholders: 3 })).toBe(false);
    // Drawn, the same groups fill the viewport and more: still nothing to load.
    expect(shouldLoadOlder({ ...opened, scrollTop: 3_400, placeholders: 0 })).toBe(false);
    // Drawn and short (a new conversation): the next older page fills it.
    expect(shouldLoadOlder({ ...opened, scrollTop: 200, placeholders: 0 })).toBe(true);
  });
});

describe("jumpPlan", () => {
  it("scrolls smoothly for three viewports or fewer", () => {
    expect(jumpPlan(1_800, 600, false)).toEqual({ teleportBy: 0, smooth: true });
    expect(jumpPlan(-1_800, 600, false)).toEqual({ teleportBy: 0, smooth: true });
  });

  it("teleports to one viewport short of a far target", () => {
    expect(jumpPlan(6_000, 600, false)).toEqual({ teleportBy: 5_400, smooth: true });
    expect(jumpPlan(-6_000, 600, false)).toEqual({ teleportBy: -5_400, smooth: true });
  });

  it("never scrolls smoothly under reduced motion", () => {
    expect(jumpPlan(6_000, 600, true)).toEqual({ teleportBy: 0, smooth: false });
  });
});

describe("centredTop", () => {
  it("centres an element in the viewport", () => {
    expect(centredTop({ scrollTop: 1_000, elementTop: 700, elementHeight: 100, clientHeight: 600, scrollHeight: 9_000 })).toBe(1_450);
  });

  it("clamps to the scroll range", () => {
    expect(centredTop({ scrollTop: 0, elementTop: 10, elementHeight: 50, clientHeight: 600, scrollHeight: 9_000 })).toBe(0);
    expect(centredTop({ scrollTop: 8_400, elementTop: 550, elementHeight: 50, clientHeight: 600, scrollHeight: 9_000 })).toBe(8_400);
  });
});

describe("groupIndexOf", () => {
  const groups = [
    { key: "a", messages: ["a", "a2"] },
    { key: "b", messages: ["b", "b2", "b3"] },
  ];
  const key = (group: (typeof groups)[number]) => group.key;
  const messages = (group: (typeof groups)[number]) => group.messages;

  it("finds a group by its key or by a message inside it", () => {
    expect(groupIndexOf(groups, "b", key)).toBe(1);
    expect(groupIndexOf(groups, "b3", key, messages)).toBe(1);
    expect(groupIndexOf(groups, "a2", key, messages)).toBe(0);
    expect(groupIndexOf(groups, "zz", key, messages)).toBe(-1);
  });
});

describe("createAnnouncer", () => {
  function host() {
    const emitted: number[] = [];
    const timers: Array<{ callback: () => void; cancelled: boolean }> = [];
    return {
      emitted,
      timers,
      schedule(callback: () => void) {
        const timer = { callback, cancelled: false };
        timers.push(timer);
        return () => {
          timer.cancelled = true;
        };
      },
      emit(count: number) {
        emitted.push(count);
      },
      fire() {
        const timer = timers.shift();
        if (timer !== undefined && !timer.cancelled) timer.callback();
      },
    };
  }

  it("speaks the first count at once and sums the rest into one later announcement", () => {
    const fake = host();
    const announcer = createAnnouncer(fake, 1_000);
    announcer.push(1);
    announcer.push(2);
    announcer.push(3);
    expect(fake.emitted).toEqual([1]);
    fake.fire();
    expect(fake.emitted).toEqual([1, 5]);
  });

  it("runs no timer once nothing is pending", () => {
    const fake = host();
    const announcer = createAnnouncer(fake, 1_000);
    announcer.push(1);
    fake.fire();
    expect(fake.timers).toHaveLength(0);
    announcer.push(2);
    expect(fake.emitted).toEqual([1, 2]);
  });

  it("ignores zero counts and drops pending ones on dispose", () => {
    const fake = host();
    const announcer = createAnnouncer(fake, 1_000);
    announcer.push(0);
    expect(fake.emitted).toEqual([]);
    announcer.push(1);
    announcer.push(4);
    announcer.dispose();
    fake.fire();
    expect(fake.emitted).toEqual([1]);
  });
});

describe("heightScope", () => {
  it.each([
    ["sky", 0, "sky|0"],
    ["sky", 500, "sky|10"],
    ["sky", 527, "sky|10"],
    ["sky", 528, "sky|11"],
    ["relay", 800, "relay|16"],
  ])("scopes %s at %d px as %s", (experience, width, scope) => {
    expect(heightScope(experience, width)).toBe(scope);
  });
});

describe("firstIndexBelow", () => {
  const bottoms = [100, 200, 300, 400];
  it.each([
    [0, 0],
    [99, 0],
    [100, 1],
    [250, 2],
    [399, 3],
    [400, -1],
  ])("finds the first item below %d px at index %d", (edge, index) => {
    expect(firstIndexBelow(bottoms.length, (at) => bottoms[at], edge)).toBe(index);
  });

  it("is -1 without items", () => {
    expect(firstIndexBelow(0, () => 0, 0)).toBe(-1);
  });
});

describe("resolveAnchorIndex", () => {
  interface Group {
    key: string;
    rows: string[];
  }
  const key = (group: Group) => group.key;
  const rows = (group: Group) => group.rows;
  // An older page landed and its last group merged with the old first group (m0400).
  const regrouped: Group[] = [
    { key: "m0350", rows: ["m0350"] },
    { key: "m0399", rows: ["m0399", "m0400"] },
    { key: "m0401", rows: ["m0401"] },
  ];
  const anchor: ReaderAnchor = { row: "m0400", group: "m0400", fromEnd: 1 };

  it.each<[string, ReaderAnchor | null, boolean, number]>([
    ["no anchor", null, true, -1],
    ["a row inside a re-keyed group, through messageKeys", anchor, true, 1],
    ["a re-keyed group without messageKeys, by its place from the end", anchor, false, 1],
    ["an unchanged group by its key", { row: "x", group: "m0401", fromEnd: 7 }, false, 2],
    ["a place beyond the start clamps to the first group", { row: "x", group: "y", fromEnd: 9 }, false, 0],
  ])("%s", (_name, reader, withRows, index) => {
    expect(resolveAnchorIndex(regrouped, reader, key, withRows ? rows : undefined)).toBe(index);
  });
});

describe("arrivals", () => {
  it("settles arrivals that landed out of view while the reader was away", () => {
    const mounted = new Set(["g1"]);
    expect(arrivalsToSettle(4, ["g1", "g2"], (group) => mounted.has(group), false)).toEqual(["4:g2"]);
  });

  it("settles nothing when the append followed (a pinned burst mounts on the next render)", () => {
    expect(arrivalsToSettle(4, ["g1", "g2"], () => false, true)).toEqual([]);
  });

  it("keeps only the current arrival's entries", () => {
    expect([...pruneSettled(new Set(["3:a", "4:b", "4:c"]), 4)]).toEqual(["4:b", "4:c"]);
  });
});
