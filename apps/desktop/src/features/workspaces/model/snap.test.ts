import { describe, expect, it } from "vitest";

import { createWorkspace } from "../state/persistence";
import { layoutGap, projectWorkspace, resizeCorner, resizeSplit } from "./tree";
import { resizeSnapLines, snapEdge, snapGuidePosition, snapResizeEdge } from "./snap";
import type { Workspace, WorkspaceRect } from "./types";

const bounds: WorkspaceRect = { x: 0, y: 0, width: 1200, height: 800 };
const close = (lines: readonly number[], value: number) => lines.some(line => Math.abs(line - value) < 1e-6);

/** Two columns: a on the left, b on the right, 8 px apart. */
function pair(ratio = .5): Workspace {
  const base = createWorkspace("one", "Night shift");
  return {
    ...base,
    focusedId: "a",
    gaps: true,
    root: { id: "columns", axis: "x", ratio, a: "a", b: "b" },
    windows: {
      a: { id: "a", source: { kind: "dm", peerId: "a" } },
      b: { id: "b", source: { kind: "dm", peerId: "b" } },
    },
  };
}

/** Three columns: a, then b and c, all equal once the outer split reaches a third. */
function trio(): Workspace {
  const base = createWorkspace("one", "Night shift");
  return {
    ...base,
    focusedId: "a",
    gaps: true,
    root: { id: "outer", axis: "x", ratio: .5, a: "a", b: { id: "inner", axis: "x", ratio: .5, a: "b", b: "c" } },
    windows: {
      a: { id: "a", source: { kind: "dm", peerId: "a" } },
      b: { id: "b", source: { kind: "dm", peerId: "b" } },
      c: { id: "c", source: { kind: "dm", peerId: "c" } },
    },
  };
}

/** Two rows of two: the top columns break at 300, the bottom ones at 500. */
function grid(): Workspace {
  const base = createWorkspace("one", "Night shift");
  return {
    ...base,
    focusedId: "a",
    gaps: true,
    root: {
      id: "rows", axis: "y", ratio: .5,
      a: { id: "top", axis: "x", ratio: 300 / 1192, a: "a", b: "b" },
      b: { id: "bottom", axis: "x", ratio: 500 / 1192, a: "c", b: "d" },
    },
    windows: {
      a: { id: "a", source: { kind: "dm", peerId: "a" } },
      b: { id: "b", source: { kind: "dm", peerId: "b" } },
      c: { id: "c", source: { kind: "dm", peerId: "c" } },
      d: { id: "d", source: { kind: "dm", peerId: "d" } },
    },
  };
}

