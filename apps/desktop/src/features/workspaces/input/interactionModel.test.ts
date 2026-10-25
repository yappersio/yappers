import { describe, expect, it } from "vitest";
import { insertWindow, projectWorkspace, resizeSplit, setFloatingRect } from "../model/tree";
import type { Workspace, WorkspaceRect } from "../model/types";
import { clampedFloatingRect, droppedWorkspace, gestureProjection, liftedWindowRect, neighboringWindow, type WorkspaceDropTarget } from "./interactionModel";

const bounds: WorkspaceRect = { x: 0, y: 0, width: 1200, height: 800 };
function workspace(): Workspace {
  return { id: "workspace-1", name: "Night shift", root: { id: "root", axis: "x", ratio: .6, a: "a", b: { id: "right", axis: "y", ratio: .5, a: "b", b: "c" } },
    windows: { a: { id: "a", source: { kind: "dm", peerId: "alice" } }, b: { id: "b", source: { kind: "dm", peerId: "bob" } }, c: { id: "c", source: { kind: "dm", peerId: "carol" } } }, floating: {}, focusedId: "a", mode: "dwindle", gaps: true };
}

describe("Workspace pointer transactions", () => {
  it("returns the original tiled arrangement when release has no valid dock target", () => {
    const original = workspace(), root = original.root, windows = original.windows;
    const after = droppedWorkspace(original, "b", null, { x: 250, y: 100, width: 420, height: 320 }, bounds);
    expect(after).toBe(original);
    expect(after.root).toBe(root); expect(after.windows).toBe(windows);
    expect(after.floating).toEqual({});
  });
  it("keeps an explicitly floating pane independently movable on a targetless release", () => {
    const original = setFloatingRect(workspace(), "b", { x: 500, y: 80, width: 420, height: 320 }, bounds);
    const rect = { x: 250, y: 100, width: 420, height: 320 };
    const after = droppedWorkspace(original, "b", null, rect, bounds);
    expect(after.floating.b).toEqual(rect);
    expect(after.root).toBe(original.root); expect(after.windows).toBe(original.windows);
    expect(original.floating.b.x).toBe(500);
  });
  it("docks an outer-edge target as a full-height column with the same neighbor preview", () => {
    const original = workspace(), moving = { x: 700, y: 100, width: 440, height: 360 };
    const next = droppedWorkspace(original, "a", { kind: "outer", edge: "right" }, moving, bounds, 8);
    const settled = projectWorkspace(next, bounds, 8), shown = gestureProjection(next, bounds, 8, { id: "a", rect: moving });
    expect(settled.rects.get("a")!.height).toBe(bounds.height);
    expect(settled.rects.get("a")!.x).toBeGreaterThan(settled.rects.get("b")!.x);
    expect(shown.rects.get("b")).toEqual(settled.rects.get("b"));
    expect(shown.rects.get("c")).toEqual(settled.rects.get("c"));
    expect(original).toEqual(workspace());
  });
  it("ignores stale pane and outer dock targets while moving an explicitly floating pane", () => {
    const original = setFloatingRect(workspace(), "b", { x: 760, y: 100, width: 400, height: 300 }, bounds);
    const before = projectWorkspace(original, bounds, 8), moved = { x: 180, y: 280, width: 400, height: 300 };
    const targets: WorkspaceDropTarget[] = [
      ...(["left", "right", "top", "bottom", "center"] as const).map(edge => ({ kind: "window" as const, windowId: "a", edge })),
      ...(["left", "right", "top", "bottom"] as const).map(edge => ({ kind: "outer" as const, edge })),
    ];
    for (const target of targets) {
      const next = droppedWorkspace(original, "b", target, moved, bounds, 8), settled = projectWorkspace(next, bounds, 8);
      expect(next.floating.b).toEqual(moved);
      expect(next.root).toBe(original.root); expect(next.windows).toBe(original.windows);
      expect(settled.rects.get("a")).toEqual(before.rects.get("a"));
      expect(settled.rects.get("c")).toEqual(before.rects.get("c"));
    }
    expect(original.floating.b).toEqual({ x: 760, y: 100, width: 400, height: 300 });
  });
  it.each([
    { edge: "bottom/right", pointer: { x: 1150, y: 700 } },
    { edge: "top/left", pointer: { x: 8, y: 8 } },
  ])("keeps a transient lift's grip continuous across the $edge stage edge", ({ edge, pointer }) => {
    const original = { x: 0, y: 0, width: 700, height: 800 }, start = { x: 200, y: 18 };
    const result = liftedWindowRect(original, pointer, start, bounds);
    expect(result.width).toBe(440); expect(result.height).toBe(360);
    expect(result.x + start.x / original.width * result.width).toBeCloseTo(pointer.x);
    expect(result.y + start.y).toBe(pointer.y);
    const next = liftedWindowRect(original, { x: pointer.x + 12, y: pointer.y + 15 }, start, bounds);
    expect(next.x - result.x).toBeCloseTo(12); expect(next.y - result.y).toBe(15);
    if (edge === "bottom/right") {
      expect(result.x + result.width).toBeGreaterThan(bounds.width);
      expect(result.y + result.height).toBeGreaterThan(bounds.height);
    } else {
      expect(result.x).toBeLessThan(bounds.x); expect(result.y).toBeLessThan(bounds.y);
    }
  });
  it("still confines persistent floating windows to the stage", () => {
    expect(clampedFloatingRect({ x: 1150, y: 700, width: 440, height: 360 }, bounds)).toEqual({ x: 760, y: 440, width: 440, height: 360 });
    expect(clampedFloatingRect({ x: -20, y: -30, width: 440, height: 360 }, bounds)).toEqual({ x: 0, y: 0, width: 440, height: 360 });
    expect(clampedFloatingRect({ x: -20, y: -30, width: 1500, height: 900 }, bounds)).toEqual(bounds);
  });
  it("produces the same edge-dock arrangement for preview and commit", () => {
    const original = workspace(), moving = { x: 90, y: 70, width: 420, height: 320 };
    const target = { kind: "window" as const, windowId: "b", edge: "right" as const };
    const preview = projectWorkspace(droppedWorkspace(original, "a", target, moving, bounds), bounds, 8);
    const committed = projectWorkspace(droppedWorkspace(original, "a", target, moving, bounds), bounds, 8);
    expect([...preview.rects]).toEqual([...committed.rects]);
    expect(committed.rects.get("a")!.x).toBeGreaterThan(committed.rects.get("b")!.x);
    expect(original.root).toEqual(workspace().root);
  });
  it("swaps by identity rather than moving drafts into another source", () => {
    const original = workspace();
    const after = droppedWorkspace(original, "a", { kind: "window", windowId: "b", edge: "center" }, { x: 10, y: 10, width: 400, height: 300 }, bounds);
    expect(after.windows.a).toBe(original.windows.a);
    expect(projectWorkspace(after, bounds, 8).rects.get("a")).toEqual(projectWorkspace(original, bounds, 8).rects.get("b"));
  });
  it("uses visible geometry for optional keyboard focus", () => {
    const projection = projectWorkspace(workspace(), bounds, 8);
    expect(neighboringWindow(projection, "a", "right")).toBe("b");
    expect(neighboringWindow(projection, "b", "down")).toBe("c");
    expect(neighboringWindow(projection, "a", "left")).toBeNull();
  });
  it("presents swap neighbors in the candidate slots while only the source follows the pointer", () => {
    const original = workspace(), moving = { x: 420, y: 150, width: 440, height: 360 };
    const proposal = droppedWorkspace(original, "a", { kind: "window", windowId: "b", edge: "center" }, moving, bounds);
    const committed = projectWorkspace(proposal, bounds, 8);
    const shown = gestureProjection(proposal, bounds, 8, { id: "a", rect: moving });
    expect(shown.rects.get("a")).toEqual(moving);
    expect(shown.rects.get("b")).toEqual(committed.rects.get("b"));
    expect(shown.rects.get("c")).toEqual(committed.rects.get("c"));
    expect(proposal.floating.a).toBeUndefined();
    const changed = gestureProjection(proposal, bounds, 8, { id: "a", rect: { ...moving, x: 470 } });
    expect(changed.rects.get("b")).toEqual(shown.rects.get("b"));
    expect(changed.rects.get("c")).toEqual(shown.rects.get("c"));
  });
  it("pickup without an intent retains neighboring slots while the source follows", () => {
    const original = workspace(), savedRoot = original.root, before = projectWorkspace(original, bounds, 8);
    const source = before.rects.get("a")!, start = { x: source.x + 140, y: source.y + 20 };
    const moving = liftedWindowRect(source, { x: start.x + 20, y: start.y + 20 }, start, bounds);
    const shown = gestureProjection(original, bounds, 8, { id: "a", rect: moving });
    expect(shown.rects.get("a")).toEqual(moving);
    expect(shown.rects.get("b")).toEqual(before.rects.get("b"));
    expect(shown.rects.get("c")).toEqual(before.rects.get("c"));
    expect(original.root).toBe(savedRoot);
  });
  it("presents resize geometry without mutating the cancel snapshot", () => {
    const original = workspace(), root = original.root, windows = original.windows, saved = structuredClone(original);
    const proposal = resizeSplit(original, "root", .45);
    expect(gestureProjection(proposal, bounds, 8).rects.get("a")).toEqual(projectWorkspace(proposal, bounds, 8).rects.get("a"));
    expect([...gestureProjection(original, bounds, 8).rects]).toEqual([...projectWorkspace(saved, bounds, 8).rects]);
    expect(original.root).toBe(root); expect(original.windows).toBe(windows); expect(original).toEqual(saved);
  });
  it("shows one new source above its candidate without duplicating its model identity", () => {
    const original = workspace(), added = { id: "new", source: { kind: "dm" as const, peerId: "new-peer" } };
    const proposal = insertWindow(original, added, { direction: "bottom", anchorId: "a", bounds, gap: 8 });
    const moving = { x: 400, y: 180, width: 420, height: 320 };
    const shown = gestureProjection(proposal, bounds, 8, { id: added.id, rect: moving });
    expect(shown.visible.filter(id => id === added.id)).toHaveLength(1);
    expect(shown.rects.get(added.id)).toEqual(moving);
    expect(shown.rects.get("a")).toEqual(projectWorkspace(proposal, bounds, 8).rects.get("a"));
    expect(original.windows.new).toBeUndefined();
  });
});
