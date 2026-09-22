import { describe, expect, it } from "vitest";

import {
  scopedChannelMoveDownNeighbors,
  scopedChannelMoveNeighbors,
  scopedChannelMoveToCategoryNeighbors,
  scopedChannelMoveUpNeighbors,
} from "./scopedChannelOrder";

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
