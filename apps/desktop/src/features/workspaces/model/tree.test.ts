import { describe, expect, it } from "vitest";
import { createWorkspace } from "../state/persistence";
import { alignedWidthBoundary, applyPreset, chooseInsertAxis, cornerBoundaries, dockWindow, findSplit, insertWindow, leaves, promoteWindow, projectWorkspace, removeWindow, resizeCorner, resizeSplit, restorePromotion, setFloatingRect, swapWindows, toggleFloating, workspaceInvariant } from "./tree";
import { rectangleTree } from "./rectangleTree";
import type { Workspace, WorkspaceRect } from "./types";

const bounds: WorkspaceRect = { x: 0, y: 0, width: 1200, height: 800 };
const add = (workspace: Workspace, id: string) => insertWindow(workspace, { id, source: { kind: "dm", peerId: id } }, { bounds });
function example(count = 3): Workspace {
  let workspace = createWorkspace("one", "Night shift");
  for (let i = 0; i < count; i++) workspace = add(workspace, String(i));
  return applyPreset(workspace, "master", bounds, 8);
}
function alignedGrid(): Workspace {
  return { ...createWorkspace("grid", "Grid"), focusedId: "a",
    root: { id: "columns", axis: "x", ratio: .5,
      a: { id: "left-rows", axis: "y", ratio: .5, a: "a", b: "b" },
      b: { id: "right-rows", axis: "y", ratio: .5, a: "c", b: "d" } },
    windows: Object.fromEntries(["a", "b", "c", "d"].map(id => [id, { id, source: { kind: "dm" as const, peerId: id } }])) };
}
describe("Workspace tree transactions", () => {
  it("focuses the resized tiled window without restoring or mutating the previous focus", () => {
    const original = { ...alignedGrid(), focusedId: "b" };
    const root = original.root;
    const resized = resizeCorner(original, "a", "se", { x: 60, y: 0 }, bounds, 8);
    expect(resized.focusedId).toBe("a");
    expect(original.focusedId).toBe("b");
    expect(original.root).toBe(root);
    expect(resized.windows).toBe(original.windows);
  });
  it("resizes only an aligned top-row pair and preserves both bottom rectangles", () => {
    const original = alignedGrid(), saved = structuredClone(original);
    const before = projectWorkspace(original, bounds, 8);
    const resized = resizeCorner(original, "a", "se", { x: 80, y: 0 }, bounds, 8);
    const after = projectWorkspace(resized, bounds, 8);
    expect(after.rects.get("b")).toEqual(before.rects.get("b"));
    expect(after.rects.get("d")).toEqual(before.rects.get("d"));
    expect(after.rects.get("a")!.width).toBeCloseTo(before.rects.get("a")!.width + 80);
    expect(after.rects.get("c")!.x).toBeCloseTo(before.rects.get("c")!.x + 80);
    expect(after.rects.get("c")!.width).toBeCloseTo(before.rects.get("c")!.width - 80);
    expect(workspaceInvariant(resized)).toBe(true);
    expect(original).toEqual(saved);
    for (const id of Object.keys(original.windows)) expect(resized.windows[id]).toBe(original.windows[id]);
  });
  it("resizes the bottom row independently from either side of its shared edge", () => {
    const original = alignedGrid(), before = projectWorkspace(original, bounds, 8);
    const fromLeft = projectWorkspace(resizeCorner(original, "b", "ne", { x: -70, y: 0 }, bounds, 8), bounds, 8);
    const fromRight = projectWorkspace(resizeCorner(original, "d", "nw", { x: -70, y: 0 }, bounds, 8), bounds, 8);
    for (const id of ["a", "c"]) {
      expect(fromLeft.rects.get(id)).toEqual(before.rects.get(id));
      expect(fromRight.rects.get(id)).toEqual(before.rects.get(id));
    }
    expect(fromLeft.rects.get("b")!.width).toBeCloseTo(before.rects.get("b")!.width - 70);
    expect(fromRight.rects.get("b")).toEqual(fromLeft.rects.get("b"));
    expect(fromRight.rects.get("d")).toEqual(fromLeft.rects.get("d"));
  });
  it("clamps local pair width at either minimum and preserves the cancel snapshot", () => {
    const original = alignedGrid(), root = original.root, before = projectWorkspace(original, bounds, 8);
    expect(alignedWidthBoundary(original, "a", "right", bounds, 8)?.neighborId).toBe("c");
    for (const x of [-10_000, 10_000]) {
      const next = resizeCorner(original, "a", "se", { x, y: 0 }, bounds, 8), after = projectWorkspace(next, bounds, 8);
      expect(Math.min(after.rects.get("a")!.width, after.rects.get("c")!.width)).toBeCloseTo(240);
      expect(after.rects.get("c")!.x).toBeCloseTo(after.rects.get("a")!.width + 8);
      expect(after.rects.get("c")!.x + after.rects.get("c")!.width).toBeCloseTo(bounds.width);
      expect(after.rects.get("b")).toEqual(before.rects.get("b"));
      expect(after.rects.get("d")).toEqual(before.rects.get("d"));
      expect(workspaceInvariant(next)).toBe(true);
    }
    expect(original.root).toBe(root);
    expect(projectWorkspace(original, bounds, 8)).toEqual(before);
  });
  it("retains an honest shared-column resize at a full-height T-junction", () => {
    const original = example(), before = projectWorkspace(original, bounds, 8);
    expect(alignedWidthBoundary(original, "1", "left", bounds, 8)).toBeNull();
    const after = projectWorkspace(resizeCorner(original, "1", "sw", { x: 40, y: 0 }, bounds, 8), bounds, 8);
    expect(after.rects.get("0")!.width).toBeCloseTo(before.rects.get("0")!.width + 40);
    expect(after.rects.get("1")!.width).toBeCloseTo(before.rects.get("1")!.width - 40);
    expect(after.rects.get("2")!.width).toBeCloseTo(before.rects.get("2")!.width - 40);
    expect(after.rects.get("1")!.height).toBe(before.rects.get("1")!.height);
  });
  it("rejects a non-slicing rectangular packing instead of moving unrelated panes", () => {
    const windmill = new Map<string, WorkspaceRect>([
      ["a", { x: 0, y: 0, width: 200, height: 100 }], ["b", { x: 200, y: 0, width: 100, height: 200 }],
      ["c", { x: 100, y: 200, width: 200, height: 100 }], ["d", { x: 0, y: 100, width: 100, height: 200 }],
      ["e", { x: 100, y: 100, width: 100, height: 100 }],
    ]);
    expect(rectangleTree(windmill, { x: 0, y: 0, width: 300, height: 300 }, 0)).toBeNull();
  });
  it("docks a moved pane as a full-height outer column and can resize it afterward", () => {
    const compact = { ...bounds, width: 816, height: 562.4 };
    const original = insertWindow(example(), { id: "mert", source: { kind: "dm", peerId: "mert" } }, { direction: "bottom", anchorId: "1", bounds: compact, gap: 8 });
    const right = dockWindow(original, "0", "right", compact, 8);
    const rightProjection = projectWorkspace(right, compact, 8);
    expect(rightProjection.parked).toEqual([]);
    expect(rightProjection.rects.get("0")!.height).toBe(compact.height);
    expect(rightProjection.rects.get("0")!.x).toBeGreaterThan(rightProjection.rects.get("1")!.x);
    const left = dockWindow(right, "0", "left", compact, 8);
    const beforeResize = projectWorkspace(left, compact, 8).rects.get("0")!;
    expect(beforeResize.x).toBe(0); expect(beforeResize.height).toBe(compact.height);
    const resized = resizeCorner(left, "0", "se", { x: -60, y: 0 }, compact, 8);
    const afterResize = projectWorkspace(resized, compact, 8);
    expect(afterResize.parked).toEqual([]);
    expect(afterResize.rects.get("0")!.width).toBeCloseTo(beforeResize.width - 60);
    expect(workspaceInvariant(resized)).toBe(true);
    for (const id of Object.keys(original.windows)) expect(resized.windows[id]).toBe(original.windows[id]);
  });
  it("can shrink a row below the preferred height without the solver restoring it", () => {
    const original = example();
    const before = projectWorkspace(original, bounds, 8).rects.get("1")!;
    const resized = resizeCorner(original, "1", "se", { x: 0, y: 180 - before.height }, bounds, 8);
    expect(projectWorkspace(resized, bounds, 8).rects.get("1")!.height).toBeCloseTo(180);
    expect(projectWorkspace(resized, bounds, 8).parked).toEqual([]);
  });
  it("inserts below a row within its column and redistributes that column without moving its neighbor", () => {
    const compact = { ...bounds, width: 816, height: 562.4 };
    const original = example();
    const before = projectWorkspace(original, compact, 8);
    const next = insertWindow(original, { id: "mert", source: { kind: "dm", peerId: "mert" } }, { direction: "bottom", anchorId: "1", bounds: compact, gap: 8 });
    const after = projectWorkspace(next, compact, 8);
    expect(after.parked).toEqual([]);
    expect(after.rects.get("0")).toEqual(before.rects.get("0"));
    const first = after.rects.get("1")!, added = after.rects.get("mert")!, last = after.rects.get("2")!;
    expect(added.x).toBe(first.x); expect(last.x).toBe(first.x);
    expect(added.y).toBeCloseTo(first.y + first.height + 8);
    expect(last.y).toBeCloseTo(added.y + added.height + 8);
    expect(first.height).toBeCloseTo(added.height); expect(last.height).toBeCloseTo(added.height);
    expect(last.y + last.height).toBeCloseTo(compact.height);
  });
  it("keeps the right-hand stack visible when Open beside can fit three compact columns", () => {
    const compact = { ...bounds, width: 816, height: 562.4 };
    const original = example();
    if (typeof original.root === "string" || original.root === null) throw new Error("Expected master fixture");
    const rightStack = original.root.b;
    const next = insertWindow(original, { id: "mert", source: { kind: "dm", peerId: "mert" } }, { direction: "horizontal", anchorId: "0", bounds: compact, gap: 8 });
    const projection = projectWorkspace(next, compact, 8);
    expect(projection.parked).toEqual([]);
    expect(projection.visible).toEqual(["0", "mert", "1", "2"]);
    if (typeof next.root === "string" || next.root === null) throw new Error("Expected split fixture");
    expect(typeof rightStack !== "string" && findSplit(next.root, rightStack.id)).toBe(rightStack);
    const general = projection.rects.get("0")!, mert = projection.rects.get("mert")!, aiko = projection.rects.get("1")!, lounge = projection.rects.get("2")!;
    expect(mert.x).toBeCloseTo(general.x + general.width + 8);
    expect(aiko.x).toBeCloseTo(mert.x + mert.width + 8);
    expect(lounge.x).toBe(aiko.x);
    expect(lounge.width).toBe(aiko.width);
    expect(lounge.y).toBeCloseTo(aiko.y + aiko.height + 8);
    for (const rect of projection.rects.values()) {
      expect(rect.width).toBeGreaterThanOrEqual(240);
      expect(rect.x + rect.width).toBeLessThanOrEqual(compact.width);
    }
  });
  it("keeps compact split constraints consistent with corner previews and commits", () => {
    const compact = { ...bounds, width: 816, height: 562.4 };
    const workspace = insertWindow(example(), { id: "mert", source: { kind: "dm", peerId: "mert" } }, { direction: "horizontal", anchorId: "0", bounds: compact, gap: 8 });
    const before = projectWorkspace(workspace, compact, 8);
    const preview = resizeCorner(workspace, "1", "sw", { x: 20, y: 20 }, compact, 8);
    const committed = resizeCorner(workspace, "1", "sw", { x: 20, y: 20 }, compact, 8);
    const after = projectWorkspace(committed, compact, 8);
    expect(after).toEqual(projectWorkspace(preview, compact, 8));
    expect(after.parked).toEqual([]);
    expect(after.rects.get("1")!.x).toBeCloseTo(before.rects.get("1")!.x + 20);
    expect(after.rects.get("1")!.width).toBeCloseTo(before.rects.get("1")!.width - 20);
    expect(after.rects.get("1")!.height).toBeCloseTo(before.rects.get("1")!.height + 20);
  });
  it("uses preferred widths when available and parks only below the compact floor", () => {
    const workspace = insertWindow(example(), { id: "mert", source: { kind: "dm", peerId: "mert" } }, { direction: "horizontal", anchorId: "0", bounds, gap: 8 });
    const wide = projectWorkspace(workspace, { ...bounds, width: 900 }, 8);
    expect(wide.parked).toEqual([]);
    for (const rect of wide.rects.values()) expect(rect.width).toBeGreaterThanOrEqual(280);
    const atFloor = projectWorkspace(workspace, { ...bounds, width: 736 }, 8);
    expect(atFloor.parked).toEqual([]);
    for (const rect of atFloor.rects.values()) expect(rect.width).toBeGreaterThanOrEqual(240);
    expect(projectWorkspace(workspace, { ...bounds, width: 735 }, 8).parked.length).toBeGreaterThan(0);
  });
  it("preserves an explicit horizontal insert in a narrow region and parks overflow", () => {
    const narrow = { ...bounds, width: 400 };
    const first = insertWindow(createWorkspace("one", "Work"), { id: "a", source: { kind: "dm", peerId: "a" } }, { bounds: narrow });
    const next = insertWindow(first, { id: "b", source: { kind: "dm", peerId: "b" } }, { direction: "horizontal", bounds: narrow });
    expect(typeof next.root === "object" && next.root?.axis).toBe("x");
    expect(projectWorkspace(next, narrow, 8).parked).toEqual(["a"]);
    expect(leaves(next.root)).toEqual(["a", "b"]);
  });
  it("keeps visible split and corner handles connected to stored boundaries when a middle column parks", () => {
    const original = { ...applyPreset(example(), "columns", bounds, 8), focusedId: "2" };
    const compact = { ...bounds, width: 600 }, before = projectWorkspace(original, compact, 8);
    expect(before.parked).toEqual(["1"]);
    expect(before.visible).toEqual(["0", "2"]);
    expect(before.splits).toHaveLength(1);
    const boundary = before.splits[0];
    expect(findSplit(original.root, boundary.id)).not.toBeNull();
    expect(cornerBoundaries(original, "2", "sw", compact, 8)).toEqual([boundary]);

    const seam = resizeSplit(original, boundary.id, .5);
    expect(projectWorkspace(seam, compact, 8).rects.get("0")!.width).toBeCloseTo(296);
    const corner = resizeCorner(original, "2", "sw", { x: 40, y: 0 }, compact, 8);
    const after = projectWorkspace(corner, compact, 8);
    expect(after.rects.get("0")!.width).toBeCloseTo(before.rects.get("0")!.width + 40);
    expect(after.visible).toEqual(before.visible);
    expect(leaves(corner.root)).toEqual(["0", "1", "2"]);
    expect(projectWorkspace(original, compact, 8)).toEqual(before);
  });
  it("preserves an explicit vertical insert in a short region and parks overflow", () => {
    const short = { ...bounds, height: 300 };
    const first = insertWindow(createWorkspace("one", "Work"), { id: "a", source: { kind: "dm", peerId: "a" } }, { bounds: short });
    const next = insertWindow(first, { id: "b", source: { kind: "dm", peerId: "b" } }, { direction: "vertical", bounds: short });
    expect(typeof next.root === "object" && next.root?.axis).toBe("y");
    expect(projectWorkspace(next, short, 8).parked).toEqual(["a"]);
  });
  it("uses the alternate feasible axis only for automatic insertion", () => {
    const rect = { ...bounds, width: 500, height: 480 };
    expect(chooseInsertAxis(rect, "auto", 8)).toBe("y");
    expect(chooseInsertAxis(rect, "horizontal", 8)).toBe("x");
    expect(chooseInsertAxis(rect, "vertical", 8)).toBe("y");
  });
  it("keeps unique membership through insert, float, swap, dock and close", () => {
    let workspace = example();
    workspace = toggleFloating(workspace, "1", bounds);
    expect(leaves(workspace.root)).not.toContain("1");
    workspace = swapWindows(workspace, "1", "0");
    expect(workspace.windows["1"].source).toEqual({ kind: "dm", peerId: "1" });
    expect(workspace.floating["0"]).toBeDefined();
    workspace = toggleFloating(workspace, "0", bounds);
    workspace = removeWindow(workspace, "2");
    expect(workspaceInvariant(workspace)).toBe(true);
    expect(new Set(leaves(workspace.root))).toEqual(new Set(["0", "1"]));
  });
  it("refuses a thirteenth window atomically", () => {
    const workspace = example(12);
    expect(add(workspace, "excess")).toBe(workspace);
    expect(Object.keys(workspace.windows)).toHaveLength(12);
  });
  it("parks presentation without deleting the desired layout and retains focus", () => {
    const workspace = { ...example(8), focusedId: "7" };
    const root = workspace.root;
    const projection = projectWorkspace(workspace, { ...bounds, width: 590, height: 460 }, 8);
    expect(projection.parked.length).toBeGreaterThan(0);
    expect(projection.visible).toContain("7");
    expect(leaves(workspace.root)).toHaveLength(8);
    expect(workspace.root).toBe(root);
    for (const rect of projection.rects.values()) { expect(rect.width).toBeGreaterThanOrEqual(240); expect(rect.height).toBeGreaterThanOrEqual(160); }
  });
  it("explicit side insertion has the same geometry in a preview and commit", () => {
    const before = example();
    const options = { direction: "left" as const, anchorId: "1", bounds, gap: 8 };
    const preview = insertWindow(before, before.windows["0"], options);
    const committed = insertWindow(before, before.windows["0"], options);
    expect(projectWorkspace(preview, bounds, 8)).toEqual(projectWorkspace(committed, bounds, 8));
    expect(workspaceInvariant(committed)).toBe(true);
  });
  it("resizes the two eligible boundaries of a tiled corner without mutating the original", () => {
    const workspace = example(), original = structuredClone(workspace);
    expect(cornerBoundaries(workspace, "1", "sw", bounds, 8)).toHaveLength(2);
    const next = resizeCorner(workspace, "1", "sw", { x: -50, y: 50 }, bounds, 8);
    expect(workspace).toEqual(original);
    const before = projectWorkspace(workspace, bounds, 8).rects.get("1")!, after = projectWorkspace(next, bounds, 8).rects.get("1")!;
    expect(after.width).toBeGreaterThan(before.width); expect(after.height).toBeGreaterThan(before.height);
    expect(workspaceInvariant(next)).toBe(true);
  });
  it("clamps all four floating corners to the stage and minimum size", () => {
    for (const corner of ["nw", "ne", "sw", "se"] as const) {
      const workspace = toggleFloating(example(), "1", bounds);
      for (const delta of [{ x: -10000, y: -10000 }, { x: 10000, y: 10000 }]) {
        const next = resizeCorner(workspace, "1", corner, delta, bounds, 8), rect = next.floating["1"];
        expect(rect.x).toBeGreaterThanOrEqual(0); expect(rect.y).toBeGreaterThanOrEqual(0);
        expect(rect.x + rect.width).toBeLessThanOrEqual(bounds.width); expect(rect.y + rect.height).toBeLessThanOrEqual(bounds.height);
        expect(rect.width).toBeGreaterThanOrEqual(240); expect(rect.height).toBeGreaterThanOrEqual(160);
      }
    }
  });
  it("promotion preserves visible neighbors and restores the exact prior arrangement", () => {
    const original = toggleFloating(example(), "1", bounds);
    const promoted = promoteWindow(original, "1", bounds, 8);
    expect(promoted.promoted?.id).toBe("1");
    expect(projectWorkspace(promoted, bounds, 8).visible.sort()).toEqual(projectWorkspace(original, bounds, 8).visible.sort());
    expect(restorePromotion(promoted)).toEqual({ ...original, focusedId: "1" });
    expect(setFloatingRect(promoted, "1", { x: 20, y: 30, width: 400, height: 300 }, bounds).promoted).toBeUndefined();
  });
  it("never promotes by hiding a previously visible pane at constrained sizes", () => {
    const workspace = applyPreset(example(4), "balanced", bounds, 8);
    const narrow = { ...bounds, width: 568, height: 448 };
    const before = projectWorkspace(workspace, narrow, 8).visible;
    const promoted = promoteWindow(workspace, "2", narrow, 8);
    const after = projectWorkspace(promoted, narrow, 8).visible;
    expect(before.every(id => after.includes(id))).toBe(true);
  });
  it("does not dock floating neighbors when master auto-inserts a source", () => {
    let workspace = example(); workspace = toggleFloating(workspace, "1", bounds);
    const rect = workspace.floating["1"];
    workspace = add(workspace, "new");
    expect(workspace.floating["1"]).toEqual(rect);
    expect(workspaceInvariant(workspace)).toBe(true);
  });
});
