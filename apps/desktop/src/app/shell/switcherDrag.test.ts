import { describe, expect, it } from "vitest";

import { dragSourceOf, dropZoneAt, switcherDrop } from "./switcherDrag";
import type { SwitcherGroupItem, SwitcherItem, SwitcherSpaceItem } from "./switcherModel";

function space(id: string, overrides: Partial<SwitcherSpaceItem> = {}): SwitcherSpaceItem {
  return {
    kind: "space", id: `space:${id}`, ref: { kind: "space", spaceId: id }, pinned: false, folderId: null, docked: true,
    spaceId: id, name: id, place: { kind: "default" } as never, code: id, avatar: null, channelCount: 1, unread: null,
    attention: null, voiceLive: null, refreshing: false, syncing: null, owner: false, canManage: false, canMirror: false, ...overrides,
  };
}
const group: SwitcherGroupItem = { kind: "group", id: "group:f", folderId: "f", label: "F", children: [], unread: null, refreshing: false };
const create: SwitcherItem = { kind: "create", id: "create" };
const fresh = { folderId: "folder-9", label: "New group" };
const rect = { left: 0, top: 0, width: 40, height: 40, right: 40, bottom: 40 } as DOMRect;

describe("where a switcher drag drops", () => {
  it("splits an item into a leading, middle and trailing part along the strip", () => {
    expect(dropZoneAt(rect, { x: 4, y: 20 }, false)).toBe("before");
    expect(dropZoneAt(rect, { x: 20, y: 20 }, false)).toBe("onto");
    expect(dropZoneAt(rect, { x: 36, y: 20 }, false)).toBe("after");
    expect(dropZoneAt(rect, { x: 36, y: 4 }, true)).toBe("before");
  });

  it("makes a folder onto a loose Space, and reorders beside it at its edges", () => {
    expect(switcherDrop(space("a"), space("b"), "onto", fresh))
      .toEqual({ kind: "group", target: { kind: "space", spaceId: "b" }, ...fresh });
    expect(switcherDrop(space("a"), space("b"), "after", fresh))
      .toEqual({ kind: "beside", target: { kind: "space", spaceId: "b" }, side: "after" });
  });

  it("puts a Space into a folder dropped onto it, beside it at its edges", () => {
    expect(switcherDrop(space("a"), group, "onto", fresh)).toEqual({ kind: "into", folderId: "f" });
    expect(switcherDrop(space("a"), group, "before", fresh))
      .toEqual({ kind: "beside", target: { kind: "folder", folderId: "f" }, side: "before" });
  });

  it("keeps a drop on an open folder's Space inside that folder, and never nests folders", () => {
    const member = space("m", { folderId: "f" });
    expect(switcherDrop(space("a"), member, "onto", fresh))
      .toEqual({ kind: "beside", target: { kind: "space", spaceId: "m" }, side: "after" });
    expect(switcherDrop(group, member, "after", fresh)).toBeNull();
    expect(switcherDrop(group, space("b"), "onto", fresh))
      .toEqual({ kind: "beside", target: { kind: "space", spaceId: "b" }, side: "after" });
  });

  it("drops at the end over the strip's empty part or its actions; nothing onto itself", () => {
    expect(switcherDrop(space("a"), null, "after", fresh)).toEqual({ kind: "end" });
    expect(switcherDrop(space("a"), create, "onto", fresh)).toEqual({ kind: "end" });
    expect(switcherDrop(space("a"), space("a"), "onto", fresh)).toBeNull();
  });

  it("drags only docked, arrived Spaces and folders", () => {
    expect(dragSourceOf(space("a", { docked: false }))).toBeNull();
    expect(dragSourceOf(space("a", { syncing: "connecting" }))).toBeNull();
    expect(dragSourceOf(group)).toEqual({ kind: "folder", folderId: "f" });
    expect(dragSourceOf(create)).toBeNull();
  });
});

describe("Dock orientation and marker meaning", () => {
  for (const vertical of [false, true]) {
    it(`${vertical ? "vertical" : "horizontal"}: before/onto/after agree with the committed drop`, () => {
      for (const [fraction, expected] of [[0.1, "before"], [0.5, "onto"], [0.9, "after"]] as const) {
        const point = vertical ? { x: 20, y: 40 * fraction } : { x: 40 * fraction, y: 20 };
        const zone = dropZoneAt(rect, point, vertical);
        expect(zone).toBe(expected);
        const result = switcherDrop(space("source"), space("target"), zone, fresh);
        if (expected === "onto") expect(result).toEqual({ kind: "group", target: { kind: "space", spaceId: "target" }, ...fresh });
        else expect(result).toEqual({ kind: "beside", target: { kind: "space", spaceId: "target" }, side: expected });
      }
    });
  }
});
