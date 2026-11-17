import { describe, expect, it } from "vitest";

import type { ScopedChannelSummary, ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedSpaceDashboard } from "../../bridge/scopedSpacesDashboardBridge";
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
    removedMemberMayRead: false,
    ...extra,
  } as ScopedChannelSummary;
}

const compare = (left: string, right: string) => left.localeCompare(right);

function dashboard(
  spaceId: string,
  lastActivityMs: number | null,
  mentionCount = 0,
  mentionsPartial = false,
): ScopedSpaceDashboard {
  return {
    spaceId, lastActivityMs, mentionCount, mentionsPartial, memberCount: 1, onlineCount: null,
    unreadCount: 2,
    channels: [{
      channelId: "general", name: "general", icon: null, isPrivate: false, mode: "read_write",
      channelType: "text", unreadCount: 2, mentionCount, mentionsPartial, lastActivityMs,
      participants: [],
    }],
  };
}

describe("deriveUnreadSpaces", () => {
  it("lists only member Spaces with unread text messages, using names when activity is unknown", () => {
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
      ["Alpha", 2],
      ["Beta", 2],
      ["Zeta", 6],
    ]);
    expect(rows[2].channels.map((item) => `#${item.name} · ${item.unread}`))
      .toEqual(["#genel · 5", "#duyurular · 1"]);
    expect(rows.every((row) => row.mentionCount === null && row.lastActivityMs === null)).toBe(true);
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

  it("prioritizes confirmed mentions, then newest activity and stable name/id ties", () => {
    const identities = [space("older", "Older"), space("newer", "Newer"), space("mention", "Mention"),
      space("unknown", "Unknown"), space("tie-b", "Tie"), space("tie-a", "Tie")];
    const facts = [dashboard("older", 10), dashboard("newer", 50), dashboard("mention", 1, 1),
      dashboard("unknown", null, 0, true), dashboard("tie-b", 20), dashboard("tie-a", 20)];
    const before = JSON.stringify(facts);
    const rows = deriveUnreadSpaces(identities, new Map(), compare, facts);
    expect(rows.map((row) => row.spaceId))
      .toEqual(["mention", "newer", "tie-a", "tie-b", "older", "unknown"]);
    expect(rows.at(-1)).toMatchObject({ mentionCount: 0, mentionsPartial: true });
    expect(JSON.stringify(facts)).toBe(before);
  });

  it("counts from the current channel list, never from the snapshot or removed Spaces", () => {
    const lists = new Map<string, CachedChannelList>([
      ["current", { channels: [channel("general", 5)], categories: [] }],
    ]);
    const facts = [dashboard("current", 30, 1), dashboard("gone", 100),
      dashboard("nonmember", 90), dashboard("archived", 80)];
    const rows = deriveUnreadSpaces([space("current", "Current"),
      space("nonmember", "Nonmember", { isMember: false }),
      space("archived", "Archived", { archived: true })], lists, compare, facts);
    expect(rows).toHaveLength(1);
    // Three messages arrived after the snapshot: its one mention is a floor.
    expect(rows[0]).toMatchObject({
      total: 5, saturated: false, mentionCount: 1, mentionsPartial: true, lastActivityMs: 30,
      channels: [{ channelId: "general", unread: 5 }],
    });
  });

  it("drops the snapshot's mentions on channels read since, and caps them at the unread count", () => {
    const facts = [dashboard("a", 30, 2)];
    const rows = (...channels: ScopedChannelSummary[]) => deriveUnreadSpaces([space("a", "A")],
      new Map<string, CachedChannelList>([["a", { channels, categories: [] }]]), compare, facts);
    expect(rows(channel("general", 0))).toEqual([]);
    expect(rows(channel("general", 1))[0]).toMatchObject({ mentionCount: 1, mentionsPartial: false });
    const [added] = rows(channel("general", 1), channel("new", 4));
    expect(added).toMatchObject({ total: 5, mentionCount: 1, mentionsPartial: true });
    expect(added.channels.map((item) => item.mentions)).toEqual([1, 0]);
  });
});
