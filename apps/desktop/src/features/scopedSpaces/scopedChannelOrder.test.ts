import { describe, expect, it } from "vitest";

import {
  scopedChannelDropTarget,
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
} from "./scopedChannelOrder";

describe("newly created channel dragging", () => {
  it.each([
    [0, null, "a"],
    [1, "a", "b"],
    [2, "b", "c"],
    [3, "c", null],
  ])("drags a newly created channel to index %s", (index, after, before) => {
    expect(scopedChannelMoveNeighbors(["a", "b", "c", "new"], "new", index as number)).toEqual({
      afterChannelId: after,
      beforeChannelId: before,
    });
  });

  it("moves a newly created channel up and down from its current position", () => {
    expect(scopedChannelMoveUpNeighbors(["a", "new", "b"], "new")).toEqual({
      afterChannelId: null, beforeChannelId: "a",
    });
    expect(scopedChannelMoveDownNeighbors(["a", "new", "b"], "new")).toEqual({
      afterChannelId: "b", beforeChannelId: null,
    });
  });

  it("drags a newly created channel into and out of a category", () => {
    expect(scopedChannelMoveNeighbors(["other"], "new", 0)).toEqual({
      afterChannelId: null, beforeChannelId: "other",
    });
    expect(scopedChannelMoveToCategoryNeighbors(["a", "b"], "new")).toEqual({
      afterChannelId: "b", beforeChannelId: null,
    });
    expect(scopedChannelMoveToCategoryNeighbors([], "new")).toEqual({
      afterChannelId: null, beforeChannelId: null,
    });
  });
});

describe("scopedChannelMoveNeighbors", () => {
  const order = ["a", "b", "c", "d"];

  it("computes the top-of-list neighbours (no after, before the current first)", () => {
    expect(scopedChannelMoveNeighbors(order, "c", 0)).toEqual({
      afterChannelId: null,
      beforeChannelId: "a",
    });
  });

  it("computes middle-of-list neighbours", () => {
    // Moving "a" to index 2 of [b, c, d] (itself removed first) sits it
    // between c and d.
    expect(scopedChannelMoveNeighbors(order, "a", 2)).toEqual({
      afterChannelId: "c",
      beforeChannelId: "d",
    });
  });

  it("computes bottom-of-list neighbours (after the current last, no before)", () => {
    expect(scopedChannelMoveNeighbors(order, "a", 3)).toEqual({
      afterChannelId: "d",
      beforeChannelId: null,
    });
  });

  it("clamps an out-of-range target index instead of throwing", () => {
    expect(scopedChannelMoveNeighbors(order, "a", 99)).toEqual({
      afterChannelId: "d",
      beforeChannelId: null,
    });
    expect(scopedChannelMoveNeighbors(order, "a", -5)).toEqual({
      afterChannelId: null,
      beforeChannelId: "b",
    });
  });

  it("ignores the moving channel's own current position in the list", () => {
    // "b" is still present at index 1 in `order`; moving it to index 1 of
    // the remaining [a, c, d] means "between a and c", not a no-op.
    expect(scopedChannelMoveNeighbors(order, "b", 1)).toEqual({
      afterChannelId: "a",
      beforeChannelId: "c",
    });
  });
});

describe("scopedChannelMoveToCategoryNeighbors", () => {
  it("appends to the end of an empty destination category", () => {
    expect(scopedChannelMoveToCategoryNeighbors([], "z")).toEqual({
      afterChannelId: null,
      beforeChannelId: null,
    });
  });

  it("appends to the end of a non-empty destination category", () => {
    expect(scopedChannelMoveToCategoryNeighbors(["x", "y"], "z")).toEqual({
      afterChannelId: "y",
      beforeChannelId: null,
    });
  });
});

describe("scopedChannelMoveUpNeighbors / scopedChannelMoveDownNeighbors", () => {
  const order = ["a", "b", "c"];

  it("moves a middle channel up by one position", () => {
    expect(scopedChannelMoveUpNeighbors(order, "b")).toEqual({
      afterChannelId: null,
      beforeChannelId: "a",
    });
  });

  it("moves a middle channel down by one position", () => {
    expect(scopedChannelMoveDownNeighbors(order, "b")).toEqual({
      afterChannelId: "c",
      beforeChannelId: null,
    });
  });

  it("refuses to move the first channel further up", () => {
    expect(scopedChannelMoveUpNeighbors(order, "a")).toBeNull();
  });

  it("refuses to move the last channel further down", () => {
    expect(scopedChannelMoveDownNeighbors(order, "c")).toBeNull();
  });

  it("returns null for a channel id absent from the order", () => {
    expect(scopedChannelMoveUpNeighbors(order, "missing")).toBeNull();
    expect(scopedChannelMoveDownNeighbors(order, "missing")).toBeNull();
  });
});

