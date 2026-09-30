import { describe, expect, it } from "vitest";

import type { ScopedMessage } from "../../bridge/scopedMessageDto";

import { jumpToScopedMessage, scopedJumpStep } from "./scopedSearchJump";
import { scopedChannelMessagesKey } from "./scopedSpaceQueryRuntime";
import {
  createScopedSpaceQueryStore,
  type ScopedChannelMessagesEntry,
  type ScopedQueryStatus,
  type ScopedSpaceQueryStore,
} from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const KEY = scopedChannelMessagesKey(SPACE_ID, CHANNEL_ID);

function message(id: string): ScopedMessage {
  return {
    messageId: id,
    createOperationId: `op-${id}`,
    authorAccountId: "d".repeat(64),
    authorDeviceId: "e".repeat(64),
    createdAtMs: 1,
    edited: false,
    content: { kind: "available", text: id, attachments: [] },
    delivery: null,
    reactions: [],
    pinned: false,
    blockedAuthor: false,
    replyTo: null,
  };
}

function entry(
  ids: string[],
  nextCursor: string | null,
  status: ScopedQueryStatus = "ready",
): ScopedChannelMessagesEntry {
  return {
    kind: "messages",
    status,
    requestGeneration: 1,
    errorCode: status === "error" ? "load_failed" : null,
    spaceId: SPACE_ID,
    channelId: CHANNEL_ID,
    messages: ids.map(message),
    nextCursor,
  };
}

describe("scopedJumpStep", () => {
  it("is done when the message is loaded, or when every page is and it is not", () => {
    expect(scopedJumpStep(entry(["m1"], "c"), { messageId: "m1" }, 0, 10)).toEqual({ kind: "done", outcome: "loaded" });
    expect(scopedJumpStep(entry(["m1"], null), { messageId: "m9" }, 0, 10)).toEqual({ kind: "done", outcome: "missing" });
  });

  it("finds a message by the operation that created it, and not by an id that only looks like it", () => {
    expect(scopedJumpStep(entry(["m1"], "c"), { createOperationId: "op-m1" }, 0, 10)).toEqual({
      kind: "done",
      outcome: "loaded",
    });
    expect(scopedJumpStep(entry(["m1"], null), { createOperationId: "m1" }, 0, 10)).toEqual({
      kind: "done",
      outcome: "missing",
    });
    expect(scopedJumpStep(entry(["m1"], null), { messageId: "op-m1" }, 0, 10)).toEqual({
      kind: "done",
      outcome: "missing",
    });
  });

  it("waits for a page already in flight instead of counting it", () => {
    expect(scopedJumpStep(entry(["m1"], "c", "loadingMore"), { messageId: "m9" }, 0, 10)).toEqual({ kind: "wait" });
  });

  it("loads until the budget, then offers to keep loading", () => {
    expect(scopedJumpStep(entry(["m1"], "c"), { messageId: "m9" }, 3, 10)).toEqual({ kind: "load" });
    expect(scopedJumpStep(entry(["m1"], "c"), { messageId: "m9" }, 10, 10)).toEqual({ kind: "done", outcome: "notLoaded" });
  });

  it("fails when its own page failed or the channel is not loaded at all", () => {
    expect(scopedJumpStep(entry(["m1"], "c", "error"), { messageId: "m9" }, 1, 10)).toEqual({ kind: "done", outcome: "failed" });
    expect(scopedJumpStep(undefined, { messageId: "m9" }, 0, 10)).toEqual({ kind: "done", outcome: "failed" });
  });
});

describe("jumpToScopedMessage", () => {
  /** Serves one older page per call from `pages` (oldest last), ending with a null cursor. */
  function pager(store: ScopedSpaceQueryStore, pages: string[][]) {
    let calls = 0;
    const loadOlder = async (target: ScopedSpaceQueryStore) => {
      const current = target.getState().entries[KEY] as ScopedChannelMessagesEntry;
      const page = pages[calls] ?? [];
      calls += 1;
      target
        .getState()
        .replace(KEY, {
          ...current,
          messages: [...current.messages, ...page.map(message)],
          nextCursor: calls < pages.length ? `c${calls}` : null,
        });
    };
    return { loadOlder, calls: () => calls };
  }

  function seeded(ids: string[], nextCursor: string | null): ScopedSpaceQueryStore {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(KEY, entry(ids, nextCursor));
    return store;
  }

  const base = { spaceId: SPACE_ID, channelId: CHANNEL_ID, isCurrent: () => true };

  it("loads older pages until the message is there", async () => {
    const store = seeded(["m9"], "c0");
    const { loadOlder, calls } = pager(store, [["m8"], ["m7"], ["m6"]]);
    expect(await jumpToScopedMessage({ ...base, store, target: { messageId: "m7" }, loadOlder })).toBe("loaded");
    expect(calls()).toBe(2);
  });

  it("loads older pages until the message with this create operation is there (Show in chat)", async () => {
    const store = seeded(["m9"], "c0");
    const { loadOlder, calls } = pager(store, [["m8"], ["m7"], ["m6"]]);
    expect(await jumpToScopedMessage({ ...base, store, target: { createOperationId: "op-m7" }, loadOlder })).toBe(
      "loaded",
    );
    expect(calls()).toBe(2);
  });

  it("stops at the budget with the message still further back", async () => {
    const store = seeded(["m9"], "c0");
    const { loadOlder, calls } = pager(store, [["m8"], ["m7"], ["m6"], ["m5"]]);
    expect(await jumpToScopedMessage({ ...base, store, target: { messageId: "m5" }, loadOlder, budget: 2 })).toBe("notLoaded");
    expect(calls()).toBe(2);
  });

  it("reports a message deleted from history once every page is loaded", async () => {
    const store = seeded(["m9"], "c0");
    const { loadOlder } = pager(store, [["m8"]]);
    expect(await jumpToScopedMessage({ ...base, store, target: { messageId: "m1" }, loadOlder })).toBe("missing");
  });

  it("loads nothing once a newer jump supersedes it", async () => {
    const store = seeded(["m9"], "c0");
    const { loadOlder, calls } = pager(store, [["m8"]]);
    expect(await jumpToScopedMessage({ ...base, store, target: { messageId: "m8" }, loadOlder, isCurrent: () => false })).toBe(
      "stale",
    );
    expect(calls()).toBe(0);
  });

  it("waits for the timeline's own page load to settle, without polling", async () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace(KEY, entry(["m9"], "c0", "loadingMore"));
    const { loadOlder, calls } = pager(store, []);
    const outcome = jumpToScopedMessage({ ...base, store, target: { messageId: "m8" }, loadOlder });
    store.getState().replace(KEY, entry(["m9", "m8"], "c1"));
    expect(await outcome).toBe("loaded");
    expect(calls()).toBe(0);
  });
});
