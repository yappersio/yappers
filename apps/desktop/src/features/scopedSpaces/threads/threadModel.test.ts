import { describe, expect, it } from "vitest";

import type { ScopedThreadSummary } from "../../../bridge/scopedThreadDto";

import {
  defaultThreadTitle,
  filterForumPosts,
  forumListView,
  listedThreads,
  sidebarThreadsByChannel,
  sortForumPosts,
  splitThreads,
  threadAbilities,
  threadAgo,
  threadClosedReason,
  threadMenuAsksFirst,
  threadMenuPlan,
  threadScopeId,
  validThreadTitle,
} from "./threadModel";

const ME = "a".repeat(64);
const OTHER = "b".repeat(64);
const CHANNEL = "c".repeat(64);

function thread(id: string, overrides: Partial<ScopedThreadSummary> = {}): ScopedThreadSummary {
  return {
    threadId: id.repeat(64).slice(0, 64),
    anchor: id.repeat(64).slice(0, 64),
    channelId: CHANNEL,
    creatorAccountId: OTHER,
    createdAtMs: 1_000,
    title: `thread ${id}`,
    archived: false,
    locked: false,
    hidden: false,
    hiddenForMe: false,
    following: false,
    autoArchive: "24h",
    tags: [],
    standalone: false,
    replyCount: 0,
    lastActivityMs: 1_000,
    lastMessage: null,
    unread: 0,
    readAtMs: null,
    canManage: false,
    ...overrides,
  };
}

describe("the Threads list", () => {
  it("splits Active from Archived, latest activity first in each", () => {
    const tabs = splitThreads([
      thread("1", { lastActivityMs: 10 }),
      thread("2", { lastActivityMs: 30, archived: true }),
      thread("3", { lastActivityMs: 20 }),
      thread("4", { lastActivityMs: 40, archived: true }),
    ]);
    expect(tabs.active.map((entry) => entry.title)).toEqual(["thread 3", "thread 1"]);
    expect(tabs.archived.map((entry) => entry.title)).toEqual(["thread 4", "thread 2"]);
  });

  it("drops the threads the reader hid for itself, from both tabs", () => {
    const tabs = splitThreads([
      thread("1", { hiddenForMe: true }),
      thread("2", { archived: true, hiddenForMe: true }),
      thread("3"),
    ]);
    expect(tabs.active.map((entry) => entry.title)).toEqual(["thread 3"]);
    expect(tabs.archived).toEqual([]);
  });

  it("keeps a moderator-hidden thread, flagged, for the manager the backend sent it to", () => {
    const tabs = splitThreads([thread("1", { hidden: true, canManage: true }), thread("2")]);
    const hidden = tabs.active.find((entry) => entry.hidden);
    expect(hidden?.title).toBe("thread 1");
    expect(hidden?.canManage).toBe(true);
  });

  it("does not change the order or the list it was given", () => {
    const input = [thread("1", { lastActivityMs: 1 }), thread("2", { lastActivityMs: 2 })];
    splitThreads(input);
    expect(input.map((entry) => entry.title)).toEqual(["thread 1", "thread 2"]);
    expect(listedThreads(input)).toHaveLength(2);
  });
});

describe("the forum's post list", () => {
  const posts = [
    thread("1", { createdAtMs: 100, lastActivityMs: 900, tags: [1, 2] }),
    thread("2", { createdAtMs: 300, lastActivityMs: 400, tags: [2] }),
    thread("3", { createdAtMs: 200, lastActivityMs: 800, tags: [] }),
  ];

  it("sorts by latest activity or by creation", () => {
    expect(sortForumPosts(posts, "activity").map((post) => post.title)).toEqual(["thread 1", "thread 3", "thread 2"]);
    expect(sortForumPosts(posts, "created").map((post) => post.title)).toEqual(["thread 2", "thread 3", "thread 1"]);
  });

  it("filters by one tag, or shows every post", () => {
    expect(filterForumPosts(posts, 2).map((post) => post.title)).toEqual(["thread 1", "thread 2"]);
    expect(filterForumPosts(posts, 1).map((post) => post.title)).toEqual(["thread 1"]);
    expect(filterForumPosts(posts, 9)).toEqual([]);
    expect(filterForumPosts(posts, null)).toHaveLength(3);
  });

  it("lists what the reader has not hidden, filtered and then sorted", () => {
    const view = forumListView([...posts, thread("4", { hiddenForMe: true, tags: [2], lastActivityMs: 9_999 })], "created", 2);
    expect(view.map((post) => post.title)).toEqual(["thread 2", "thread 1"]);
  });
});

describe("a thread's title", () => {
  it("starts as the first line of the message", () => {
    expect(defaultThreadTitle("  first line\nsecond line")).toBe("first line");
    expect(defaultThreadTitle("\n\n  \nafter the blanks\nmore")).toBe("after the blanks");
    expect(defaultThreadTitle(null)).toBe("");
    expect(defaultThreadTitle("   ")).toBe("");
  });

  it("is cut at 100 characters without splitting an emoji", () => {
    const long = "x".repeat(150);
    expect(defaultThreadTitle(long)).toHaveLength(100);
    const emoji = "\u{1F600}".repeat(120);
    expect([...defaultThreadTitle(emoji)]).toHaveLength(100);
    expect(defaultThreadTitle(emoji)).not.toMatch(/[\uD800-\uDBFF]$/u);
  });

  it("needs something besides blanks, at most 100 characters", () => {
    expect(validThreadTitle("  ")).toBe(false);
    expect(validThreadTitle("a")).toBe(true);
    expect(validThreadTitle("x".repeat(100))).toBe(true);
    expect(validThreadTitle("x".repeat(101))).toBe(false);
  });
});