describe("Canvas resize snapping (0.0.1 test #153)", () => {
  it("catches the nearest guide within the snap distance and leaves the rest alone", () => {
    expect(snapEdge(597, [400, 600, 800])).toEqual({ value: 600, guide: 600 });
    expect(snapEdge(603, [600, 604])).toEqual({ value: 604, guide: 604 });
    expect(snapEdge(610, [400, 600, 800])).toEqual({ value: 610, guide: null });
    expect(snapEdge(96, [100], 8)).toEqual({ value: 100, guide: 100 });
    expect(snapEdge(109, [100], 8)).toEqual({ value: 109, guide: null });
  });

  it("builds gap-aware lines for the Canvas and the other windows, typed by the dragged edge", () => {
    const projection = projectWorkspace(pair(), bounds, 8);
    const trailing = resizeSnapLines(projection, bounds, 8, { x: "trailing", y: "trailing" }, new Set(["a"]));
    // The Canvas's equal-column lines: a trailing edge sits one gap before the fraction.
    expect(close(trailing.x, 394.6666666666667)).toBe(true);
    expect(close(trailing.x, 596)).toBe(true);
    expect(close(trailing.x, 797.3333333333334)).toBe(true);
    expect(trailing.x).toContain(1200);
    expect(trailing.x).not.toContain(600);
    expect(trailing.x).not.toContain(604);
    // b's trailing edge, and one gap before b's leading edge.
    expect(close(trailing.x, 1200)).toBe(true);
    expect(close(trailing.x, 596)).toBe(true);
    expect(close(trailing.y, 261.3333333333333)).toBe(true);
    expect(close(trailing.y, 396)).toBe(true);
    expect(close(trailing.y, 530.6666666666666)).toBe(true);
    expect(trailing.y).toContain(800);

    const leading = resizeSnapLines(projection, bounds, 8, { x: "leading", y: "leading" }, new Set(["a"]));
    // A leading edge sits on the fraction line, and on the Canvas's near edge.
    expect(leading.x).toContain(0);
    expect(close(leading.x, 402.6666666666667)).toBe(true);
    expect(close(leading.x, 604)).toBe(true);
    expect(close(leading.x, 805.3333333333334)).toBe(true);
    expect(leading.x).not.toContain(596);
    expect(leading.x).not.toContain(600);
    // b's leading edge, and one gap past b's trailing edge.
    expect(close(leading.x, 604)).toBe(true);
    expect(close(leading.x, 1208)).toBe(true);
  });

  it("snaps a split to equal columns across the 8 px gap, not to the raw half", () => {
    const workspace = pair(.4), projection = projectWorkspace(workspace, bounds, 8);
    const split = projection.splits.find(candidate => candidate.id === "columns")!;
    const lines = resizeSnapLines(projection, bounds, 8, { x: "trailing" }, new Set());
    expect(close(lines.x, 596)).toBe(true);
    expect(lines.x.some(line => Math.abs(line - 600) <= .5)).toBe(false);
    const snapped = snapResizeEdge(601, lines.x, split.rect.x + split.cut, false);
    expect(snapped.value).toBeCloseTo(596);
    const next = projectWorkspace(resizeSplit(workspace, split.id, (snapped.value - split.rect.x) / split.span), bounds, 8);
    expect(next.rects.get("a")!.width).toBeCloseTo(596);
    expect(next.rects.get("b")!.width).toBeCloseTo(596);
  });

  it("lands three equal columns on the Canvas thirds", () => {
    const workspace = trio(), projection = projectWorkspace(workspace, bounds, 8);
    const split = projection.splits.find(candidate => candidate.id === "outer")!;
    const lines = resizeSnapLines(projection, bounds, 8, { x: "trailing" }, new Set());
    const snapped = snapResizeEdge(396, lines.x, split.rect.x + split.cut, false);
    const third = (bounds.width - 16) / 3;
    expect(snapped.value).toBeCloseTo(third);
    const next = projectWorkspace(resizeSplit(workspace, split.id, (snapped.value - split.rect.x) / split.span), bounds, 8);
    for (const id of ["a", "b", "c"]) expect(next.rects.get(id)!.width).toBeCloseTo(third);
  });

  it("keeps a 1-4 px drag near the start edge moving with the pointer, never jumping to a line", () => {
    const workspace = pair(), projection = projectWorkspace(workspace, bounds, 8);
    const split = projection.splits.find(candidate => candidate.id === "columns")!;
    const start = split.rect.x + split.cut;
    const lines = resizeSnapLines(projection, bounds, 8, { x: "trailing" }, new Set());
    for (const delta of [1, 2, 3, 4, -1, -2, -3, -4]) {
      const snapped = snapResizeEdge(start + delta, lines.x, start, false);
      expect(snapped.value).toBe(start + delta);
      expect(snapped.guide).toBeNull();
      expect(snapped.released).toBe(false);
      const next = projectWorkspace(resizeSplit(workspace, split.id, (snapped.value - split.rect.x) / split.span), bounds, 8);
      expect(next.splits.find(candidate => candidate.id === "columns")!.cut).toBeCloseTo(start + delta);
    }
  });

  it("aligns a trailing edge with another window's trailing edge and one gap before its leading edge", () => {
    const workspace = grid(), projection = projectWorkspace(workspace, bounds, 8);
    const a = projection.rects.get("a")!, c = projection.rects.get("c")!, d = projection.rects.get("d")!;
    const lines = resizeSnapLines(projection, bounds, 8, { x: "trailing" }, new Set(["a"]));
    // c's trailing edge and d's leading edge minus the gap are the same boundary.
    expect(close(lines.x, c.x + c.width)).toBe(true);
    expect(close(lines.x, d.x - 8)).toBe(true);
    const snapped = snapResizeEdge(503, lines.x, a.x + a.width, false);
    expect(snapped.value).toBeCloseTo(500);
    const next = projectWorkspace(resizeCorner(workspace, "a", "se", { x: snapped.value - (a.x + a.width), y: 0 }, bounds, 8), bounds, 8);
    expect(next.rects.get("a")!.x + next.rects.get("a")!.width).toBeCloseTo(c.x + c.width);
    expect(next.rects.get("d")!.x).toBeCloseTo(c.x + c.width + 8);
  });

  it("offers the start line again once the drag has left the snap distance", () => {
    const projection = projectWorkspace(pair(), bounds, 8);
    const split = projection.splits.find(candidate => candidate.id === "columns")!;
    const start = split.rect.x + split.cut;
    const lines = resizeSnapLines(projection, bounds, 8, { x: "trailing" }, new Set());
    expect(close(lines.x, start)).toBe(true);
    const away = snapResizeEdge(start + 9, lines.x, start, false);
    expect(away.released).toBe(true);
    expect(away.guide).toBeNull();
    const back = snapResizeEdge(start + 4, lines.x, start, away.released);
    expect(back.value).toBeCloseTo(start);
    expect(back.guide).toBeCloseTo(start);
  });

  it("uses the real 1 px layout gap when gaps are off", () => {
    const workspace = { ...pair(), gaps: false }, projection = projectWorkspace(workspace, bounds, 8);
    const split = projection.splits.find(candidate => candidate.id === "columns")!;
    const gap = layoutGap(workspace.gaps, 8);
    expect(gap).toBe(1);
    const trailing = resizeSnapLines(projection, bounds, gap, { x: "trailing", y: "trailing" }, new Set());
    const leading = resizeSnapLines(projection, bounds, gap, { x: "leading" }, new Set());
    // The layout's own split edge, one real gap below the raw half, not the 8 px Canvas gap.
    expect(split.cut).toBeCloseTo(599.5);
    expect(close(trailing.x, 599.5)).toBe(true);
    expect(close(leading.x, 600.5)).toBe(true);
    expect(trailing.x).not.toContain(596);
    expect(leading.x).not.toContain(604);
    const next = projectWorkspace(resizeSplit(workspace, split.id, .5), bounds, 8);
    expect(next.rects.get("a")!.width).toBeCloseTo(599.5);
    expect(next.rects.get("b")!.width).toBeCloseTo(599.5);
    // With no gap at all, the leading and trailing forms meet on the raw lines.
    expect(close(resizeSnapLines(projection, bounds, 0, { x: "trailing" }, new Set()).x, 600)).toBe(true);
    expect(close(resizeSnapLines(projection, bounds, 0, { x: "leading" }, new Set()).x, 600)).toBe(true);
  });

  it("draws a trailing guide in the gap centre and a leading guide one half-gap before the edge", () => {
    expect(snapGuidePosition(596, "trailing", 0, 1200, 8)).toBe(600);
    expect(snapGuidePosition(604, "leading", 0, 1200, 8)).toBe(600);
    expect(snapGuidePosition(1200, "trailing", 0, 1200, 8)).toBe(1200);
    expect(snapGuidePosition(0, "leading", 0, 1200, 8)).toBe(0);
    expect(snapGuidePosition(599.5, "trailing", 0, 1200, 1)).toBe(600);
    expect(snapGuidePosition(600.5, "leading", 0, 1200, 1)).toBe(600);
  });
});
