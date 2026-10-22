import { describe, expect, it } from "vitest";

import type { SwitcherGroupItem, SwitcherItem, SwitcherSpaceItem } from "./switcherModel";
import { expandSwitcherFolders, visibleFolderOf } from "./switcherFolderView";

function space(id: string, folderId: string | null = null): SwitcherSpaceItem {
  return { kind: "space", id: `space:${id}`, spaceId: id, ref: { kind: "space", spaceId: id }, name: id,
    pinned: false, docked: true, folderId, place: { kind: "generated", seed: id, variant: 0 }, code: id,
    avatar: null, channelCount: 0, unread: null, attention: null, voiceLive: null, refreshing: false,
    syncing: null, owner: false, canManage: false, canMirror: false };
}
const a = space("a", "f1");
const b = space("b", "f1");
const folder: SwitcherGroupItem = { kind: "group", id: "group:f1", folderId: "f1", label: "Weekend",
  children: [a, b], unread: 0, refreshing: false };
const items: SwitcherItem[] = [space("pin"), folder, space("other"), { kind: "create", id: "create" }];

describe("inline switcher folders", () => {
  it("puts each folder's Spaces immediately after its tile without changing stored placement", () => {
    const before = JSON.stringify(items);
    const view = expandSwitcherFolders(items, new Set(["f1"]));
    expect(view.map((item) => item.id)).toEqual(["space:pin", "group:f1", "space:a", "space:b", "space:other", "create"]);
    expect(view[2]).toBe(a);
    expect(view[3]).toBe(b);
    expect(JSON.stringify(items)).toBe(before);
    expect(a.folderId).toBe("f1");
  });
  it("collapses back to the same base items and ignores removed folders", () => {
    expect(expandSwitcherFolders(items, new Set())).toEqual(items);
    expect(expandSwitcherFolders(items, new Set(["removed"]))).toEqual(items);
  });
  it("marks only visible group members for the frame, not adjacent unrelated Spaces", () => {
    const open = new Set(["f1"]);
    expect(expandSwitcherFolders(items, open).map((item) => visibleFolderOf(item, open)))
      .toEqual([null, "f1", "f1", "f1", null, null]);
    expect(visibleFolderOf(a, new Set())).toBeNull();
  });
});
