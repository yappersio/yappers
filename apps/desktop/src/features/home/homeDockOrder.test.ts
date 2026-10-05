import { describe, expect, it } from "vitest";
import { createDefaultUiLayout } from "../../state/layout/schema";
import { flattenDock } from "../../state/layout/dockOrder";
import { dropHomeSpace } from "../../state/layout/homeDockDrop";
import { orderHomeSpaces, homeDropTarget, homeKeyboardTarget, isDockedSpace } from "./homeDockOrder";
const ref = (spaceId: string) => ({ kind: "space", spaceId } as const);
function fixture() { const doc = createDefaultUiLayout("a".repeat(64)); doc.dock.pinned = [ref("pinned")]; doc.dock.order = [ref("z"), { kind: "folder", folderId: "f" }, ref("b")]; doc.dock.folders.f = { label: "Folder", children: [ref("inside"), ref("a")] }; return doc; }
describe("Home Dock order", () => {
  it("flattens folders in place, keeps pinned first, and ignores stale Dock refs absent from the current list", () => {
    const doc = fixture();
    const spaces = ["extraZ", "b", "a", "extraA", "inside", "z"].map((spaceId) => ({ spaceId, name: spaceId }));
    expect(orderHomeSpaces(spaces, doc.dock, "en").map((space) => space.spaceId)).toEqual(["z", "inside", "a", "b", "extraA", "extraZ"]);
    expect(flattenDock(doc.dock).map((entry) => entry.kind === "space" ? entry.spaceId : "other")).toEqual(["pinned", "z", "inside", "a", "b"]);
  });
  it("reorders folder children with the same Dock mutation and never makes a folder", () => {
    const doc = fixture(); const next = dropHomeSpace(doc, "a", "inside", "before");
    expect(next.dock.folders.f.children).toEqual([ref("a"), ref("inside")]);
    expect(Object.keys(next.dock.folders)).toEqual(["f"]);
    expect(next.layoutRevision).toBe(doc.layoutRevision + 1);
  });
  it("adds an undocked Space at its drop in one revision and does not duplicate it on a repeated drop", () => {
    const doc = fixture(); const next = dropHomeSpace(doc, "new", "b", "before");
    expect(next.dock.order).toEqual([ref("z"), { kind: "folder", folderId: "f" }, ref("new"), ref("b")]);
    expect(next.layoutRevision).toBe(doc.layoutRevision + 1);
    expect(dropHomeSpace(next, "new", "b", "before")).toBe(next);
    const end = dropHomeSpace(doc, "new", null, "after");
    expect(end.dock.order.at(-1)).toEqual(ref("new"));
    expect(end.layoutRevision).toBe(doc.layoutRevision + 1);
  });
  it("preserves pinned boundaries and refuses self or missing targets", () => {
    const doc = fixture();
    expect(dropHomeSpace(doc, "new", "pinned", "before")).toBe(doc);
    expect(dropHomeSpace(doc, "pinned", "b", "after")).toBe(doc);
    expect(dropHomeSpace(doc, "b", "b", "after")).toBe(doc);
    expect(dropHomeSpace(doc, "new", "missing", "after")).toBe(doc);
  });
  it("marks the Dock-end boundary, not an alphabetical tail position it cannot commit", () => {
    const doc = fixture();
    expect(homeDropTarget(doc.dock, ["z", "inside", "a", "b", "extraA", "extraZ"], "extraZ", "after"))
      .toEqual({ targetId: null, markerId: "extraA", side: "before" });
    expect(homeDropTarget(doc.dock, ["z", "inside"], "inside", "before"))
      .toEqual({ targetId: "inside", markerId: "inside", side: "before" });
  });
  it("offers existing Dock keyboard moves for folders' Spaces while preserving pinned and undocked boundaries", () => {
    const dock = fixture().dock;
    const ids = ["pinned", "z", "inside", "a", "b", "extra"];
    expect(homeKeyboardTarget(dock, ids, "a", "before")).toEqual({ targetId: "inside", side: "before" });
    expect(homeKeyboardTarget(dock, ids, "pinned", "after")).toBeNull();
    expect(homeKeyboardTarget(dock, ids, "z", "before")).toBeNull();
    expect(homeKeyboardTarget(dock, ids, "extra", "before")).toBeNull();
  });
  it("adds a Space outside the Dock at the Dock's end, the keyboard path of Add to Dock", () => {
    const doc = fixture();
    expect(isDockedSpace(doc.dock, "pinned")).toBe(true);
    expect(isDockedSpace(doc.dock, "inside")).toBe(true);
    expect(isDockedSpace(doc.dock, "outside")).toBe(false);
    const next = dropHomeSpace(doc, "outside", null, "after");
    expect(next.dock.order.at(-1)).toEqual(ref("outside"));
    expect(isDockedSpace(next.dock, "outside")).toBe(true);
    expect(next.layoutRevision).toBe(doc.layoutRevision + 1);
  });
});
