import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import { deriveUnreadSpaces, type CachedChannelList } from "./unreadSpaces";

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
    updateRequired: false,
    ...extra,
  };
}

function channel(channelId: string, unreadCount: number, extra: Partial<ScopedChannelSummary> = {}): ScopedChannelSummary {
  return {
    channelId,
    name: channelId,
    mode: "read_write",
    channelType: "text",
    isPrivate: false,
    unreadCount,
    categoryId: null,
    topic: null,
    pinnedCount: 0,
    ...extra,
  } as ScopedChannelSummary;
}

const compare = (left: string, right: string) => left.localeCompare(right);

describe("deriveUnreadSpaces", () => {
  it("lists only member Spaces with unread text messages, the most unread first, then by name", () => {
    const lists = new Map<string, CachedChannelList>([
      ["a", { channels: [channel("genel", 2), channel("ses", 9, { channelType: "voice" })], categories: [] }],
      ["b", { channels: [channel("genel", 5), channel("duyurular", 1)], categories: [] }],
      ["c", { channels: [channel("genel", 0)], categories: [] }],
      ["d", { channels: [channel("genel", 2)], categories: [] }],
      ["e", { channels: [channel("genel", 7)], categories: [] }],
    ]);
    const rows = deriveUnreadSpaces(
      [
        space("a", "Beta"),
        space("b", "Zeta"),
        space("c", "Quiet"),
        space("d", "Alpha"),
        space("e", "Gone", { archived: true, updateRequired: false }),
        space("f", "Uncached"),
      ],
      lists,
      compare,
    );
    expect(rows.map((row) => [row.name, row.total])).toEqual([
      ["Zeta", 6],
      ["Alpha", 2],
      ["Beta", 2],
    ]);
    expect(rows[0].channels.map((item) => `#${item.name} · ${item.unread}`)).toEqual(["#genel · 5", "#duyurular · 1"]);
  });

  it("keeps the channel list's own order, so the first unread channel is the one the list shows first", () => {
    const lists = new Map<string, CachedChannelList>([
      [
        "a",
        {
          channels: [channel("later", 3, { categoryId: "cat" }), channel("first", 1)],
          categories: [{ categoryId: "cat", name: "Projects" }],
        },
      ],
    ]);
    const [row] = deriveUnreadSpaces([space("a", "Space")], lists, compare);
    expect(row.channels.map((item) => item.channelId)).toEqual(["first", "later"]);
  });

  it("marks a total that reached the counting cap as a floor", () => {
    const lists = new Map<string, CachedChannelList>([["a", { channels: [channel("genel", 100)], categories: [] }]]);
    const [row] = deriveUnreadSpaces([space("a", "Busy")], lists, compare);
    expect(row.saturated).toBe(true);
  });
});
