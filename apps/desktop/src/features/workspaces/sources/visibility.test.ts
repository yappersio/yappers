import { describe, expect, it, vi } from "vitest";
import { createScopedSpaceQueryStore, type ScopedChannelMessagesEntry } from "../../scopedSpaces/scopedSpaceQueryStore";
import { applyScopedInvalidation } from "../../scopedSpaces/scopedSpaceInvalidation";
import { scopedChannelMessagesKey } from "../../scopedSpaces/scopedSpaceQueryRuntime";
import { loadScopedChannelMessages } from "../../scopedSpaces/scopedChannelMessagesQuery";

vi.mock("../../scopedSpaces/scopedChannelMessagesQuery", () => ({ loadScopedChannelMessages: vi.fn() }));

describe("Workspace visible-query leases", () => {
  it("keeps a shared source active until the last reader leaves", () => {
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount("account");
    const first = store.getState().retainWorkspace("account", "messages"), second = store.getState().retainWorkspace("account", "messages");
    first(); first(); expect(store.getState().shouldRefresh("messages")).toBe(true);
    second(); expect(store.getState().shouldRefresh("messages")).toBe(false);
    const ordinary = store.getState().retain("account", "messages");
    expect(store.getState().shouldRefresh("messages")).toBe(true); ordinary();
    expect(store.getState().shouldRefresh("ordinary-unmanaged-key")).toBe(true);
  });
  it("old account cleanups cannot release a new activation's readers", () => {
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount("account");
    const old = store.getState().retainWorkspace("account", "messages");
    store.getState().reset(); store.getState().activateAccount("account");
    const current = store.getState().retainWorkspace("account", "messages"); old();
    expect(store.getState().shouldRefresh("messages")).toBe(true);
    current(); expect(store.getState().shouldRefresh("messages")).toBe(false);
    store.getState().activateAccount("another"); expect(store.getState().shouldRefresh("messages")).toBe(true);
  });
  const page: ScopedChannelMessagesEntry = { kind: "messages", spaceId: "space", channelId: "channel", status: "ready", messages: [], nextCursor: null, requestGeneration: 1, errorCode: null };
  const event = [{ kind: "spaceChannel", spaceId: "space", channelId: "channel" }] as const;
  it("invalidation refetches visible Workspace messages and drops hidden ones instead of keeping them stale", () => {
    vi.mocked(loadScopedChannelMessages).mockClear();
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount("account");
    const key = scopedChannelMessagesKey("space", "channel");
    store.getState().replace(key, page);
    const release = store.getState().retainWorkspace("account", key);
    applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(1);
    expect(store.getState().entries[key]).toBeDefined();
    release(); applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(1);
    // A non-reactive reader (a notification watcher, Space travel) now finds nothing, not the stale page.
    expect(store.getState().entries[key]).toBeUndefined();
    expect(store.getState().order).not.toContain(key);
    // The next reader loads its own page, and from then on that page is refreshed while it reads.
    const ordinary = store.getState().retain("account", key); store.getState().replace(key, page);
    applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(2); ordinary();
  });
  it("a full invalidation drops every hidden Workspace key and keeps the rest", () => {
    vi.mocked(loadScopedChannelMessages).mockClear();
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount("account");
    const hidden = scopedChannelMessagesKey("space", "hidden"), shown = scopedChannelMessagesKey("space", "shown");
    store.getState().replace(hidden, { ...page, channelId: "hidden" }); store.getState().replace(shown, { ...page, channelId: "shown" });
    store.getState().retainWorkspace("account", hidden)();
    const visible = store.getState().retainWorkspace("account", shown);
    applyScopedInvalidation(store, [], true);
    expect(store.getState().entries[hidden]).toBeUndefined();
    expect(store.getState().entries[shown]).toBeDefined();
    expect(loadScopedChannelMessages).toHaveBeenCalledTimes(1);
    expect(loadScopedChannelMessages).toHaveBeenCalledWith(store, "space", "shown");
    visible();
  });
});
