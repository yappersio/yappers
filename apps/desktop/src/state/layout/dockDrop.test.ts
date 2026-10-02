import { describe, expect, it } from "vitest";

import type { PersistedEntityRef } from "../../shared/entities/EntityRef";
import { dropDockEntity } from "./dockDrop";
import { createDefaultUiLayout, parseUiLayoutDocument, type UiLayoutDocument } from "./schema";

const space = (id: string): PersistedEntityRef => ({ kind: "space", spaceId: id });
const [a, b, c, d] = ["a", "b", "c", "d"].map(space);

function dockOf(order: UiLayoutDocument["dock"]["order"], folders: UiLayoutDocument["dock"]["folders"] = {}) {
  const document = createDefaultUiLayout("account-a");
  document.dock.order = order;
  document.dock.folders = folders;
  return document;
}

/** Every result must still be a valid stored document (no format change). */
function valid(document: UiLayoutDocument) {
  expect(parseUiLayoutDocument(document, "account-a")).toEqual(document);
  return document;
}

describe("dropping a Dock item", () => {
  it("places a Space before or after another, in either direction", () => {
    const document = dockOf([a, b, c]);
    expect(valid(dropDockEntity(document, a, { kind: "beside", target: c, side: "after" })).dock.order).toEqual([b, c, a]);
    expect(dropDockEntity(document, c, { kind: "beside", target: a, side: "before" }).dock.order).toEqual([c, a, b]);
    expect(dropDockEntity(document, a, { kind: "beside", target: b, side: "before" })).toBe(document);
  });

  it("makes a folder of two Spaces in the target's place, target first", () => {
    const next = valid(dropDockEntity(dockOf([a, b, c]), c, { kind: "group", target: a, folderId: "folder-9", label: "New group" }));
    expect(next.dock.order).toEqual([{ kind: "folder", folderId: "folder-9" }, b]);
    expect(next.dock.folders["folder-9"]).toEqual({ label: "New group", children: [a, c] });
    expect(next.layoutRevision).toBe(1);
  });

  it("moves a Space into a folder, beside a member of it, and out of it", () => {
    const document = dockOf([{ kind: "folder", folderId: "f" }, c], { f: { label: "F", children: [a, b] } });
    expect(valid(dropDockEntity(document, c, { kind: "into", folderId: "f" })).dock.folders.f.children).toEqual([a, b, c]);
    expect(dropDockEntity(document, c, { kind: "beside", target: a, side: "after" }).dock.folders.f.children).toEqual([a, c, b]);
    const out = valid(dropDockEntity(document, b, { kind: "beside", target: c, side: "after" }));
    expect(out.dock.order).toEqual([{ kind: "folder", folderId: "f" }, c, b]);
    expect(out.dock.folders.f.children).toEqual([a]);
    expect(dropDockEntity(document, a, { kind: "end" }).dock.order).toEqual([{ kind: "folder", folderId: "f" }, c, a]);
  });

  it("removes a folder its last Space leaves", () => {
    const document = dockOf([{ kind: "folder", folderId: "f" }, c], { f: { label: "F", children: [a] } });
    const next = valid(dropDockEntity(document, a, { kind: "end" }));
    expect(next.dock.order).toEqual([c, a]);
    expect(next.dock.folders).toEqual({});
  });

  it("moves a whole folder among the top-level items, never into another folder", () => {
    const folder = { kind: "folder" as const, folderId: "f" };
    const document = dockOf([folder, c, d], { f: { label: "F", children: [a, b] } });
    expect(valid(dropDockEntity(document, folder, { kind: "beside", target: d, side: "after" })).dock.order).toEqual([c, d, folder]);
    expect(dropDockEntity(document, folder, { kind: "beside", target: a, side: "after" })).toBe(document);
    expect(dropDockEntity(document, folder, { kind: "into", folderId: "f" })).toBe(document);
  });

  it("never groups inside a folder, onto itself, or across the pinned lane", () => {
    const document = dockOf([{ kind: "folder", folderId: "f" }, c], { f: { label: "F", children: [a] } });
    document.dock.pinned = [d];
    expect(dropDockEntity(document, c, { kind: "group", target: a, folderId: "g", label: "G" })).toBe(document);
    expect(dropDockEntity(document, c, { kind: "group", target: c, folderId: "g", label: "G" })).toBe(document);
    expect(dropDockEntity(document, c, { kind: "beside", target: d, side: "before" })).toBe(document);
    expect(dropDockEntity(document, d, { kind: "end" })).toBe(document);
  });
});
