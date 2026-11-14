import { describe, expect, it } from "vitest";

import { createWorkspace } from "../state/persistence";
import { projectWorkspace, resizeCorner } from "./tree";
import { resizeSnapLines, snapEdge } from "./snap";
import type { Workspace, WorkspaceRect } from "./types";

const bounds: WorkspaceRect = { x: 0, y: 0, width: 1200, height: 800 };

/** Two equal columns: a on the left, b on the right, 8 px apart. */
function pair(): Workspace {
  const base = createWorkspace("one", "Night shift");
  return {
    ...base,
    focusedId: "a",
    gaps: true,
    root: { id: "columns", axis: "x", ratio: .5, a: "a", b: "b" },
    windows: {
      a: { id: "a", source: { kind: "dm", peerId: "a" } },
      b: { id: "b", source: { kind: "dm", peerId: "b" } },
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

  it("offers the Canvas's and the other windows' edges, halves and thirds, never the dragged window's", () => {
    const lines = resizeSnapLines(projectWorkspace(pair(), bounds, 8), bounds, new Set(["a"]), { x: 596 });
    // The Canvas's edges, thirds, half and other thirds.
    expect(lines.x).toEqual(expect.arrayContaining([0, 400, 600, 800, 1200]));
    // b's left edge, thirds, half and right edge (the right edge is also the Canvas's).
    expect(lines.x).toEqual(expect.arrayContaining([604, 604 + 596 / 3, 902, 604 + 596 * 2 / 3, 1200]));
    // a's own far edge and the edge the drag starts from are not guides.
    expect(lines.x).not.toContain(596);
    // The same guides exist on y, from the Canvas and both full-height windows.
    expect(lines.y).toEqual(expect.arrayContaining([0, 800, 400, 800 / 3, 800 * 2 / 3]));
  });

  it("snaps a right edge to the Canvas half and lands the resized window there", () => {
    const workspace = pair(), projection = projectWorkspace(workspace, bounds, 8);
    const lines = resizeSnapLines(projection, bounds, new Set(["a"]), { x: 596 });
    const snapped = snapEdge(596 + 5, lines.x);
    expect(snapped).toEqual({ value: 600, guide: 600 });
    const next = projectWorkspace(resizeCorner(workspace, "a", "se", { x: snapped.value - 596, y: 0 }, bounds, 8), bounds, 8);
    expect(next.rects.get("a")!.width).toBeCloseTo(600);
  });

  it("snaps a right edge to the neighbour's half and leaves it there", () => {
    const workspace = pair(), projection = projectWorkspace(workspace, bounds, 8);
    const neighbour = projection.rects.get("b")!;
    const half = neighbour.x + neighbour.width / 2;
    const lines = resizeSnapLines(projection, bounds, new Set(["a"]), { x: 596 });
    const snapped = snapEdge(half - 3, lines.x);
    expect(snapped.guide).toBeCloseTo(half);
    const next = projectWorkspace(resizeCorner(workspace, "a", "se", { x: snapped.value - 596, y: 0 }, bounds, 8), bounds, 8);
    expect(next.rects.get("a")!.x + next.rects.get("a")!.width).toBeCloseTo(half);
  });
});
