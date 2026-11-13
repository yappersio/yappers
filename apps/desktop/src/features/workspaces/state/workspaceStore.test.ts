import { describe, expect, it } from "vitest";
import { createWorkspaceStore } from "./workspaceStore";
import { createWorkspaceDocument, parseWorkspaceDocument, workspaceStorageKey } from "./persistence";
import { applyPreset, dockWindow, leaves, projectWorkspace, swapWindows } from "../model/tree";
import { DEFAULT_WORKSPACES, MAX_WORKSPACES, MAX_WORKSPACE_WINDOWS } from "../model/types";

function memory() { const values = new Map<string, string>(); return { values, getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => { values.set(key, value); } }; }
describe("Workspace store transactions", () => {
  it("persists extracting a middle row into a new column after structural edits", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const bounds = { x: 0, y: 0, width: 1128, height: 824 };
    const a = store.addWindow({ kind: "dm", peerId: "a" })!;
    const b = store.addWindow({ kind: "dm", peerId: "b" })!;
    const c = store.addWindow({ kind: "dm", peerId: "c" })!;
    const workspaceId = store.active().id;
    store.updateWorkspace(workspaceId, current => applyPreset(current, "master", bounds, 8));
    const middle = store.addWindow({ kind: "dm", peerId: "middle" }, { anchorId: b, direction: "bottom", bounds })!;
    for (const edge of ["right", "left"] as const) {
      expect(store.updateWorkspace(workspaceId, current => dockWindow(current, middle, edge, bounds))).toBe(true);
      const rect = projectWorkspace(store.active(), bounds, 8).rects.get(middle)!;
      expect(rect.y).toBe(0); expect(rect.height).toBe(bounds.height);
      expect(edge === "right" ? rect.x + rect.width : rect.x).toBeCloseTo(edge === "right" ? bounds.width : 0);
      expect(store.updateWorkspace(workspaceId, current => swapWindows(current, a, c))).toBe(true);
    }
    const restored = createWorkspaceStore(() => storage); restored.hydrate("alice");
    expect(restored.active()).toEqual(store.active());
    expect(new Set(leaves(restored.active().root))).toEqual(new Set([a, b, c, middle]));
  });
  it("keeps immutable cached snapshots, dedupes a source, and preserves exact names", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage);
    expect(store.getSnapshot()).toBe(store.getSnapshot()); store.hydrate("alice");
    const before = store.getSnapshot(), id = store.addWindow({ kind: "dm", peerId: "elif" });
    expect(id).not.toBeNull(); expect(store.getSnapshot()).not.toBe(before);
    expect(store.addWindow({ kind: "dm", peerId: "elif" })).toBe(id);
    const workspaceId = store.active().id; store.renameWorkspace(workspaceId, "  Mixed Case İ  ");
    expect(store.active().name).toBe("  Mixed Case İ  ");
    expect(Object.keys(before.document.workspaces[workspaceId].windows)).toHaveLength(0);
  });
  it("persists the Canvas column fold in the account's layout document", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const id = store.addWindow({ kind: "dm", peerId: "elif" })!;
    const workspaceId = store.active().id;
    expect(store.setNavCollapsed(workspaceId, true)).toBe(true);
    expect(store.active().navCollapsed).toBe(true);
    const restored = createWorkspaceStore(() => storage); restored.hydrate("alice");
    expect(restored.active().navCollapsed).toBe(true);
    expect(restored.setNavCollapsed(workspaceId, false)).toBe(true);
    expect(restored.active().navCollapsed).toBe(false);
    expect(id).not.toBeNull();
  });

  it("isolates accounts and leaves unrelated old-layout preferences untouched", () => {
    const storage = memory(); storage.values.set("hub.ui-layout.v1.alice", "unchanged");
    const store = createWorkspaceStore(() => storage); store.hydrate("alice"); store.addWindow({ kind: "dm", peerId: "elif" });
    store.hydrate("bob"); expect(Object.keys(store.active().windows)).toHaveLength(0);
    store.hydrate("alice"); expect(Object.keys(store.active().windows)).toHaveLength(1);
    expect(storage.values.get("hub.ui-layout.v1.alice")).toBe("unchanged"); expect(storage.values.has(workspaceStorageKey("alice"))).toBe(true);
  });
  it("retains an in-memory transaction after a storage failure and permits retry", () => {
    const storage = memory(); let fail = true;
    const store = createWorkspaceStore(() => ({ getItem: storage.getItem, setItem: (key, value) => { if (fail) throw new Error("quota"); storage.setItem(key, value); } }));
    store.hydrate("alice"); expect(store.addWindow({ kind: "dm", peerId: "elif" })).not.toBeNull();
    expect(store.getSnapshot().error).toBe("write"); expect(Object.keys(store.active().windows)).toHaveLength(1);
    fail = false; expect(store.retryWrite()).toBe(true); expect(store.getSnapshot().error).toBeNull();
  });
  it("saves reusable snapshots without aliasing later changes", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const id = store.addWindow({ kind: "dm", peerId: "elif" })!, template = store.saveTemplate("My layout")!;
    store.closeWindow(id); expect(Object.keys(store.active().windows)).toHaveLength(0);
    expect(store.applyTemplate(template)).toBe(true); expect(store.active().windows[id].source).toEqual({ kind: "dm", peerId: "elif" });
  });

  it("atomically adds an outer right column with one publish/write and preserves the old panes and row ratios", () => {
    const storage = memory(), writes: string[] = [];
    const store = createWorkspaceStore(() => ({ getItem: storage.getItem, setItem: (key, value) => { writes.push(value); storage.setItem(key, value); } }));
    store.hydrate("alice");
    const a = store.addWindow({ kind: "dm", peerId: "a" })!, b = store.addWindow({ kind: "dm", peerId: "b" })!, c = store.addWindow({ kind: "dm", peerId: "c" })!;
    store.updateWorkspace(store.active().id, current => ({ ...current, focusedId: c, root: { id: "outer", axis: "x", ratio: .55, a, b: { id: "stack", axis: "y", ratio: .4, a: b, b: c } } }));
    const before = store.active(), bounds = { x: 0, y: 0, width: 1400, height: 800 };
    const oldRects = projectWorkspace(before, bounds, 8).rects;
    const publications: ReturnType<typeof store.getSnapshot>[] = [];
    const unsubscribe = store.subscribe(() => publications.push(store.getSnapshot()));
    writes.length = 0;
    const d = store.addWindow({ kind: "dm", peerId: "d" }, { workspaceId: before.id, dockEdge: "right", bounds, gap: 8 })!;
    unsubscribe();
    expect(d).not.toBeNull(); expect(publications).toHaveLength(1); expect(writes).toHaveLength(1);
    const after = store.active(), rects = projectWorkspace(after, bounds, 8).rects;
    expect(new Set(leaves(after.root))).toEqual(new Set([a, b, c, d]));
    expect(after.windows[a]).toBe(before.windows[a]); expect(after.windows[b]).toBe(before.windows[b]); expect(after.windows[c]).toBe(before.windows[c]);
    expect(rects.get(d)?.y).toBe(0); expect(rects.get(d)?.height).toBe(800);
    expect(rects.get(d)!.x).toBeGreaterThan(rects.get(b)!.x);
    expect(rects.get(b)?.height).toBe(oldRects.get(b)?.height); expect(rects.get(c)?.height).toBe(oldRects.get(c)?.height);
    expect(publications[0].document.workspaces[before.id]).toBe(after);
    expect(JSON.parse(writes[0]).workspaces[before.id].root).toEqual(after.root);
  });

  it("focuses an existing source without docking or duplicating it", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const a = store.addWindow({ kind: "dm", peerId: "a" })!; store.addWindow({ kind: "dm", peerId: "b" });
    const before = store.active();
    expect(store.addWindow({ kind: "dm", peerId: "a" }, { dockEdge: "right" })).toBe(a);
    expect(store.active().root).toBe(before.root); expect(store.active().windows).toBe(before.windows);
    expect(store.active().focusedId).toBe(a); expect(Object.keys(store.active().windows)).toHaveLength(2);
  });

  it("rejects an outer add at the window limit without publishing or persisting", () => {
    const storage = memory(), writes: string[] = [];
    const store = createWorkspaceStore(() => ({ getItem: storage.getItem, setItem: (key, value) => { writes.push(value); storage.setItem(key, value); } }));
    store.hydrate("alice");
    for (let i = 0; i < MAX_WORKSPACE_WINDOWS; i++) store.addWindow({ kind: "dm", peerId: `peer-${i}` });
    const before = store.getSnapshot(); let published = 0;
    const unsubscribe = store.subscribe(() => published++); writes.length = 0;
    expect(store.addWindow({ kind: "dm", peerId: "overflow" }, { dockEdge: "right" })).toBeNull();
    unsubscribe();
    expect(store.getSnapshot()).toBe(before); expect(published).toBe(0); expect(writes).toHaveLength(0);
  });

  it("uses the explicitly requested workspace and leaves the active slot unchanged", () => {
    const storage = memory(), store = createWorkspaceStore(() => storage); store.hydrate("alice");
    const active = store.active(), target = store.getSnapshot().document.order[1];
    const id = store.addWindow({ kind: "dm", peerId: "elif" }, { workspaceId: target, dockEdge: "right" })!;
    expect(store.active()).toBe(active); expect(Object.keys(active.windows)).toHaveLength(0);
    expect(store.getSnapshot().document.workspaces[target].windows[id].source).toEqual({ kind: "dm", peerId: "elif" });
    expect(store.addWindow({ kind: "dm", peerId: "unknown-slot" }, { workspaceId: "missing", dockEdge: "left" })).toBeNull();
  });
});

