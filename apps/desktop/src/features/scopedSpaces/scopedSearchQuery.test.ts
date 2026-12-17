import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedSearchMessages,
  type ScopedMessageSearchResponse,
} from "../../bridge/scopedCategoriesBridge";

import {
  createScopedSearchStore,
  loadMoreScopedSearchResults,
  MAX_SCOPED_SEARCH_ENTRIES,
  MAX_SCOPED_SEARCH_RESULTS,
  scopedSearchKey,
  searchScopedChannelMessages,
} from "./scopedSearchQuery";

vi.mock("../../bridge/scopedCategoriesBridge", () => ({
  scopedCreateCategory: vi.fn(),
  scopedRenameCategory: vi.fn(),
  scopedArchiveCategory: vi.fn(),
  scopedMoveChannel: vi.fn(),
  scopedSearchMessages: vi.fn(),
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const KEY = scopedSearchKey(SPACE_ID, CHANNEL_ID);

function result(byte: string) {
  return {
    messageId: byte.repeat(64),
    createOperationId: byte.repeat(64),
    authorAccountId: byte.repeat(64),
    authorDeviceId: byte.repeat(64),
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

beforeEach(() => {
  vi.mocked(scopedSearchMessages).mockReset();
});

describe("searchScopedChannelMessages", () => {
  it("rejects an invalid query without ever invoking the bridge", async () => {
    const store = createScopedSearchStore();
    const outcome = await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "   ");
    expect(outcome).toEqual({ ok: false, reason: "empty" });
    expect(scopedSearchMessages).not.toHaveBeenCalled();
    expect(store.getState().entries[KEY]).toBeUndefined();
  });

  it("trims the query, invokes the bridge with a null cursor, and stores the ready results", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValue({ results: [result("1")], nextCursor: "cursor-a" });
    const outcome = await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "  hello  ");
    expect(outcome).toEqual({ ok: true });
    expect(scopedSearchMessages).toHaveBeenCalledWith(SPACE_ID, CHANNEL_ID, "hello", null, 50);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      query: "hello",
      results: [result("1")],
      nextCursor: "cursor-a",
    });
  });

  it("resets paging: a second, different query replaces whatever the first one cached", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("1")], nextCursor: "cursor-a" });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "first");

    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("2")], nextCursor: null });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "second");

    expect(store.getState().entries[KEY]).toMatchObject({
      query: "second",
      results: [result("2")],
      nextCursor: null,
    });
  });

  it("bounds the channel search cache as an LRU over entries", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValue({ results: [result("1")], nextCursor: null });
    const channel = (index: number) => index.toString(16).padStart(64, "0");
    for (let index = 0; index < MAX_SCOPED_SEARCH_ENTRIES; index += 1) {
      await searchScopedChannelMessages(store, SPACE_ID, channel(index), "hello");
    }
    await searchScopedChannelMessages(store, SPACE_ID, channel(0), "hello");
    await searchScopedChannelMessages(store, SPACE_ID, channel(MAX_SCOPED_SEARCH_ENTRIES), "hello");
    const entries = store.getState().entries;
    expect(Object.keys(entries)).toHaveLength(MAX_SCOPED_SEARCH_ENTRIES);
    expect(entries[scopedSearchKey(SPACE_ID, channel(0))]).toBeDefined();
    expect(entries[scopedSearchKey(SPACE_ID, channel(1))]).toBeUndefined();
    expect(entries[scopedSearchKey(SPACE_ID, channel(MAX_SCOPED_SEARCH_ENTRIES))]).toBeDefined();
  });

  it("keeps at most the newest result window and drains old pages from memory", async () => {
    const store = createScopedSearchStore();
    const page = (offset: number, nextCursor: string | null) => ({
      results: Array.from({ length: 50 }, (_, index) => result(String((offset + index) % 10))),
      nextCursor,
    });
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce(page(0, "cursor-1"));
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    for (let index = 1; index <= 4; index += 1) {
      vi.mocked(scopedSearchMessages).mockResolvedValueOnce(page(index * 50, index < 4 ? `cursor-${index + 1}` : null));
      await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    }
    expect(store.getState().entries[KEY]?.results).toHaveLength(MAX_SCOPED_SEARCH_RESULTS);
  });

  it("surfaces the bridge's own error code and keeps no stale results", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockRejectedValueOnce({ code: "scoped_no_channel_access" });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "error",
      errorCode: "scoped_no_channel_access",
      results: [],
    });
  });

  it("a late page for an old query is dropped once a newer query has already landed", async () => {
    const store = createScopedSearchStore();
    let resolveFirst!: (value: ScopedMessageSearchResponse) => void;
    vi.mocked(scopedSearchMessages).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveFirst = resolve;
        }),
    );
    const firstCall = searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "alpha");

    // A second, different query starts (and completes) while the first is
    // still in flight -- e.g. the user retyped and resubmitted quickly.
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("2")], nextCursor: null });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "beta");
    expect(store.getState().entries[KEY]).toMatchObject({ query: "beta", results: [result("2")] });

    // The stale first query now resolves. Its results must never overwrite
    // "beta"'s already-landed, newer ones.
    resolveFirst({ results: [result("1")], nextCursor: null });
    await firstCall;
    expect(store.getState().entries[KEY]).toMatchObject({ query: "beta", results: [result("2")] });
  });
});

