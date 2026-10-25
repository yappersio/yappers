import { describe, expect, it, vi } from "vitest";
import { createScopedSpaceQueryStore } from "../../scopedSpaces/scopedSpaceQueryStore";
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
  it("invalidation refetches visible Workspace messages but suspends hidden ones", () => {
    vi.mocked(loadScopedChannelMessages).mockClear();
    const store = createScopedSpaceQueryStore(); store.getState().activateAccount("account");
    const key = scopedChannelMessagesKey("space", "channel");
    store.getState().replace(key, { kind: "messages", spaceId: "space", channelId: "channel", status: "ready", messages: [], nextCursor: null, requestGeneration: 1, errorCode: null });
    const release = store.getState().retainWorkspace("account", key);
    const event = [{ kind: "spaceChannel", spaceId: "space", channelId: "channel" }] as const;
    applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(1);
    release(); applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(1);
    const ordinary = store.getState().retain("account", key);
    applyScopedInvalidation(store, event); expect(loadScopedChannelMessages).toHaveBeenCalledTimes(2); ordinary();
  });
});
