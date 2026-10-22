import { describe, expect, it } from "vitest";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type {
  ScopedDashboardChannel,
  ScopedDashboardParticipant,
  ScopedSpaceDashboard,
} from "../../bridge/scopedSpacesDashboardBridge";
import {
  deriveScopedDashboardChannelRows,
  filterScopedDashboardSpaces,
  joinScopedDashboardSpaces,
  recentScopedDashboardChannels,
  sortScopedDashboardSpaces,
  type ScopedDashboardSpace,
  type ScopedDashboardSort,
} from "./scopedSpacesDashboardModel";

function space(spaceId: string, overrides: Partial<ScopedSpaceSummary> = {}): ScopedSpaceSummary {
  return {
    spaceId,
    name: spaceId,
    ownerAccountId: null,
    isOwner: false,
    isMember: true,
    permissions: [],
    isAdmin: false,
    channelCount: 0,
    avatar: null,
    archived: false,
    updateRequired: false,
    ...overrides,
  };
}

function participant(accountId: string, overrides: Partial<ScopedDashboardParticipant> = {}): ScopedDashboardParticipant {
  return { accountId, displayName: null, blocked: false, muted: false, deafened: false, ...overrides };
}

function channel(channelId: string, overrides: Partial<ScopedDashboardChannel> = {}): ScopedDashboardChannel {
  return {
    channelId,
    name: channelId,
    icon: null,
    isPrivate: false,
    mode: "read_write",
    channelType: "text",
    unreadCount: 0,
    mentionCount: 0,
    mentionsPartial: false,
    lastActivityMs: null,
    participants: [],
    ...overrides,
  };
}

function dashboard(spaceId: string, overrides: Partial<ScopedSpaceDashboard> = {}): ScopedSpaceDashboard {
  return {
    spaceId,
    memberCount: 1,
    onlineCount: null,
    unreadCount: 0,
    mentionCount: 0,
    mentionsPartial: false,
    lastActivityMs: null,
    channels: [],
    ...overrides,
  };
}

function row(spaceId: string, overrides: Partial<ScopedDashboardSpace> = {}): ScopedDashboardSpace {
  return { ...space(spaceId), ...dashboard(spaceId), ...overrides };
}

function ids(rows: readonly ScopedDashboardSpace[]): string[] {
  return rows.map((item) => item.spaceId);
}

describe("joinScopedDashboardSpaces", () => {
  it("joins by Space id and preserves the base list's names, avatar and archived state", () => {
    const avatar = { operationId: "photo", mediaType: "image/png", pixelWidth: 32, pixelHeight: 32, encodedBytes: 100, available: true };
    const base = [space("b", { name: "Second", avatar, archived: true, updateRequired: false }), space("a", { name: "First" })];
    const channels = [channel("general")];
    const facts = [dashboard("a"), dashboard("removed"), dashboard("b", { memberCount: 8, onlineCount: 2, channels })];
    const joined = joinScopedDashboardSpaces(base, facts);
    expect(ids(joined)).toEqual(["b", "a"]);
    expect(joined[0]).toMatchObject({ name: "Second", avatar, archived: true, updateRequired: false, memberCount: 8, onlineCount: 2 });
    expect(joined[0]?.channels).toBe(channels);
    expect(base[0]).not.toHaveProperty("memberCount");
  });

  it("keeps missing facts unknown while preserving known zeros and an epoch activity time", () => {
    const joined = joinScopedDashboardSpaces([space("missing"), space("known")], [
      dashboard("known", { memberCount: 0, onlineCount: 0, lastActivityMs: 0 }),
    ]);
    expect(joined[0]).toMatchObject({
      memberCount: null,
      onlineCount: null,
      unreadCount: null,
      mentionCount: null,
      mentionsPartial: null,
      lastActivityMs: null,
      channels: null,
    });
    expect(joined[1]).toMatchObject({ memberCount: 0, onlineCount: 0, unreadCount: 0, mentionCount: 0, mentionsPartial: false, lastActivityMs: 0, channels: [] });
  });

  it("preserves incomplete mention scans and complete false values without inferring completeness from known hits", () => {
    const joined = joinScopedDashboardSpaces([space("partial"), space("complete")], [
      dashboard("partial", { mentionCount: 2, unreadCount: 3, mentionsPartial: true }),
      dashboard("complete", { mentionCount: 0, mentionsPartial: false }),
    ]);
    expect(joined.map((item) => [item.mentionCount, item.mentionsPartial])).toEqual([[2, true], [0, false]]);
  });

  it("returns no rows when the base list is empty even if older dashboard facts remain", () => {
    expect(joinScopedDashboardSpaces([], [dashboard("left")])).toEqual([]);
  });
});