describe("relative times", () => {
  const NOW = 10_000_000_000;
  it("reads the coarsest whole unit", () => {
    expect(threadAgo(NOW - 20_000, NOW)).toEqual({ kind: "now" });
    expect(threadAgo(NOW - 2 * 60_000, NOW)).toEqual({ kind: "ago", count: 2, unit: "m" });
    expect(threadAgo(NOW - 59 * 60_000, NOW)).toEqual({ kind: "ago", count: 59, unit: "m" });
    expect(threadAgo(NOW - 3 * 3_600_000, NOW)).toEqual({ kind: "ago", count: 3, unit: "h" });
    expect(threadAgo(NOW - 50 * 3_600_000, NOW)).toEqual({ kind: "ago", count: 2, unit: "d" });
  });

  it("never reads a clock ahead of this one as the future", () => {
    expect(threadAgo(NOW + 5 * 60_000, NOW)).toEqual({ kind: "now" });
  });
});

describe("what a reader may do with a thread", () => {
  it("lets the creator rename and archive, but not lock or hide", () => {
    const own = thread("1", { creatorAccountId: ME });
    expect(threadAbilities(own, ME, true)).toEqual({ rename: true, archive: true, lock: false, hide: false, reply: true });
  });

  it("lets a manager do everything, even in a locked thread", () => {
    const locked = thread("1", { canManage: true, locked: true });
    expect(threadAbilities(locked, ME, true)).toEqual({ rename: true, archive: true, lock: true, hide: true, reply: true });
  });

  it("lets a member only reply, unless the thread is locked or archived or `send_in_threads` is missing", () => {
    const plain = thread("1");
    expect(threadAbilities(plain, ME, true)).toEqual({ rename: false, archive: false, lock: false, hide: false, reply: true });
    expect(threadAbilities(thread("2", { locked: true }), ME, true).reply).toBe(false);
    expect(threadAbilities(thread("3", { archived: true }), ME, true).reply).toBe(false);
    expect(threadAbilities(plain, ME, false).reply).toBe(false);
  });

  it("gives an archived thread no composer even for a manager", () => {
    const archived = thread("1", { archived: true, canManage: true });
    expect(threadAbilities(archived, ME, true).reply).toBe(false);
  });

  it("says why a thread has no composer", () => {
    const check = (value: ScopedThreadSummary, sendInThreads = true) =>
      threadClosedReason(value, threadAbilities(value, ME, sendInThreads));
    expect(check(thread("1"))).toBeNull();
    expect(check(thread("2", { archived: true }))).toBe("archived");
    expect(check(thread("3", { locked: true }))).toBe("locked");
    expect(check(thread("4"), false)).toBe("noAccess");
  });
});

describe("a thread's menu", () => {
  const plan = (value: ScopedThreadSummary, owner = false) =>
    threadMenuPlan(value, threadAbilities(value, owner ? value.creatorAccountId : ME, true));

  it("gives a member only Hide for me", () => {
    expect(plan(thread("1"))).toEqual(["hideForMe"]);
  });

  it("gives the creator Rename and Archive, then Hide for me", () => {
    expect(plan(thread("1"), true)).toEqual(["rename", "archive", "autoArchive", "hideForMe"]);
    expect(plan(thread("2", { archived: true }), true)).toEqual(["rename", "unarchive", "autoArchive", "hideForMe"]);
  });

  it("gives a moderator every action, each in the direction the thread's state allows", () => {
    expect(plan(thread("1", { canManage: true }))).toEqual(["rename", "archive", "autoArchive", "lock", "hide", "hideForMe"]);
    expect(plan(thread("2", { canManage: true, archived: true, locked: true, hidden: true }))).toEqual([
      "rename", "unarchive", "autoArchive", "unlock", "unhide", "hideForMe",
    ]);
  });

  it("asks before a moderator hides a thread from everyone, and only then", () => {
    expect(threadMenuAsksFirst("hide")).toBe(true);
    for (const action of ["unhide", "hideForMe", "lock", "archive", "autoArchive", "rename"] as const) {
      expect(threadMenuAsksFirst(action)).toBe(false);
    }
  });

  it("never offers the moderator's actions to someone the backend did not mark as a manager", () => {
    const actions = plan(thread("1", { locked: true }));
    expect(actions).not.toContain("lock");
    expect(actions).not.toContain("unlock");
    expect(actions).not.toContain("hide");
  });
});

describe("keys", () => {
  it("keeps a thread's composer state apart from the channel's and from other threads", () => {
    const first = threadScopeId(CHANNEL, "1".repeat(64));
    expect(first).not.toBe(CHANNEL);
    expect(first).not.toBe(threadScopeId(CHANNEL, "2".repeat(64)));
    expect(first).toBe(threadScopeId(CHANNEL, "1".repeat(64)));
  });

  it("finds a channel's sidebar rows by its id", () => {
    const rows = sidebarThreadsByChannel([{ channelId: "x", more: 1 }, { channelId: "y", more: 0 }]);
    expect(rows.get("x")?.more).toBe(1);
    expect(rows.get("z")).toBeUndefined();
  });
});
