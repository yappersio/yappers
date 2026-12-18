import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  scopedSearchMessages,
  type ScopedMessageSearchResponse,
} from "../../bridge/scopedCategoriesBridge";

import {
  createScopedSearchStore,
  loadMoreScopedSearchResults,
  loadPreviousScopedSearchResults,
  MAX_SCOPED_SEARCH_ENTRIES,
  MAX_SCOPED_SEARCH_RESULTS,
  scopedSearchKey,
  searchScopedChannelMessages,
  type ScopedSearchEntry,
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

function ranked(id: number): ScopedSearchEntry["results"][number] {
  return {
    ...result("1"),
    messageId: id.toString(16).padStart(64, "0"),
    createOperationId: id.toString(16).padStart(64, "0"),
    content: { kind: "available", text: `match ${id}` },
  } as unknown as ScopedSearchEntry["results"][number];
}

function rankedPage(start: number, count: number, nextCursor: string | null): ScopedMessageSearchResponse {
  return {
    results: Array.from({ length: count }, (_, index) => ranked(start + index)) as never,
    nextCursor,
  };
}

function readyEntry(results: ScopedSearchEntry["results"]): ScopedSearchEntry {
  return {
    status: "ready",
    query: "hello",
    results,
    nextCursor: null,
    errorCode: null,
    requestGeneration: 1,
    pages: [{ cursor: null, count: results.length }],
    before: [],
  };
}

beforeEach(() => {
  vi.mocked(scopedSearchMessages).mockReset();
});

/** A newest-first keyset backend: a cursor names the last returned match. */
function pagedMatches(matches: () => number[]) {
  return async (
    _spaceId: string,
    _channelId: string,
    _query: string,
    cursor: string | null,
    limit: number,
  ): Promise<ScopedMessageSearchResponse> => {
    const all = [...matches()].sort((left, right) => right - left);
    let start = 0;
    if (cursor !== null) {
      const at = all.indexOf(Number(cursor));
      start = at < 0 ? all.length : at + 1;
    }
    const slice = all.slice(start, start + limit);
    return {
      results: slice.map((id) => ranked(id)),
      nextCursor: start + slice.length < all.length ? String(slice.at(-1)) : null,
    };
  };
}

function resultIds(entry: ScopedSearchEntry | undefined): number[] {
  return (entry?.results ?? []).map((message) => Number.parseInt(message.messageId, 16));
}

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

  it("moves the bounded result window with each requested page and keeps a way to page back", async () => {
    const store = createScopedSearchStore();
    const pages = [
      rankedPage(1, 50, "cursor-1"),
      rankedPage(51, 50, "cursor-2"),
      rankedPage(101, 50, "cursor-3"),
      rankedPage(151, 50, "cursor-4"),
      rankedPage(201, 50, null),
    ];
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce(pages[0]!);
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    for (let index = 1; index <= 4; index += 1) {
      vi.mocked(scopedSearchMessages).mockResolvedValueOnce(pages[index]!);
      await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    }
    const windowed = store.getState().entries[KEY]!;
    expect(windowed.results).toHaveLength(MAX_SCOPED_SEARCH_RESULTS);
    expect(windowed.results[0]!.messageId).toBe(ranked(51).messageId);
    expect(windowed.results.at(-1)!.messageId).toBe(ranked(250).messageId);
    expect(windowed.before).toEqual([null]);
    expect(windowed.nextCursor).toBeNull();

    vi.mocked(scopedSearchMessages).mockResolvedValueOnce(pages[0]!);
    await loadPreviousScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    const back = store.getState().entries[KEY]!;
    expect(back.results[0]!.messageId).toBe(ranked(1).messageId);
    expect(back.results.at(-1)!.messageId).toBe(ranked(200).messageId);
    expect(back.nextCursor).toBe("cursor-4");
    expect(back.before).toEqual([]);

    // The dropped fifth page stays reachable through "More results".
    vi.mocked(scopedSearchMessages).mockResolvedValueOnce(pages[4]!);
    await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    const forward = store.getState().entries[KEY]!;
    expect(forward.results[0]!.messageId).toBe(ranked(51).messageId);
    expect(forward.results.at(-1)!.messageId).toBe(ranked(250).messageId);
  });

  it("keeps a retained open search through entry and byte pressure", () => {
    const store = createScopedSearchStore();
    const openKey = scopedSearchKey(SPACE_ID, CHANNEL_ID);
    const release = store.getState().retain(openKey);
    store.getState().replace(openKey, readyEntry([ranked(1)]));
    for (let index = 1; index <= MAX_SCOPED_SEARCH_ENTRIES + 2; index += 1) {
      store.getState().replace(scopedSearchKey(SPACE_ID, index.toString(16).padStart(64, "0")), readyEntry([ranked(index)]));
    }
    expect(store.getState().entries[openKey]).toBeDefined();
    const huge = ranked(999);
    (huge as unknown as { content: unknown }).content = { kind: "available", text: "x".repeat(1_100_000) };
    for (let index = 0; index < 5; index += 1) {
      store.getState().replace(
        scopedSearchKey(SPACE_ID, (100 + index).toString(16).padStart(64, "0")),
        readyEntry([huge]),
      );
    }
    expect(store.getState().entries[openKey]).toBeDefined();
    release();
  });

  it("keeps an in-flight search through entry and byte pressure until it answers", async () => {
    const store = createScopedSearchStore();
    let finish!: (value: ScopedMessageSearchResponse) => void;
    vi.mocked(scopedSearchMessages).mockImplementationOnce(
      () => new Promise((resolve) => { finish = resolve; }),
    );
    const searching = searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    expect(store.getState().entries[KEY]?.status).toBe("loading");
    const huge = ranked(999);
    (huge as unknown as { content: unknown }).content = { kind: "available", text: "x".repeat(1_100_000) };
    for (let index = 0; index < MAX_SCOPED_SEARCH_ENTRIES + 2; index += 1) {
      store.getState().replace(
        scopedSearchKey(SPACE_ID, (100 + index).toString(16).padStart(64, "0")),
        readyEntry(Array.from({ length: 2 }, () => huge)),
      );
    }
    expect(store.getState().entries[KEY]?.status).toBe("loading");
    finish(rankedPage(1, 50, null));
    await searching;
    expect(store.getState().entries[KEY]?.status).toBe("ready");
    expect(store.getState().entries[KEY]?.results).toHaveLength(50);
  });

  it("rebuilds the window without skipping a match inserted before paging back", async () => {
    const store = createScopedSearchStore();
    let matches = Array.from({ length: 250 }, (_, index) => index + 1);
    vi.mocked(scopedSearchMessages).mockImplementation(pagedMatches(() => matches));
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    for (let index = 0; index < 4; index += 1) {
      await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    }
    expect(resultIds(store.getState().entries[KEY])).toEqual(
      Array.from({ length: 200 }, (_, index) => 200 - index),
    );
    expect(store.getState().entries[KEY]?.before).toEqual([null]);

    matches = [...matches, 251];
    await loadPreviousScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    const entry = store.getState().entries[KEY];
    expect(resultIds(entry)).toHaveLength(200);
    expect(new Set(resultIds(entry)).size).toBe(200);
    expect(resultIds(entry)).toEqual(Array.from({ length: 200 }, (_, index) => 251 - index));
    expect(entry?.before).toEqual([]);
    expect(entry?.nextCursor).toBe("52");
  });

  it("rebuilds the window without duplicating when the newest match is deleted before paging back", async () => {
    const store = createScopedSearchStore();
    let matches = Array.from({ length: 250 }, (_, index) => index + 1);
    vi.mocked(scopedSearchMessages).mockImplementation(pagedMatches(() => matches));
    await searchScopedChannelMessages(store, SPACE_ID, CHANNEL_ID, "hello");
    for (let index = 0; index < 4; index += 1) {
      await loadMoreScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    }
    expect(resultIds(store.getState().entries[KEY])).toEqual(
      Array.from({ length: 200 }, (_, index) => 200 - index),
    );

    matches = matches.filter((id) => id !== 250);
    await loadPreviousScopedSearchResults(store, SPACE_ID, CHANNEL_ID);
    const entry = store.getState().entries[KEY];
    expect(resultIds(entry)).toHaveLength(200);
    expect(new Set(resultIds(entry)).size).toBe(200);
    expect(resultIds(entry)).toEqual(Array.from({ length: 200 }, (_, index) => 249 - index));
    expect(entry?.before).toEqual([]);
    expect(entry?.nextCursor).toBe("50");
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
