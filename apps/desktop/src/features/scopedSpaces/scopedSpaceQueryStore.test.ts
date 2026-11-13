import { afterEach, describe, expect, it, vi } from "vitest";

import {
  createScopedSpaceQueryStore,
  MAX_SCOPED_QUERY_ENTRIES,
  sameShownEntry,
  type ScopedChannelAccessEntry,
  type ScopedSpaceListEntry,
  type ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";
import { SCOPED_REFRESH_DELAY_MS, scopedRefreshVisible } from "./scopedRefreshPolicy";

afterEach(() => vi.useRealTimers());

function readyList(spaces: ScopedSpaceListEntry["spaces"] = []): ScopedSpaceListEntry {
  return { kind: "spaceList", status: "ready", spaces, syncing: [], requestGeneration: 1, errorCode: null };
}

describe("createScopedSpaceQueryStore", () => {
  it("starts empty", () => {
    const store = createScopedSpaceQueryStore();
    expect(store.getState()).toMatchObject({ accountId: null, entries: {}, order: [] });
  });

  it("replace writes an entry and appends its key to order", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    expect(store.getState().entries.spaceList).toEqual(readyList());
    expect(store.getState().order).toEqual(["spaceList"]);
  });

  it("replace moves an already-present key to the end of order rather than duplicating it", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("a", readyList());
    store.getState().replace("b", readyList());
    store.getState().replace("a", readyList());
    expect(store.getState().order).toEqual(["b", "a"]);
  });

  it("remove deletes the entry and its order slot, and is a no-op for an unknown key", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("a", readyList());
    store.getState().remove("a");
    expect(store.getState().entries).toEqual({});
    expect(store.getState().order).toEqual([]);

    const before = store.getState();
    store.getState().remove("missing");
    expect(store.getState()).toBe(before);
  });

  it("activateAccount resets entries on a real switch and is a no-op for the same account", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().activateAccount("account-a");
    expect(store.getState().entries.spaceList).toBeDefined();

    store.getState().activateAccount("account-b");
    expect(store.getState().entries).toEqual({});
    expect(store.getState().accountId).toBe("account-b");
  });

  it("reset clears the account and every entry", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().reset();
    expect(store.getState()).toMatchObject({ accountId: null, entries: {}, order: [] });
  });

  it("bounds total entries, evicting the least-recently-replaced key first", () => {
    const store = createScopedSpaceQueryStore();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      store.getState().replace(`key-${index}`, readyList());
    }
    expect(Object.keys(store.getState().entries)).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
    expect(store.getState().entries["key-0"]).toBeUndefined();
    expect(store.getState().entries[`key-${MAX_SCOPED_QUERY_ENTRIES}`]).toBeDefined();
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });

  // ADR 0055 plan slice S36b.
  it("holds a Space's roles like any other entry, and drops them on an account switch", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const roles: ScopedSpaceRolesEntry = {
      kind: "roles",
      spaceId: "space",
      status: "ready",
      offers: [],
      roles: [
        {
          roleId: "role",
          name: "Moderators",
          permissions: ["kick"],
          color: null,
          badge: null,
          hoist: false,
          memberCount: 1,
        },
      ],
      requestGeneration: 1,
      errorCode: null,
    };
    store.getState().replace("roles:space", roles);
    expect(store.getState().entries["roles:space"]).toEqual(roles);

    store.getState().activateAccount("account-b");
    expect(store.getState().entries["roles:space"]).toBeUndefined();
  });

  // ADR 0055 plan slice S36c.
  it("holds each channel's access list apart, and drops them on an account switch", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const access = (channelId: string): ScopedChannelAccessEntry => ({
      kind: "channelAccess",
      spaceId: "space",
      channelId,
      status: "ready",
      grants: [{ grantId: `grant-${channelId}`, grantee: { kind: "everyone" }, mode: "read_only" }],
      requestGeneration: 1,
      errorCode: null,
    });
    store.getState().replace("channelAccess:space:news", access("news"));
    store.getState().replace("channelAccess:space:staff", access("staff"));
    expect(store.getState().entries["channelAccess:space:news"]).toEqual(access("news"));
    expect(store.getState().entries["channelAccess:space:staff"]).toEqual(access("staff"));

    store.getState().activateAccount("account-b");
    expect(store.getState().entries).toEqual({});
  });

  it("touching an existing key does not count twice against the bound", () => {
    const store = createScopedSpaceQueryStore();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES; index += 1) {
      store.getState().replace(`key-${index}`, readyList());
    }
    store.getState().replace("key-0", readyList([]));
    expect(Object.keys(store.getState().entries)).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
    expect(store.getState().entries["key-0"]).toBeDefined();
  });

  it("keeps the Space list while prefetch writes more than the cache bound", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 20; index += 1) {
      store.getState().replace(`channels:${index}`, readyList());
    }
    expect(store.getState().entries.spaceList).toBeDefined();
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });

  it("keeps a visible query until its last reader releases it", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const first = store.getState().retain("account-a", "visible");
    const second = store.getState().retain("account-a", "visible");
    store.getState().replace("visible", readyList());
    first();
    first();
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      store.getState().replace(`prefetch-${index}`, readyList());
    }
    expect(store.getState().entries.visible).toBeDefined();
    second();
    store.getState().replace("next", readyList());
    expect(store.getState().entries.visible).toBeUndefined();
  });

  it("does not apply an old account's visible leases to the new account", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const release = store.getState().retain("account-a", "visible");
    store.getState().activateAccount("account-b");
    store.getState().replace("visible", readyList());
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES; index += 1) {
      store.getState().replace(`prefetch-${index}`, readyList());
    }
    expect(store.getState().entries.visible).toBeUndefined();
    release();
  });

  it("allows visible keys to exceed the cache target rather than evicting an on-screen query", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    const releases: (() => void)[] = [];
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES + 1; index += 1) {
      const key = `visible-${index}`;
      releases.push(store.getState().retain("account-a", key));
      store.getState().replace(key, readyList());
    }
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES + 1);
    releases.forEach((release) => release());
    store.getState().replace("next", readyList());
    expect(store.getState().order).toHaveLength(MAX_SCOPED_QUERY_ENTRIES);
  });
});

