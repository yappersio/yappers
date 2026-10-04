import { describe, expect, it } from "vitest";
import { createDefaultUiLayout } from "../../state/layout/schema";
import { dropDockEntity } from "../../state/layout/dockDrop";
import { dropMarkerBox, gapDropAt, type DropRect } from "./switcherGap";
const rect = (left: number, right: number, top = 0, bottom = 40): DropRect => ({ left, right, top, bottom });

describe("visible Dock insertion gaps", () => {
  for (const vertical of [false, true]) {
    it(`${vertical ? "vertical" : "horizontal"}: chooses the closest leading/trailing edge and makes midpoint deterministic`, () => {
      const boxes = vertical ? [rect(10, 50, 0, 40), rect(10, 50, 48, 88)] : [rect(0, 40), rect(48, 88)];
      const candidates = [{ value: "a", rect: boxes[0] }, { value: "b", rect: boxes[1] }];
      const point = (axis: number) => vertical ? { x: 30, y: axis } : { x: axis, y: 20 };
      expect(gapDropAt(candidates, point(41), vertical)).toEqual({ kind: "gap", value: "a", side: "after" });
      expect(gapDropAt(candidates, point(47), vertical)).toEqual({ kind: "gap", value: "b", side: "before" });
      expect(gapDropAt(candidates, point(44), vertical)).toEqual({ kind: "gap", value: "b", side: "before" });
    });
  }
  it("rejects a cross-axis miss or a point outside either scroller clip instead of appending", () => {
    const candidates = [{ value: "a", rect: rect(0, 40), clip: rect(0, 90, 0, 30) }, { value: "b", rect: rect(48, 88), clip: rect(0, 90, 0, 30) }];
    expect(gapDropAt(candidates, { x: 44, y: 35 }, false)).toEqual({ kind: "occupied" });
    expect(gapDropAt(candidates, { x: 44, y: -2 }, false)).toEqual({ kind: "occupied" });
    expect(gapDropAt([{ value: "a", rect: rect(0, 40, 10, 50) }, { value: "b", rect: rect(48, 88, 25, 65) }], { x: 44, y: 20 }, false))
      .toEqual({ kind: "occupied" });
  });
  it("cannot use hidden/far or completely clipped items as gap anchors", () => {
    const a = { value: "a", rect: rect(0, 40) };
    expect(gapDropAt([a, { value: "far", rect: rect(48, 88), excluded: true }], { x: 44, y: 20 }, false)).toEqual({ kind: "occupied" });
    expect(gapDropAt([a, { value: "clipped", rect: rect(48, 88), clip: rect(0, 40) }], { x: 44, y: 20 }, false)).toEqual({ kind: "occupied" });
    expect(gapDropAt([a, { value: "hidden", rect: rect(42, 46), excluded: true }, { value: "b", rect: rect(48, 88) }], { x: 44, y: 20 }, false))
      .toEqual({ kind: "occupied" });
  });
  it("keeps genuine empty strip beyond the items distinct from a miss inside an item's span", () => {
    const candidates = [{ value: "a", rect: rect(0, 40) }];
    expect(gapDropAt(candidates, { x: 50, y: 20 }, false)).toEqual({ kind: "empty" });
    expect(gapDropAt(candidates, { x: 20, y: 60 }, false)).toEqual({ kind: "occupied" });
  });
  it("places the actual Dock entity in the gap, without grouping or sending it to the end", () => {
    const document = createDefaultUiLayout("a".repeat(64));
    const a: { kind: "space"; spaceId: string } = { kind: "space", spaceId: "a" };
    const b: typeof a = { kind: "space", spaceId: "b" };
    const source = { kind: "space", spaceId: "source" } as const;
    document.dock.order = [a, b, source];
    const gap = gapDropAt([{ value: a, rect: rect(0, 40) }, { value: b, rect: rect(48, 88) }], { x: 44, y: 20 }, false);
    if (gap.kind !== "gap") throw new Error("Missing insertion gap");
    const next = dropDockEntity(document, source, { kind: "beside", target: gap.value, side: gap.side });
    expect(next.dock.order).toEqual([a, source, b]);
    expect(next.dock.folders).toEqual({});
    expect(next.layoutRevision).toBe(document.layoutRevision + 1);
    const pinned: typeof a = { kind: "space", spaceId: "pinned" };
    document.dock.pinned = [pinned];
    const pinnedGap = gapDropAt([{ value: pinned, rect: rect(0, 40) }, { value: a, rect: rect(48, 88) }], { x: 41, y: 20 }, false);
    if (pinnedGap.kind !== "gap") throw new Error("Missing pinned boundary gap");
    expect(dropDockEntity(document, source, { kind: "beside", target: pinnedGap.value, side: pinnedGap.side })).toBe(document);
  });
  for (const vertical of [false, true]) {
    it(`${vertical ? "vertical" : "horizontal"}: draws before/after wholly outside the owned frame and onto follows its box`, () => {
      const frame = rect(20, 60, 30, 70);
      const before = dropMarkerBox(frame, "before", vertical), after = dropMarkerBox(frame, "after", vertical);
      if (vertical) { expect(before.y + before.height).toBeLessThan(frame.top); expect(after.y).toBeGreaterThan(frame.bottom); }
      else { expect(before.x + before.width).toBeLessThan(frame.left); expect(after.x).toBeGreaterThan(frame.right); }
      expect(dropMarkerBox(frame, "onto", vertical)).toEqual({ x: 20, y: 30, width: 40, height: 40 });
    });
  }
});
