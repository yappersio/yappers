import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { defaultSpacePlace } from "../../state/appearance/spaceArtStore";
import type { DockLayout } from "../../state/layout/schema";
import {
  adjacentSpace,
  buildSwitcherItems,
  pendingJoinKind,
  spaceUnread,
  switcherSpaceOrder,
  type SpaceFacts,
  type SwitcherInput,
} from "./switcherModel";

function space(spaceId: string, name: string, extra: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return {
    spaceId,
    name,
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: [],
    isAdmin: false,
    channelCount: 2,
    avatar: null,
    archived: false,
    keysNeedUpdate: false,
    ...extra,
  };
}

function channel(channelId: string, unreadCount: number, channelType: "text" | "voice" = "text"): ScopedChannelSummary {
  return {
    channelId,
    name: channelId,
    mode: "read_write",
    channelType,
    isPrivate: false,
    unreadCount,
    categoryId: null,
    topic: null,
    icon: null,
    pinnedCount: 0,
    removedMemberMayRead: false,
  };
}

function dock(partial: Partial<DockLayout>): DockLayout {
  return {
    pinned: [],
    order: [],
    folders: {},
    preferences: { placement: "left", density: "comfortable" },
    ...partial,
  };
}

function input(partial: Partial<SwitcherInput>): SwitcherInput {
  return {
    dock: null,
    spaces: [],
    syncing: [],
    syncingName: "Syncing Space",
    pendingJoins: [],
    pendingJoinName: "A Space",
    facts: new Map(),
    voiceSpaceId: null,
    places: defaultSpacePlace,
    codes: new Map(),
    ...partial,
  };
}

