import { describe, expect, it } from "vitest";

import {
  chronologicalScopedMessages,
  groupScopedChannels,
  scopedAccountIdPrefix,
  scopedGroupUnreadCount,
  scopedListPhase,
  scopedUnreadDisplay,
  SCOPED_CHANNEL_UNREAD_COUNT_CAP,
} from "./scopedSpaceViewModel";

function channel(
  channelId: string,
  categoryId: string | null,
  overrides: Partial<{ unreadCount: number; name: string }> = {},
) {
  return {
    channelId,
    name: overrides.name ?? channelId,
    mode: "read_write" as const,
    channelType: "text" as const,
    isPrivate: false,
    unreadCount: overrides.unreadCount ?? 0,
    categoryId,
    topic: null,
    icon: null,
    pinnedCount: 0,
  };
}

describe("scopedGroupUnreadCount", () => {
  const group = [
    channel("a", "cat", { unreadCount: 3 }),
    channel("b", "cat", { unreadCount: 0 }),
    channel("c", "cat", { unreadCount: 12 }),
  ];

  it("sums what a folded category hides", () => {
    expect(scopedGroupUnreadCount(group, null)).toBe(15);
    expect(scopedGroupUnreadCount([], null)).toBe(0);
  });

  it("leaves out the open channel, whose messages the reader is reading", () => {
    expect(scopedGroupUnreadCount(group, "c")).toBe(3);
    expect(scopedGroupUnreadCount(group, "elsewhere")).toBe(15);
  });
});

describe("scopedUnreadDisplay", () => {
  it("formats a count under the cap exactly", () => {
    expect(scopedUnreadDisplay(5, "en-US")).toBe("5");
    expect(scopedUnreadDisplay(0, "en-US")).toBe("0");
  });

  it("renders a ceiling once the count reaches the backend's own cap", () => {
    expect(SCOPED_CHANNEL_UNREAD_COUNT_CAP).toBe(100);
    expect(scopedUnreadDisplay(100, "en-US")).toBe("100+");
  });

  it("never displays past the cap even for a larger count", () => {
    expect(scopedUnreadDisplay(9_999, "en-US")).toBe("100+");
  });
});

function minimalMessage(id: string) {
  return {
    messageId: id,
    createOperationId: id,
    authorAccountId: "a".repeat(64),
    authorDeviceId: "d".repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "deleted" as const },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

describe("chronologicalScopedMessages", () => {
  it("reverses a newest-first page into oldest-first reading order", () => {
    const newestFirst = [minimalMessage("3"), minimalMessage("2"), minimalMessage("1")];
    expect(chronologicalScopedMessages(newestFirst).map((m) => m.messageId)).toEqual([
      "1",
      "2",
      "3",
    ]);
  });
});

describe("scopedAccountIdPrefix", () => {
  it("takes the leading 12 hex chars", () => {
    expect(scopedAccountIdPrefix("a".repeat(64))).toBe("a".repeat(12));
  });
});

describe("scopedListPhase", () => {
  it("is loading before any entry exists", () => {
    expect(scopedListPhase(null, 0)).toBe("loading");
  });

  it("is loading while a first fetch is in flight with nothing yet", () => {
    expect(scopedListPhase({ status: "loading", errorCode: null }, 0)).toBe("loading");
  });

  it("is error when a fetch failed with nothing to show", () => {
    expect(scopedListPhase({ status: "error", errorCode: "scoped_not_found" }, 0)).toBe("error");
  });

  it("is empty once a successful fetch produced no items", () => {
    expect(scopedListPhase({ status: "ready", errorCode: null }, 0)).toBe("empty");
  });

  it("is ready once items exist, even mid-refresh", () => {
    expect(scopedListPhase({ status: "refreshing", errorCode: null }, 3)).toBe("ready");
  });

  it("stays ready (degraded) when a background refresh failed but data was retained", () => {
    expect(scopedListPhase({ status: "error", errorCode: "scoped_network_unavailable" }, 3)).toBe(
      "ready",
    );
  });
});

describe("groupScopedChannels", () => {
  it("puts the uncategorised group first, in the order categories were returned otherwise", () => {
    const channels = [
      channel("cat-a-1", "cat-a"),
      channel("none-1", null),
      channel("cat-b-1", "cat-b"),
      channel("cat-a-2", "cat-a"),
    ];
    const categories = [
      { categoryId: "cat-a", name: "Category A" },
      { categoryId: "cat-b", name: "Category B" },
    ];
    const groups = groupScopedChannels(channels, categories);
    expect(groups.map((group) => group.category?.categoryId ?? "uncategorised")).toEqual([
      "uncategorised",
      "cat-a",
      "cat-b",
    ]);
    expect(groups[0]!.channels.map((c) => c.channelId)).toEqual(["none-1"]);
    expect(groups[1]!.channels.map((c) => c.channelId)).toEqual(["cat-a-1", "cat-a-2"]);
  });

  it("omits a category with no channels in it for a reader who cannot manage channels", () => {
    const channels = [channel("only-one", "cat-a")];
    const categories = [
      { categoryId: "cat-a", name: "Category A" },
      { categoryId: "cat-empty", name: "Empty" },
    ];
    const groups = groupScopedChannels(channels, categories);
    expect(groups.map((group) => group.category?.categoryId)).toEqual(["cat-a"]);
    expect(
      groupScopedChannels(channels, categories, false).map((group) => group.category?.categoryId),
    ).toEqual(["cat-a"]);
  });

  it("draws an empty category, in its place, for a reader who manages channels (#38)", () => {
    const channels = [channel("only-one", "cat-b")];
    const categories = [
      { categoryId: "cat-empty", name: "Empty" },
      { categoryId: "cat-b", name: "Category B" },
      { categoryId: "cat-last", name: "Last" },
    ];
    const groups = groupScopedChannels(channels, categories, true);
    expect(groups.map((group) => group.category?.categoryId)).toEqual([
      "cat-empty",
      "cat-b",
      "cat-last",
    ]);
    expect(groups[0]!.channels).toEqual([]);
  });

  it("draws only empty categories, and no uncategorised group, when nothing else exists", () => {
    const groups = groupScopedChannels([], [{ categoryId: "cat-empty", name: "Empty" }], true);
    expect(groups.map((group) => group.category?.categoryId)).toEqual(["cat-empty"]);
  });

  it("folds a channel with an unrecognised categoryId into the uncategorised group instead of dropping it", () => {
    const channels = [channel("orphan", "unknown-category")];
    const groups = groupScopedChannels(channels, []);
    expect(groups).toHaveLength(1);
    expect(groups[0]!.category).toBeNull();
    expect(groups[0]!.channels.map((c) => c.channelId)).toEqual(["orphan"]);
  });
});
