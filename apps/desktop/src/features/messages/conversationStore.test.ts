import { describe, expect, it, vi } from "vitest";

import type {
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";
import {
  conversationKey,
  createConversationStore,
} from "./conversationStore";
import {
  ConversationQueryAdapter,
  type ConversationBridge,
} from "./ConversationQueryAdapter";

describe("conversation query adapter", () => {
  it("uses null first, exact older cursor, and keeps decimal strings", async () => {
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(["5", "4"], "9007199254740993"))
      .mockResolvedValueOnce(page(["4", "3"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    await adapter.loadNewest("account", "peer");
    await adapter.loadOlder("account", "peer");

    expect(bridge.getPage.mock.calls).toEqual([
      ["peer", null],
      ["peer", "9007199254740993"],
    ]);
    const entry = store.getState().entries[conversationKey("account", "peer")];
    expect(entry?.messages.map((message) => message.archiveSeq)).toEqual([
      "5",
      "4",
      "3",
    ]);
    expect(entry?.nextBeforeSeq).toBeNull();
  });

  it("passes exact visible archive sequence to device-local read state", async () => {
    const bridge = bridgeMock();
    bridge.markRead.mockResolvedValue({
      revision: 12,
      readThroughSeq: "18446744073709551614",
    });
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    store.getState().activateAccount("account");

    await adapter.markVisibleRead(
      "account",
      "peer",
      "18446744073709551614",
    );

    expect(bridge.markRead).toHaveBeenCalledWith(
      "peer",
      "18446744073709551614",
    );
    expect(
      store.getState().entries[conversationKey("account", "peer")]
        ?.readThroughSeq,
    ).toBe("18446744073709551614");
  });

  it("discards late generations and responses from a previous account", async () => {
    const first = deferred<ConversationPageResponse>();
    const oldAccount = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(oldAccount.promise)
      .mockResolvedValueOnce(page(["8"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    const stale = adapter.loadNewest("account", "peer");
    expect(await adapter.loadNewest("account", "peer")).toBe(false);
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    first.resolve(page(["6"], null));
    expect(await stale).toBe(true);
    expect(
      store.getState().entries[conversationKey("account", "peer")]
        ?.messages[0]?.archiveSeq,
    ).toBe("6");

    const key = conversationKey("account", "peer");
    const oldGeneration = store.getState().beginNewest(key, "refresh");
    const currentGeneration = store.getState().beginNewest(key, "refresh");
    expect(
      store
        .getState()
        .applyNewest(key, oldGeneration, page(["7"], null), "replace"),
    ).toBe(false);
    expect(
      store
        .getState()
        .applyNewest(key, currentGeneration, page(["8"], null), "replace"),
    ).toBe(true);

    store.getState().reset();
    const previousAccount = adapter.loadNewest("old-account", "old-peer");
    store.getState().activateAccount("new-account");
    const nextAccount = adapter.loadNewest("new-account", "new-peer");
    await nextAccount;
    oldAccount.resolve(page(["9"], null));
    expect(await previousAccount).toBe(false);
    expect(store.getState().accountId).toBe("new-account");
    expect(
      store.getState().entries[
        conversationKey("new-account", "new-peer")
      ]?.messages[0]?.archiveSeq,
    ).toBe("8");
  });

  it("keeps safe messages when refresh or older pagination fails", async () => {
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(["3", "2"], "2"))
      .mockRejectedValueOnce(new Error("refresh failed"))
      .mockRejectedValueOnce(new Error("older failed"));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    await adapter.loadNewest("account", "peer");
    await adapter.loadNewest("account", "peer");
    await adapter.loadOlder("account", "peer");

    const entry = store.getState().entries[conversationKey("account", "peer")];
    expect(entry?.messages.map((message) => message.archiveSeq)).toEqual([
      "3",
      "2",
    ]);
    expect(entry?.errorCode).toBe("message_history_failed");
    expect(entry?.older).toEqual({ status: "error", cursor: "2" });
  });

  it("keeps archive disjoint and returns with a null-cursor replacement", async () => {
    const bridge = bridgeMock();
    let olderPage = 0;
    bridge.getPage.mockImplementation(async (_peer, beforeSeq) => {
      if (beforeSeq === null) {
        return olderPage === 8
          ? page(["100"], null)
          : page(["20"], "cursor-1");
      }
      olderPage += 1;
      return page(
        [String(20 - olderPage)],
        olderPage < 8 ? `cursor-${olderPage + 1}` : "cursor-9",
      );
    });
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    await adapter.loadNewest("account", "peer");
    for (let index = 0; index < 8; index += 1) {
      await adapter.loadOlder("account", "peer");
    }
    const key = conversationKey("account", "peer");
    expect(store.getState().entries[key]?.window.mode).toBe("archive");
    expect(store.getState().entries[key]?.window.pages).toHaveLength(8);

    const callsBeforeBlockedRefresh = bridge.getPage.mock.calls.length;
    expect(await adapter.loadNewest("account", "peer")).toBe(false);
    expect(bridge.getPage).toHaveBeenCalledTimes(callsBeforeBlockedRefresh);

    expect(await adapter.returnToNewest("account", "peer")).toBe(true);
    expect(bridge.getPage.mock.calls.at(-1)).toEqual(["peer", null]);
    expect(store.getState().entries[key]?.window.mode).toBe("tail");
    expect(
      store.getState().entries[key]?.messages.map(
        (message) => message.archiveSeq,
      ),
    ).toEqual(["100"]);
  });

  it("rejects an older response that settles after return to newest", async () => {
    const lateOlder = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    let olderPage = 0;
    bridge.getPage.mockImplementation(async (_peer, beforeSeq) => {
      if (beforeSeq === null) {
        return olderPage === 8
          ? page(["100"], null)
          : page(["20"], "cursor-1");
      }
      if (beforeSeq === "cursor-9") return lateOlder.promise;
      olderPage += 1;
      return page(
        [String(20 - olderPage)],
        `cursor-${olderPage + 1}`,
      );
    });
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    await adapter.loadNewest("account", "peer");
    for (let index = 0; index < 8; index += 1) {
      await adapter.loadOlder("account", "peer");
    }
    const pendingOlder = adapter.loadOlder("account", "peer");
    expect(store.getState().entries[key]?.older.status).toBe("loading");

    expect(await adapter.returnToNewest("account", "peer")).toBe(true);
    lateOlder.resolve(page(["11"], null));
    expect(await pendingOlder).toBe(false);

    expect(store.getState().entries[key]?.window.mode).toBe("tail");
    expect(store.getState().entries[key]?.older.status).toBe("idle");
    expect(
      store.getState().entries[key]?.messages.map(
        (message) => message.archiveSeq,
      ),
    ).toEqual(["100"]);
  });

  it("clears only the target entry and rejects late history generations", () => {
    const store = createConversationStore();
    const target = conversationKey("account", "peer");
    const other = conversationKey("account", "other");
    const targetLoad = store.getState().beginNewest(target, "replace");
    const otherLoad = store.getState().beginNewest(other, "replace");
    store
      .getState()
      .applyNewest(target, targetLoad, page(["3"], null), "replace");
    store
      .getState()
      .applyNewest(other, otherLoad, page(["7"], null), "replace");

    const lateLoad = store.getState().beginNewest(target, "refresh");
    const clearGeneration = store.getState().beginClear(target);
    expect(
      store
        .getState()
        .applyNewest(target, lateLoad, page(["4"], null), "refresh"),
    ).toBe(false);
    expect(
      store.getState().applyClear(target, clearGeneration, 14),
    ).toBe(true);

    expect(store.getState().entries[target]?.messages).toEqual([]);
    expect(store.getState().entries[target]?.window).toMatchObject({
      mode: "tail",
      pages: [],
      nextBeforeSeq: null,
    });
    expect(store.getState().entries[target]?.readThroughSeq).toBeNull();
    expect(
      store.getState().entries[other]?.messages[0]?.archiveSeq,
    ).toBe("7");
    expect(
      store.getState().applyClear(target, clearGeneration, 15),
    ).toBe(false);
  });
});

function bridgeMock() {
  return {
    getPage: vi.fn<ConversationBridge["getPage"]>(),
    markRead: vi.fn<ConversationBridge["markRead"]>(),
  };
}

function page(
  archiveSequences: string[],
  nextBeforeSeq: string | null,
): ConversationPageResponse {
  return {
    revision: 10,
    messages: archiveSequences.map(message),
    nextBeforeSeq,
    readThroughSeq: null,
  };
}

function message(archiveSeq: string): ConversationMessageSnapshot {
  return {
    direction: archiveSeq === "5" ? "outgoing" : "incoming",
    peerAccountId: "peer",
    deliveryId: `delivery-${archiveSeq}`,
    packetId: `packet-${archiveSeq}`,
    createdAtMs: 100,
    admittedAtMs: 101,
    archiveSeq,
    text: `message-${archiveSeq}`,
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}