describe("loadMoreScopedSearchResults", () => {
  it("is a no-op when nothing is cached yet for this channel", async () => {
    const store = createScopedSearchStore();
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    expect(scopedSearchMessages).not.toHaveBeenCalled();
  });

  it("sends one request for two loads of the same cursor before the first answers (a double click)", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("1")], nextCursor: "cursor-a" });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    vi.mocked(scopedSearchMessages).mockClear();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("2")], nextCursor: null });
    await Promise.all([
      loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID),
      loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID),
    ]);
    expect(scopedSearchMessages).toHaveBeenCalledTimes(1);
    expect(store.getState().entries[KEY]).toMatchObject({ status: "ready", results: [result("1"), result("2")] });
  });

  it("is a no-op once the last page is already loaded (nextCursor: null)", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("1")], nextCursor: null });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    vi.mocked(scopedSearchMessages).mockClear();
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    expect(scopedSearchMessages).not.toHaveBeenCalled();
  });

  it("follows the cursor through a page that legitimately comes back empty, and keeps offering more", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("1")], nextCursor: "cursor-a" });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");

    // The next page matches nothing itself, but the scan was not exhausted:
    // the backend still hands back a cursor.
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [], nextCursor: "cursor-b" });
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    expect(scopedSearchMessages).toHaveBeenLastCalledWith(SPACE_ID, CHANNEL_ID, "hello", "cursor-a", 50);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      results: [result("1")],
      nextCursor: "cursor-b",
    });

    // "More" is still offered (nextCursor !== null) and follows the cursor
    // through to a page that finally has both results and no further cursor.
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("2")], nextCursor: null });
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    expect(scopedSearchMessages).toHaveBeenLastCalledWith(SPACE_ID, CHANNEL_ID, "hello", "cursor-b", 50);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "ready",
      results: [result("1"), result("2")],
      nextCursor: null,
    });
  });

  it("on failure, keeps the already-loaded results and cursor, and surfaces an error code", async () => {
    const store = createScopedSearchStore();
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce({ results: [result("1")], nextCursor: "cursor-a" });
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");

    vi.mocked(scopedSearchMessages).mockRejectedValueOnce({ code: "scoped_network_unavailable" });
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    expect(store.getState().entries[KEY]).toMatchObject({
      status: "error",
      errorCode: "scoped_network_unavailable",
      results: [result("1")],
      nextCursor: "cursor-a",
    });
  });
});