describe("scoped query store background refresh lifecycle", () => {
  it("keeps fast cached empty reads quiet and preserves their data references", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    const previous = readyList();
    store.getState().replace("spaceList", previous);
    store.getState().replace("spaceList", { ...previous, status: "loading", requestGeneration: 2 });
    const marker = store.getState().entries.spaceList as ScopedSpaceListEntry;
    expect(marker.status).toBe("refreshing");
    expect(scopedRefreshVisible(marker)).toBe(false);
    expect(marker.requestGeneration).toBe(2);
    expect(marker.spaces).toBe(previous.spaces);
    expect(marker.syncing).toBe(previous.syncing);
    vi.advanceTimersByTime(100);
    store.getState().replace("spaceList", { ...marker, status: "ready" });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(store.getState().entries.spaceList.status).toBe("ready");
    expect(scopedRefreshVisible(store.getState().entries.spaceList)).toBe(false);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("tells no subscriber of a quiet marker over shown data, only of its result or reveal", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    const shown = readyList([]);
    store.getState().replace("spaceList", shown);
    const notified = vi.fn();
    store.subscribe(notified);
    store.getState().replace("spaceList", { ...shown, status: "refreshing", requestGeneration: 2 });
    expect(notified).not.toHaveBeenCalled();
    // Fetch actions still read the marker's generation.
    expect(store.getState().entries.spaceList).toMatchObject({ status: "refreshing", refreshVisible: false, requestGeneration: 2 });
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(notified).toHaveBeenCalledOnce();
    expect(store.getState().entries.spaceList).toMatchObject({ status: "refreshing", refreshVisible: true, requestGeneration: 2 });
    store.getState().replace("spaceList", { ...shown, requestGeneration: 2 });
    expect(notified).toHaveBeenCalledTimes(2);
  });

  it("tells subscribers of a marker that changes what is shown or leaves an error", () => {
    const store = createScopedSpaceQueryStore();
    const shown = readyList([]);
    store.getState().replace("spaceList", { ...shown, status: "error", errorCode: "failed" });
    const notified = vi.fn();
    store.subscribe(notified);
    store.getState().replace("spaceList", { ...shown, status: "refreshing", requestGeneration: 2 });
    expect(notified).toHaveBeenCalledOnce();
    store.getState().replace("spaceList", { ...shown, requestGeneration: 2 });
    // Different rows under the marker: a read that changes what is shown.
    const other = [{ spaceId: "space-other" }] as unknown as ScopedSpaceListEntry["spaces"];
    store.getState().replace("spaceList", { ...shown, spaces: other, status: "refreshing", requestGeneration: 3 });
    expect(notified).toHaveBeenCalledTimes(3);
  });

  it("reveals a slow refresh after one second without reordering cached keys", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing", requestGeneration: 2 });
    store.getState().replace("channels:other", readyList());
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS - 1);
    expect(scopedRefreshVisible(store.getState().entries.spaceList)).toBe(false);
    vi.advanceTimersByTime(1);
    expect(store.getState().entries.spaceList).toMatchObject({ status: "refreshing", refreshVisible: true, requestGeneration: 2 });
    expect(store.getState().order).toEqual(["spaceList", "channels:other"]);
  });

  it("cancels the delayed status when a query is removed", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing" });
    store.getState().remove("spaceList");
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(store.getState().entries.spaceList).toBeUndefined();
  });

  it.each(["reset", "account switch"])("cancels all delayed statuses on %s", (change) => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing" });
    if (change === "reset") store.getState().reset();
    else store.getState().activateAccount("account-b");
    expect(vi.getTimerCount()).toBe(0);
    const current = readyList();
    store.getState().replace("spaceList", current);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(store.getState().entries.spaceList).toBe(current);
  });

  it("keeps a same-account activation from cancelling an in-flight refresh", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().activateAccount("account-a");
    store.getState().replace("spaceList", readyList());
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing" });
    store.getState().activateAccount("account-a");
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(scopedRefreshVisible(store.getState().entries.spaceList)).toBe(true);
  });

  it("cancels an evicted query's timer while keeping the pinned list", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    store.getState().replace("channels:old", readyList());
    store.getState().replace("channels:old", { ...readyList(), status: "refreshing" });
    for (let index = 0; index < MAX_SCOPED_QUERY_ENTRIES; index += 1) {
      store.getState().replace(`channels:prefetch-${index}`, readyList());
    }
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(store.getState().entries["channels:old"]).toBeUndefined();
    expect(store.getState().entries.spaceList).toBeDefined();
  });

  it("never applies the delayed marker of a superseded request", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing", requestGeneration: 2 });
    vi.advanceTimersByTime(900);
    store.getState().replace("spaceList", { ...readyList(), status: "refreshing", requestGeneration: 3 });
    vi.advanceTimersByTime(100);
    expect(store.getState().entries.spaceList).toMatchObject({ status: "refreshing", refreshVisible: false, requestGeneration: 3 });
    vi.advanceTimersByTime(900);
    expect(store.getState().entries.spaceList).toMatchObject({ status: "refreshing", refreshVisible: true, requestGeneration: 3 });
  });

  it("keeps older-page loading distinct from quiet newest-page refreshes", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    const entry = {
      kind: "messages" as const, spaceId: "space", channelId: "channel", status: "loadingMore" as const,
      messages: [], nextCursor: "older", requestGeneration: 1, errorCode: null,
    };
    store.getState().replace("messages:space:channel", entry);
    store.getState().replace("messages:space:channel", { ...entry, status: "refreshing" });
    expect(store.getState().entries["messages:space:channel"].status).toBe("loadingMore");
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe("sameShownEntry", () => {
  it("draws a quiet background read over the same data like the settled entry", () => {
    vi.useFakeTimers();
    const store = createScopedSpaceQueryStore();
    const spaces = readyList().spaces;
    store.getState().replace("spaceList", readyList(spaces));
    const settled = store.getState().entries.spaceList;
    store.getState().replace("spaceList", { ...readyList(spaces), status: "refreshing", requestGeneration: 2 });
    const quiet = store.getState().entries.spaceList;
    expect(quiet).toMatchObject({ status: "refreshing", refreshVisible: false });
    expect(sameShownEntry(settled, quiet)).toBe(true);
    vi.advanceTimersByTime(SCOPED_REFRESH_DELAY_MS);
    expect(sameShownEntry(quiet, store.getState().entries.spaceList)).toBe(false);
  });

  it("keeps the data of a read that brings back what is held", () => {
    const store = createScopedSpaceQueryStore();
    store.getState().replace("spaceList", readyList());
    const held = store.getState().entries.spaceList;
    store.getState().replace("spaceList", { ...readyList(), requestGeneration: 2 });
    const read = store.getState().entries.spaceList;
    expect(read).not.toBe(held);
    expect(read.kind === "spaceList" && held.kind === "spaceList" && read.spaces === held.spaces).toBe(true);
    expect(sameShownEntry(held, read)).toBe(true);
  });

  it("tells new data, a new status and another kind apart", () => {
    const settled = readyList();
    expect(sameShownEntry(settled, readyList([]))).toBe(false);
    expect(sameShownEntry(settled, { ...settled, status: "error", errorCode: "x" })).toBe(false);
    expect(sameShownEntry(settled, { ...settled, status: "refreshing" })).toBe(false);
    expect(sameShownEntry(settled, null)).toBe(false);
    expect(sameShownEntry(null, null)).toBe(true);
  });
});