describe("switcher model", () => {
  const spaces = [space("tokyo", "Tokyo Crew"), space("istanbul", "Istanbul"), space("hikes", "Sunday Hikes")];

  it("puts pins first, then the Dock order with groups, then every other Space, then create and join; never people or devices", () => {
    const items = buildSwitcherItems(
      input({
        spaces,
        dock: dock({
          pinned: [{ kind: "space", spaceId: "istanbul" }],
          order: [
            { kind: "contact", accountId: "aiko" },
            { kind: "folder", folderId: "f1" },
          ],
          folders: {
            f1: { label: "Weekend", children: [{ kind: "space", spaceId: "hikes" }, { kind: "device", deviceId: "d1", deviceGeneration: 2 }] },
          },
        }),
      }),
    );
    expect(items.map((item) => item.id)).toEqual(["space:istanbul", "group:f1", "space:tokyo", "create", "join"]);
    const group = items[1];
    expect(group.kind === "group" && group.children.map((child) => child.id)).toEqual(["space:hikes"]);
    expect(items[0]).toMatchObject({ kind: "space", pinned: true, docked: true, folderId: null });
    expect(items[2]).toMatchObject({ kind: "space", pinned: false, docked: false });
  });

  it("drops unresolved refs, empty groups and Spaces the account left", () => {
    const items = buildSwitcherItems(
      input({
        spaces: [space("tokyo", "Tokyo Crew"), space("gone", "Gone", { isMember: false })],
        dock: dock({
          pinned: [{ kind: "space", spaceId: "gone" }, { kind: "contact", accountId: "stranger" }],
          order: [{ kind: "folder", folderId: "empty" }],
          folders: { empty: { label: "Empty", children: [{ kind: "space", spaceId: "gone" }] } },
        }),
      }),
    );
    expect(items.map((item) => item.id)).toEqual(["space:tokyo", "create", "join"]);
  });

  it("shows every unanswered join as a pending Space with its own status, once, before the actions", () => {
    const joined = (spaceId: string) => ({
      spaceId, spaceName: "Book club", requestedAtMs: 10,
      status: "waiting" as const, waitingForMember: true,
    });
    const items = buildSwitcherItems(input({
      spaces: [space("tokyo", "Tokyo Crew")],
      pendingJoins: [
        joined("book"),
        joined("tokyo"),
        { ...joined("approval"), spaceName: null, waitingForMember: false },
        { ...joined("refused"), status: "declined" as const, waitingForMember: false },
      ],
    }));
    expect(items.map((item) => item.id)).toEqual([
      "space:tokyo", "space:book", "space:approval", "space:refused", "create", "join",
    ]);
    expect(items.find((item) => item.id === "space:book")).toMatchObject({
      name: "Book club", syncing: null, pendingJoin: true, pendingJoinState: "waitingForMember",
    });
    expect(items.find((item) => item.id === "space:approval")).toMatchObject({
      name: "A Space", syncing: null, pendingJoin: true, pendingJoinState: "waiting",
    });
    expect(items.find((item) => item.id === "space:refused")).toMatchObject({ pendingJoinState: "declined" });
    expect(items.find((item) => item.id === "space:tokyo")).toMatchObject({ pendingJoin: false, pendingJoinState: null });
    expect(switcherSpaceOrder(items).map((item) => item.spaceId)).toEqual(["tokyo"]);
  });

  it("turns an approved join into the Space under the same id, and drops a cancelled one", () => {
    const join = { spaceId: "book", spaceName: "Book club", requestedAtMs: 10, status: "waiting" as const, waitingForMember: false };
    const before = buildSwitcherItems(input({ pendingJoins: [join] }));
    const approved = buildSwitcherItems(input({ spaces: [space("book", "Book club")], pendingJoins: [join] }));
    const after = buildSwitcherItems(input({ spaces: [space("book", "Book club")] }));
    const cancelled = buildSwitcherItems(input({ pendingJoins: [] }));
    expect(before[0]).toMatchObject({ id: "space:book", pendingJoin: true });
    // The join may linger one read after the Space lands: still one entry, already the Space.
    expect(approved.filter((item) => item.id === "space:book")).toHaveLength(1);
    expect(approved.find((item) => item.id === "space:book")).toMatchObject({ pendingJoin: false, pendingJoinState: null });
    expect(after.find((item) => item.id === "space:book")).toMatchObject({ pendingJoin: false });
    expect(switcherSpaceOrder(after).map((item) => item.spaceId)).toEqual(["book"]);
    expect(cancelled.map((item) => item.id)).toEqual(["create", "join"]);
  });

  it("names a join request's state", () => {
    expect(pendingJoinKind({ status: "waiting", waitingForMember: false })).toBe("waiting");
    expect(pendingJoinKind({ status: "waiting", waitingForMember: true })).toBe("waitingForMember");
    expect(pendingJoinKind({ status: "declined", waitingForMember: true })).toBe("declined");
  });

  it("reports unread totals only for cached channel lists, counting text channels", () => {
    expect(spaceUnread(null)).toBeNull();
    expect(spaceUnread([channel("a", 3), channel("b", 4), channel("lounge", 9, "voice")])).toBe(7);
    const facts = new Map<string, SpaceFacts>([["tokyo", { channels: [channel("a", 2)], refreshing: true }]]);
    const items = buildSwitcherItems(input({ spaces, facts, voiceSpaceId: "istanbul" }));
    expect(items.find((item) => item.id === "space:tokyo")).toMatchObject({ unread: 2, refreshing: true, voiceLive: null });
    expect(items.find((item) => item.id === "space:istanbul")).toMatchObject({ unread: null, voiceLive: true });
  });

  it("sums a folder's badge facts over its Spaces", () => {
    const folder = (children: string[]) =>
      dock({
        order: [{ kind: "folder", folderId: "f1" }],
        folders: { f1: { label: "Trips", children: children.map((spaceId) => ({ kind: "space", spaceId })) } },
      });
    const facts = new Map<string, SpaceFacts>([
      ["tokyo", { channels: [channel("a", 2)], refreshing: false }],
      ["istanbul", { channels: [channel("b", 5)], refreshing: true }],
    ]);
    const [group] = buildSwitcherItems(input({ spaces, facts, dock: folder(["tokyo", "istanbul", "hikes"]) }));
    expect(group).toMatchObject({ kind: "group", unread: 7, refreshing: true });
    const [unknown] = buildSwitcherItems(input({ spaces, dock: folder(["hikes"]) }));
    expect(unknown).toMatchObject({ kind: "group", unread: null, refreshing: false });
  });

  it("lists syncing Spaces by their backup's name after the Spaces that are here, out of the Space order", () => {
    const items = buildSwitcherItems(
      input({
        spaces: [space("tokyo", "Tokyo Crew")],
        syncing: [
          { spaceId: "far", name: null, sinceMs: 1, state: "noPeerReachable", lastAttemptMs: null, knownMembers: 0 },
          { spaceId: "tokyo", name: null, sinceMs: 1, state: "connecting", lastAttemptMs: 1, knownMembers: 1 },
          { spaceId: "kept", name: "Sifir1", sinceMs: 1, state: "unreachable", lastAttemptMs: null, knownMembers: 1 },
        ],
      }),
    );
    expect(items.map((item) => item.id)).toEqual(["space:tokyo", "space:far", "space:kept", "create", "join"]);
    expect(items[0]).toMatchObject({ syncing: null });
    expect(items[1]).toMatchObject({
      name: "Syncing Space",
      code: "",
      syncing: "noPeerReachable",
      docked: false,
    });
    expect(items[2]).toMatchObject({ name: "Sifir1", syncing: "unreachable" });
    expect(switcherSpaceOrder(items).map((item) => item.spaceId)).toEqual(["tokyo"]);
  });

  it("walks Spaces in switcher order, groups included, wrapping", () => {
    const items = buildSwitcherItems(
      input({
        spaces,
        dock: dock({
          order: [{ kind: "folder", folderId: "f1" }],
          folders: { f1: { label: "Weekend", children: [{ kind: "space", spaceId: "hikes" }] } },
        }),
      }),
    );
    const order = switcherSpaceOrder(items).map((item) => item.spaceId);
    expect(order).toEqual(["hikes", "tokyo", "istanbul"]);
    const ordered = switcherSpaceOrder(items);
    expect(adjacentSpace(ordered, "istanbul", 1)?.spaceId).toBe("hikes");
    expect(adjacentSpace(ordered, "hikes", -1)?.spaceId).toBe("istanbul");
    expect(adjacentSpace(ordered, null, -1)?.spaceId).toBe("istanbul");
    expect(adjacentSpace([], null, 1)).toBeNull();
  });
});