describe("sortScopedDashboardSpaces", () => {
  const input = [
    row("c", { name: "Cedar", lastActivityMs: 20, unreadCount: 2 }),
    row("a", { name: "Alpha", lastActivityMs: null, unreadCount: null }),
    row("d", { name: "Delta", lastActivityMs: 0, unreadCount: 0 }),
    row("b", { name: "Birch", lastActivityMs: 40, unreadCount: 7 }),
  ];

  it.each<[ScopedDashboardSort, string[]]>([
    ["activity", ["b", "c", "d", "a"]],
    ["name", ["a", "b", "c", "d"]],
    ["unread", ["b", "c", "d", "a"]],
    ["dock", ["c", "b", "a", "d"]],
  ])("supports %s ordering without mutating the source", (sort, expected) => {
    expect(ids(sortScopedDashboardSpaces(Object.freeze([...input]), sort, ["c", "b"]))).toEqual(expected);
    expect(ids(input)).toEqual(["c", "a", "d", "b"]);
  });

  it("uses the first Dock position for duplicate ids and appends unlisted Spaces", () => {
    const tied = [row("a", { name: "Zebra" }), row("b"), row("c", { name: "Alpha" })];
    expect(ids(sortScopedDashboardSpaces(tied, "dock", ["b", "unknown", "b", "a"]))).toEqual(["b", "a", "c"]);
  });

  it.each<ScopedDashboardSort>(["activity", "name", "unread", "dock"])(
    "breaks %s ties by Dock position, name and stable id independent of source order",
    (sort) => {
      const tied = [row("d", { name: "Same" }), row("c", { name: "Same" }), row("b", { name: "Same" }), row("a", { name: "Same" })];
      expect(ids(sortScopedDashboardSpaces(tied, sort, ["b"]))).toEqual(["b", "a", "c", "d"]);
      expect(ids(sortScopedDashboardSpaces([...tied].reverse(), sort, ["b"]))).toEqual(["b", "a", "c", "d"]);
    },
  );

  it("uses the caller's locale for names", () => {
    const named = [row("i", { name: "İzmir" }), row("dotless", { name: "Isparta" }), row("z", { name: "Zonguldak" })];
    expect(ids(sortScopedDashboardSpaces(named, "name", [], "tr-TR"))).toEqual(["dotless", "i", "z"]);
  });
});

describe("filterScopedDashboardSpaces", () => {
  const input = [row("a", { name: "Tokyo Crew" }), row("b", { name: "İstanbul" }), row("c", { name: "Film Club" })];

  it("keeps every Space, in order, for a blank query", () => {
    expect(filterScopedDashboardSpaces(input, "  ")).toBe(input);
  });

  it("matches a name fragment case-insensitively and keeps the caller's order", () => {
    expect(ids(filterScopedDashboardSpaces([...input].reverse(), " c"))).toEqual(["c", "a"]);
    expect(filterScopedDashboardSpaces(input, "night")).toEqual([]);
  });

  it("folds case by the caller's locale", () => {
    expect(ids(filterScopedDashboardSpaces(input, "istanbul", "tr-TR"))).toEqual(["b"]);
  });
});

describe("recentScopedDashboardChannels", () => {
  it("limits links to ten text channels and sorts known activity ahead of unknown", () => {
    const channels = Object.freeze([
      channel("unused"),
      channel("old", { lastActivityMs: 1 }),
      channel("voice", { channelType: "voice", lastActivityMs: 100 }),
      channel("new", { lastActivityMs: 50, isPrivate: true, mode: "read_only" }),
      channel("middle", { lastActivityMs: 20 }),
    ]);
    expect(recentScopedDashboardChannels(channels).map((item) => item.channelId)).toEqual(["new", "middle", "old", "unused"]);
    expect(channels.map((item) => item.channelId)).toEqual(["unused", "old", "voice", "new", "middle"]);
  });

  it("fills spare links with channels without activity and breaks activity ties by id", () => {
    expect(recentScopedDashboardChannels([
      channel("b", { lastActivityMs: 0 }), channel("c"), channel("a", { lastActivityMs: 0 }),
    ]).map((item) => item.channelId)).toEqual(["a", "b", "c"]);
  });

  it("has no links before channels are known or when no text channel exists", () => {
    expect(recentScopedDashboardChannels(null)).toEqual([]);
    expect(recentScopedDashboardChannels([channel("voice", { channelType: "voice" })])).toEqual([]);
  });
});

