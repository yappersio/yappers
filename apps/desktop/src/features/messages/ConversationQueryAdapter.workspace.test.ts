import { describe, expect, it, vi } from "vitest";
import type { ConversationPageResponse } from "../../bridge/backend";
import { ConversationQueryAdapter, type ConversationBridge } from "./ConversationQueryAdapter";
import { createConversationStore, conversationKey } from "./conversationStore";

const page: ConversationPageResponse = { revision: 1, messages: [], nextBeforeSeq: null, readThroughSeq: null, readThroughCreatedAtMs: null };
describe("shared direct conversation leases", () => {
  it("review regression supersedes an in-flight older read while newest is attached", async () => {
    let finishOlder!: (response: ConversationPageResponse) => void;
    const pending = new Promise<ConversationPageResponse>((resolve) => { finishOlder = resolve; });
    const getPage = vi.fn<ConversationBridge["getPage"]>()
      .mockResolvedValueOnce({ ...page, nextBeforeSeq: "10" })
      .mockReturnValueOnce(pending);
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, { getPage, markRead: vi.fn() });
    await adapter.open("account", "peer");
    const older = adapter.loadOlder("account", "peer");
    await adapter.returnToNewest("account", "peer");
    finishOlder(page);
    expect(await older).toBe(false);
    expect(store.getState().entries[conversationKey("account", "peer")]).toMatchObject({
      nextBeforeSeq: "10", older: { status: "idle" },
    });
    expect(getPage).toHaveBeenCalledTimes(2);
  });

  it("one reader closing does not suspend another reader", async () => {
    const store = createConversationStore();
    const bridge = { getPage: vi.fn<ConversationBridge["getPage"]>().mockResolvedValue(page), markRead: vi.fn<ConversationBridge["markRead"]>() };
    const adapter = new ConversationQueryAdapter(store, bridge);
    await adapter.open("account", "peer"); await adapter.open("account", "peer");
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    adapter.close("account", "peer"); await Promise.resolve();
    await adapter.invalidateNewest("account", "peer", 2); expect(bridge.getPage).toHaveBeenCalledTimes(2);
    adapter.close("account", "peer"); await Promise.resolve();
    await adapter.invalidateNewest("account", "peer", 3); expect(bridge.getPage).toHaveBeenCalledTimes(2);
  });
  it("mount-cleanup-remount preserves an in-flight shared load", async () => {
    let resolve!: (page: ConversationPageResponse) => void;
    const bridge = { getPage: vi.fn<ConversationBridge["getPage"]>().mockReturnValue(new Promise(settle => { resolve = settle; })), markRead: vi.fn<ConversationBridge["markRead"]>() };
    const store = createConversationStore(), adapter = new ConversationQueryAdapter(store, bridge);
    const first = adapter.open("account", "peer"); adapter.close("account", "peer");
    void adapter.open("account", "peer"); await Promise.resolve(); resolve(page); await first;
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    expect(store.getState().entries[conversationKey("account", "peer")]?.status).toBe("ready");
    adapter.close("account", "peer");
  });
});