describe("mixed-kind neighbours (owner repro, 2026-09-28)", () => {
  // A category bucket holds text and voice channels together, in one order
  // (`groupScopedChannels` in scopedSpaceViewModel.ts never splits by
  // kind), and the backend's own bucket match is by category alone, never
  // by channel type (`ScopedRoomError::ChannelNeighborWrongBucket` in
  // crates/hub-app/src/scoped_room/authoring.rs checks only
  // `resolved_channel_bucket`'s category). So a text channel and a voice
  // channel in the same bucket must be valid neighbours for each other in
  // both directions; this module must never special-case kind either.
  const order = ["voice-general", "text-bonkers"];

  it("moving the lower text channel up anchors on the voice channel above it", () => {
    expect(scopedChannelMoveUpNeighbors(order, "text-bonkers")).toEqual({
      afterChannelId: null,
      beforeChannelId: "voice-general",
    });
  });

  it("moving the upper voice channel down anchors on the text channel below it", () => {
    expect(scopedChannelMoveDownNeighbors(order, "voice-general")).toEqual({
      afterChannelId: "text-bonkers",
      beforeChannelId: null,
    });
  });
});

describe("scopedChannelMoveNeighbors (drag-and-drop drop targets)", () => {
  // `useScopedChannelMoves.moveToIndex` (ScopedChannelMoveControls.tsx)
  // feeds a drag's final visual index straight into this function, exactly
  // like the owner's repro of dropping a freshly created channel ("no
  // admitted placement yet", crates/hub-app/src/scoped_room/authoring.rs
  // `resolved_channel_bucket`) at the very top of its bucket, past a
  // channel of the other kind.
  const order = ["voice-general", "text-bonkers", "text-random"];

  it("drops a channel at the top of a mixed-kind bucket", () => {
    expect(scopedChannelMoveNeighbors(order, "text-random", 0)).toEqual({
      afterChannelId: null,
      beforeChannelId: "voice-general",
    });
  });

  it("drops a channel back where it already sits (a no-op the caller may skip)", () => {
    expect(scopedChannelMoveNeighbors(order, "text-bonkers", 1)).toEqual({
      afterChannelId: "voice-general",
      beforeChannelId: "text-random",
    });
  });
});

describe("scopedChannelDropTarget (dragging across categories)", () => {
  // Two open categories and a folded one, rows 30 px tall.
  const zones = [
    {
      categoryId: null,
      top: 0,
      bottom: 90,
      open: true,
      rows: [
        { channelId: "a", top: 30, bottom: 60 },
        { channelId: "b", top: 60, bottom: 90 },
      ],
    },
    {
      categoryId: "dev",
      top: 110,
      bottom: 200,
      open: true,
      rows: [
        { channelId: "c", top: 140, bottom: 170 },
        { channelId: "d", top: 170, bottom: 200 },
      ],
    },
    { categoryId: "voice", top: 220, bottom: 250, open: false, rows: [] },
  ];

  it("drops between two rows of another category", () => {
    expect(scopedChannelDropTarget(zones, 175, "a")).toEqual({
      categoryId: "dev", index: 1, lineY: 170,
    });
  });

  it("drops first in a category when held over its header", () => {
    expect(scopedChannelDropTarget(zones, 120, "a")).toEqual({
      categoryId: "dev", index: 0, lineY: 140,
    });
  });

  it("drops last in a category under its last row", () => {
    expect(scopedChannelDropTarget(zones, 199, "a")).toEqual({
      categoryId: "dev", index: 2, lineY: 200,
    });
  });

  it("counts the category's rows without the dragged one", () => {
    expect(scopedChannelDropTarget(zones, 89, "a")).toEqual({
      categoryId: null, index: 1, lineY: 90,
    });
    expect(scopedChannelDropTarget(zones, 40, "a")).toEqual({
      categoryId: null, index: 0, lineY: 60,
    });
  });

  it("takes the nearest category across the gap between two", () => {
    expect(scopedChannelDropTarget(zones, 95, "c")?.categoryId).toBeNull();
    expect(scopedChannelDropTarget(zones, 106, "c")?.categoryId).toBe("dev");
    expect(scopedChannelDropTarget(zones, 400, "c")?.categoryId).toBe("voice");
  });

  it("puts a channel at the end of a folded category, which lights up whole", () => {
    expect(scopedChannelDropTarget(zones, 230, "a")).toEqual({
      categoryId: "voice", index: Number.POSITIVE_INFINITY, lineY: null,
    });
    expect(scopedChannelMoveNeighbors(["x", "y"], "a", Number.POSITIVE_INFINITY)).toEqual({
      afterChannelId: "y", beforeChannelId: null,
    });
  });

  it("drops under the header of an open empty category", () => {
    const empty = [{ categoryId: "new", top: 0, bottom: 30, open: true, rows: [] }];
    expect(scopedChannelDropTarget(empty, 10, "a")).toEqual({
      categoryId: "new", index: 0, lineY: 30,
    });
  });

  it("has no target in a list without categories", () => {
    expect(scopedChannelDropTarget([], 10, "a")).toBeNull();
  });
});