describe("deriveScopedDashboardChannelRows", () => {
  it("lists unread channels only, never a zero-hit partial scan, and preserves positive lower bounds", () => {
    const rows = deriveScopedDashboardChannelRows([row("a", { unreadCount: 3, mentionCount: 2, mentionsPartial: true, channels: [
      channel("complete-zero"),
      channel("partial-zero", { mentionsPartial: true }),
      channel("partial-hits", { unreadCount: 3, mentionCount: 2, mentionsPartial: true }),
    ] })]);
    expect(rows.unread.map((item) => [item.channel.channelId, item.channel.mentionCount, item.channel.mentionsPartial])).toEqual([
      ["partial-hits", 2, true],
    ]);
    expect(rows.voice).toEqual([]);
  });

  it("includes unread text channels across Spaces with mention priority and no assumed facts", () => {
    const spaces = [
      row("a", { channels: [channel("read"), channel("unread", { unreadCount: 8 }), channel("mention", { unreadCount: 1, mentionCount: 1 })] }),
      row("b", { channels: [channel("mentions", { unreadCount: 2, mentionCount: 2 })] }),
      row("unknown", { channels: null }),
    ];
    const rows = deriveScopedDashboardChannelRows(spaces);
    expect(rows.unread.map((item) => [item.space.spaceId, item.channel.channelId])).toEqual([
      ["b", "mentions"], ["a", "mention"], ["a", "unread"],
    ]);
    expect(rows.voice).toEqual([]);
  });

  it("shows only occupied voice channels and retains every participant and privacy flag", () => {
    const participants = [
      participant("one", { displayName: "One", blocked: true }),
      participant("two", { muted: true, deafened: true }),
      participant("three"), participant("four"), participant("five"),
    ];
    const spaces = [row("a", { channels: [
      channel("empty", { channelType: "voice" }),
      channel("live", { channelType: "voice", isPrivate: true, mode: "read_only", participants }),
      channel("text"),
    ] })];
    const rows = deriveScopedDashboardChannelRows(spaces);
    expect(rows.voice.map((item) => item.channel.channelId)).toEqual(["live"]);
    expect(rows.voice[0]?.participants).toBe(participants);
    expect(rows.voice[0]?.participants).toHaveLength(5);
    expect(rows.voice[0]?.channel).toMatchObject({ isPrivate: true, mode: "read_only" });
    expect(rows.unread).toEqual([]);
  });

  it("keeps attention and voice row ordering deterministic when the grid is reordered", () => {
    const spaces = [
      row("b", { channels: [channel("same", { unreadCount: 1, lastActivityMs: 2 }), channel("live", { channelType: "voice", participants: [participant("b")] })] }),
      row("a", { channels: [channel("same", { unreadCount: 1, lastActivityMs: 2 }), channel("live", { channelType: "voice", participants: [participant("a")] })] }),
    ];
    const expected = deriveScopedDashboardChannelRows(spaces);
    expect(expected.unread.map((item) => item.space.spaceId)).toEqual(["a", "b"]);
    expect(expected.voice.map((item) => item.space.spaceId)).toEqual(["a", "b"]);
    expect(deriveScopedDashboardChannelRows([...spaces].reverse())).toEqual(expected);
  });

  it("orders equally unread channels by activity and voice channels by participant count then activity", () => {
    const rows = deriveScopedDashboardChannelRows([row("a", { channels: [
      channel("old", { unreadCount: 1, lastActivityMs: 1 }),
      channel("new", { unreadCount: 1, lastActivityMs: 2 }),
      channel("quiet-new", { channelType: "voice", lastActivityMs: 10, participants: [participant("one")] }),
      channel("busy", { channelType: "voice", participants: [participant("one"), participant("two")] }),
      channel("quiet-old", { channelType: "voice", lastActivityMs: 1, participants: [participant("one")] }),
    ] })]);
    expect(rows.unread.map((item) => item.channel.channelId)).toEqual(["new", "old"]);
    expect(rows.voice.map((item) => item.channel.channelId)).toEqual(["busy", "quiet-new", "quiet-old"]);
  });
});

describe("dashboard recent cap",()=>{it("keeps exactly the ten newest accessible text rows without mutating input or admitting voice",()=>{
  const input=Object.freeze([...Array.from({length:15},(_,index)=>channel(`text-${index.toString().padStart(2,"0")}`,{lastActivityMs:index})),channel("voice-new",{channelType:"voice",lastActivityMs:999})]);
  const before=input.map((item)=>item.channelId);expect(recentScopedDashboardChannels(input).map((item)=>item.channelId)).toEqual([14,13,12,11,10,9,8,7,6,5].map((n)=>`text-${n.toString().padStart(2,"0")}`));expect(input.map((item)=>item.channelId)).toEqual(before);
});});
