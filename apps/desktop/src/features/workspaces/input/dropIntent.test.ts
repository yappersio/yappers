import { describe, expect, it } from "vitest";
import type { WorkspaceProjection, WorkspaceRect } from "../model/types";
import { resolveWorkspaceDropIntent } from "./dropIntent";

const bounds: WorkspaceRect = { x: 0, y: 0, width: 1000, height: 800 };
const pane: WorkspaceRect = { x: 100, y: 100, width: 400, height: 500 };
const projection = (rows: Array<[string, WorkspaceRect]>): WorkspaceProjection => ({ rects: new Map(rows), splits: [], visible: rows.map(([id]) => id), parked: [] });
const single = () => projection([["left", pane]]);

describe("guided Workspace drop intent", () => {
  it("maps the lower body to bottom instead of a nearer normalized side", () => {
    const intent = resolveWorkspaceDropIntent({ x: pane.x + pane.width * .2, y: pane.y + pane.height * .65 }, single(), "moving", {}, bounds);
    expect(intent?.target).toEqual({ kind: "window", windowId: "left", edge: "bottom" });
    expect(intent?.anchorRect).toEqual(pane);
    expect(intent!.zoneRect.y).toBe(pane.y + pane.height / 2);
  });
  it("gives full-width terminal strips priority over a corner's side band", () => {
    expect(resolveWorkspaceDropIntent({ x: 102, y: 112 }, single(), "moving", {}, bounds)?.target).toEqual({ kind: "window", windowId: "left", edge: "top" });
    expect(resolveWorkspaceDropIntent({ x: 102, y: 590 }, single(), "moving", {}, bounds)?.target).toEqual({ kind: "window", windowId: "left", edge: "bottom" });
  });
  it("acquires an anchor from the currently displayed rectangle", () => {
    const current = { x: 550, y: 210, width: 300, height: 300 };
    const intent = resolveWorkspaceDropIntent({ x: 650, y: 430 }, projection([["left", current]]), "moving", {}, bounds);
    expect(intent?.anchorRect).toEqual(current);
    expect(intent?.target).toEqual({ kind: "window", windowId: "left", edge: "bottom" });
    expect(resolveWorkspaceDropIntent({ x: 200, y: 425 }, projection([["left", current]]), "moving", {}, bounds)).toBeNull();
  });
  it("keeps the visible engaged anchor when the preview shrinks its real pane", () => {
    const point = { x: 200, y: 470 }, previous = resolveWorkspaceDropIntent(point, single(), "moving", {}, bounds);
    const changed = projection([["left", { ...pane, height: 240 }]]);
    const retained = resolveWorkspaceDropIntent(point, changed, "moving", {}, bounds, previous);
    expect(retained?.target).toEqual(previous?.target);
    expect(retained?.anchorRect).toEqual(pane);
    expect(resolveWorkspaceDropIntent(point, changed, "moving", {}, bounds)).toBeNull();
  });
  it("uses an eight-pixel exit margin between broad top and bottom regions", () => {
    const top = resolveWorkspaceDropIntent({ x: 200, y: 340 }, single(), "moving", {}, bounds);
    expect(top?.target.edge).toBe("top");
    expect(resolveWorkspaceDropIntent({ x: 200, y: 354 }, single(), "moving", {}, bounds, top)?.target.edge).toBe("top");
    expect(resolveWorkspaceDropIntent({ x: 200, y: 360 }, single(), "moving", {}, bounds, top)?.target.edge).toBe("bottom");
  });
  it("makes center Swap an explicit 64 by 48 cell instead of a large traversal zone", () => {
    const top = resolveWorkspaceDropIntent({ x: 200, y: 340 }, single(), "moving", {}, bounds);
    const center = resolveWorkspaceDropIntent({ x: 300, y: 350 }, single(), "moving", {}, bounds, top);
    expect(center?.target.edge).toBe("center");
    expect(center?.zoneRect).toEqual({ x: 268, y: 326, width: 64, height: 48 });
    expect(resolveWorkspaceDropIntent({ x: 200, y: 350 }, single(), "moving", {}, bounds)?.target.edge).toBe("bottom");
  });
  it("acquires the nearest above or below block through its expanded gap", () => {
    const rows = projection([["above", { x: 100, y: 100, width: 400, height: 200 }], ["below", { x: 100, y: 308, width: 400, height: 200 }]]);
    expect(resolveWorkspaceDropIntent({ x: 220, y: 302 }, rows, "moving", {}, bounds)?.target).toEqual({ kind: "window", windowId: "above", edge: "bottom" });
    expect(resolveWorkspaceDropIntent({ x: 220, y: 306 }, rows, "moving", {}, bounds)?.target).toEqual({ kind: "window", windowId: "below", edge: "top" });
  });
  it("clears a sticky anchor that disappears and reacquires after leaving the old anchor", () => {
    const previous = resolveWorkspaceDropIntent({ x: 200, y: 470 }, single(), "moving", {}, bounds);
    expect(resolveWorkspaceDropIntent({ x: 200, y: 470 }, projection([]), "moving", {}, bounds, previous)).toBeNull();
    const second = { x: 650, y: 100, width: 300, height: 500 };
    expect(resolveWorkspaceDropIntent({ x: 750, y: 440 }, projection([["left", pane], ["second", second]]), "moving", {}, bounds, previous)?.target).toEqual({ kind: "window", windowId: "second", edge: "bottom" });
  });
  it("never docks a floating source over panes, gaps, blank space or stage edges, even with a previous intent", () => {
    const floating = { moving: { x: 600, y: 200, width: 300, height: 240 } };
    const rows = projection([["left", pane], ["below", { x: 100, y: 608, width: 400, height: 160 }]]);
    const previousPane = resolveWorkspaceDropIntent({ x: 200, y: 470 }, rows, "moving", {}, bounds);
    const previousOuter = resolveWorkspaceDropIntent({ x: 996, y: 350 }, rows, "moving", {}, bounds);
    expect(previousPane?.target.kind).toBe("window"); expect(previousOuter?.target.kind).toBe("outer");
    const points = [
      { x: 200, y: 112 }, { x: 200, y: 180 }, { x: 200, y: 510 }, { x: 200, y: 590 },
      { x: 112, y: 350 }, { x: 488, y: 350 }, { x: 300, y: 350 },
      { x: 200, y: 604 }, { x: 700, y: 400 },
      { x: 4, y: 350 }, { x: 996, y: 350 }, { x: 300, y: 4 }, { x: 300, y: 796 }, { x: 1004, y: 350 },
    ];
    for (const previous of [null, previousPane, previousOuter]) for (const point of points) {
      expect(resolveWorkspaceDropIntent(point, rows, "moving", floating, bounds, previous)).toBeNull();
    }
  });
  it("ignores floating targets and their stale guides while preserving tiled target acquisition", () => {
    const second = { x: 650, y: 100, width: 300, height: 500 };
    const rows = projection([["left", pane], ["right", second]]);
    const previous = resolveWorkspaceDropIntent({ x: 200, y: 470 }, rows, "moving", {}, bounds);
    const floating = { left: pane };
    expect(resolveWorkspaceDropIntent({ x: 200, y: 470 }, rows, "moving", floating, bounds, previous)).toBeNull();
    expect(resolveWorkspaceDropIntent({ x: 750, y: 440 }, rows, "moving", floating, bounds, previous)?.target).toEqual({ kind: "window", windowId: "right", edge: "bottom" });
  });
  it("uses the narrow stage edge and actual outside gutter before pane guides", () => {
    expect(resolveWorkspaceDropIntent({ x: 1004, y: 350 }, single(), "moving", {}, bounds)?.target).toEqual({ kind: "outer", edge: "right" });
    expect(resolveWorkspaceDropIntent({ x: 1014, y: 350 }, single(), "moving", {}, bounds, null, 20)?.target.edge).toBe("right");
    expect(resolveWorkspaceDropIntent({ x: 1021, y: 350 }, single(), "moving", {}, bounds, null, 20)).toBeNull();
    const full = projection([["left", { x: 0, y: 0, width: 1000, height: 800 }]]);
    expect(resolveWorkspaceDropIntent({ x: 300, y: 788 }, full, "moving", {}, bounds)?.target).toEqual({ kind: "window", windowId: "left", edge: "bottom" });
    expect(resolveWorkspaceDropIntent({ x: 300, y: 796 }, full, "moving", {}, bounds)?.target).toEqual({ kind: "outer", edge: "bottom" });
  });
  it("does not infer an outer dock from blank space inside the stage", () => {
    const rows = projection([["left", { x: 0, y: 0, width: 400, height: 800 }]]), point = { x: 700, y: 400 };
    expect(resolveWorkspaceDropIntent(point, rows, "moving", {}, bounds)).toBeNull();
  });
  it("bounds cells inside small frames and ignores collapsed or moving frames", () => {
    const small = { x: 100, y: 100, width: 40, height: 40 };
    const result = resolveWorkspaceDropIntent({ x: 120, y: 120 }, projection([["small", small]]), "moving", {}, bounds);
    expect(result?.target.edge).toBe("center");
    expect(result!.zoneRect.width).toBeLessThanOrEqual(small.width);
    expect(result!.zoneRect.height).toBeLessThanOrEqual(small.height);
    expect(resolveWorkspaceDropIntent({ x: 120, y: 120 }, projection([["moving", small], ["collapsed", { ...small, width: 0 }]]), "moving", {}, bounds)).toBeNull();
    expect(resolveWorkspaceDropIntent({ x: 0, y: 0 }, projection([]), "moving", {}, { ...bounds, width: 0 })).toBeNull();
  });
});