function memoryStore() {
  const items = new Map<string, string>();
  const store = createWorkspaceStore(() => ({
    getItem: (key) => items.get(key) ?? null,
    setItem: (key, value) => { items.set(key, value); },
  }));
  store.hydrate("account", "tr");
  return store;
}

describe("the canvases' strip (0.0.1 test #111)", () => {
  it("starts with the default canvases and reads any count from one up to the cap", () => {
    const document = createWorkspaceDocument("tr");
    expect(document.order).toHaveLength(DEFAULT_WORKSPACES);
    expect(document.workspaces[document.order[0]].name).toBe("Kanvas 1");
    const three = { ...document, order: document.order.slice(0, 3),
      workspaces: Object.fromEntries(document.order.slice(0, 3).map((id) => [id, document.workspaces[id]])) };
    expect(parseWorkspaceDocument(JSON.stringify(three))?.order).toEqual(three.order);
    expect(parseWorkspaceDocument(JSON.stringify({ ...three, order: [], workspaces: {} }))).toBeNull();
  });

  it("adds a canvas at the end and opens it, up to the cap", () => {
    const store = memoryStore();
    const id = store.addWorkspace("Kanvas 11");
    expect(id).not.toBeNull();
    const { document } = store.getSnapshot();
    expect(document.order.at(-1)).toBe(id);
    expect(document.activeWorkspaceId).toBe(id);
    for (let n = document.order.length; n < MAX_WORKSPACES; n += 1) store.addWorkspace(`Kanvas ${n + 1}`);
    expect(store.getSnapshot().document.order).toHaveLength(MAX_WORKSPACES);
    expect(store.addWorkspace("one too many")).toBeNull();
  });

  it("deletes a canvas, opens its neighbour when it was open, and never deletes the last one", () => {
    const store = memoryStore();
    const [first, second] = store.getSnapshot().document.order;
    expect(store.removeWorkspace(first)).toBe(true);
    expect(store.getSnapshot().document.activeWorkspaceId).toBe(second);
    for (const id of store.getSnapshot().document.order.slice(1)) store.removeWorkspace(id);
    const last = store.getSnapshot().document.order;
    expect(last).toEqual([second]);
    expect(store.removeWorkspace(second)).toBe(false);
  });
});
