import { describe, expect, it } from "vitest";

import { workspaceEdges } from "./workspaceSeams";

describe("Canvas pane seams", () => {
  it("draws one seam in the gap and hides the two facing sides", () => {
    const rects = new Map([
      ["left", { x: 0, y: 0, width: 100, height: 80 }],
      ["right", { x: 104, y: 0, width: 96, height: 80 }],
    ]);
    const edges = workspaceEdges(rects, new Set(), 4, "left");
    expect(edges.seams).toEqual([
      { axis: "x", x: 102, y: 0, length: 80, focused: true },
    ]);
    expect([...edges.hidden.get("left")!]).toEqual(["right"]);
    expect([...edges.hidden.get("right")!]).toEqual(["left"]);
  });

  it("keeps the focused colour on the seam when either neighbour owns it", () => {
    const rects = new Map([
      ["top", { x: 0, y: 0, width: 100, height: 80 }],
      ["bottom", { x: 0, y: 84, width: 100, height: 80 }],
    ]);
    expect(workspaceEdges(rects, new Set(), 4, "bottom").seams).toEqual([
      { axis: "y", x: 0, y: 82, length: 100, focused: true },
    ]);
    expect(workspaceEdges(rects, new Set(), 4, null).seams[0]?.focused).toBe(false);
  });

  it("takes no seam from a floating window", () => {
    const rects = new Map([
      ["tiled", { x: 0, y: 0, width: 100, height: 80 }],
      ["floating", { x: 104, y: 0, width: 60, height: 60 }],
    ]);
    const edges = workspaceEdges(rects, new Set(["floating"]), 4, "tiled");
    expect(edges.seams).toEqual([]);
    expect([...edges.hidden.get("tiled")!]).toEqual([]);
  });
});
