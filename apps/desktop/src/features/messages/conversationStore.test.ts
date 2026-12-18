import { describe, expect, it, vi } from "vitest";

import type {
  ConversationAroundResponse,
  ConversationMessageSnapshot,
  ConversationPageResponse,
  PacketDeliveryResponse,
} from "../../bridge/backend";
import { createSendQueue, visiblePendingRows } from "../../state/sendQueue";
import { TimelinePosition } from "../../shared/ui/composite/timeline/TimelinePosition";
import {
  conversationKey,
  createConversationStore,
} from "./conversationStore";
import {
  ConversationQueryAdapter,
  type ConversationBridge,
} from "./ConversationQueryAdapter";
import { directSendDependencies } from "./directSendQueue";

describe("conversation query adapter", () => {
  it("review regression catches up with a DM arriving after the final newer page captured its response", async () => {
    const bridge = bridgeMock();
    const reply = deferred<ConversationAroundResponse>();
    const getAround = vi.fn<NonNullable<ConversationBridge["getAround"]>>().mockReturnValueOnce(reply.promise);
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    store.getState().activateAccount("account");
    const archive = operation(store.getState().beginNewest(key, "around"));
    expect(store.getState().applyAround(key, archive, { ...page(["2049", "2048"], "2048"), hasNewer: true })).toBe(true);
    const adapter = new ConversationQueryAdapter(store, { ...bridge, getAround });
    await adapter.open("account", "peer");

    const snapshot = { ...page(["2050", "2049", "2048"], "2048"), revision: 2050, hasNewer: false };
    bridge.getPage.mockResolvedValueOnce({ ...page(["2051", "2050", "2049"], "2049"), revision: 2051 });
    const returning = adapter.loadNewer("account", "peer");
    expect(getAround).toHaveBeenCalledExactlyOnceWith("peer", "delivery-2049");
    await adapter.invalidateNewest("account", "peer", 2051);
    expect(store.getState().entries[key]?.window.mode).toBe("archive");
    expect(bridge.getPage).not.toHaveBeenCalled();
    reply.resolve(snapshot);

    expect(await returning).toBe(true);
    expect(store.getState().entries[key]?.window.mode).toBe("tail");
    await vi.waitFor(() => expect(store.getState().entries[key]?.messages[0]?.archiveSeq).toBe("2051"));
    expect(bridge.getPage).toHaveBeenCalledExactlyOnceWith("peer", null);
  });

  it("review regression catches up with an incoming DM after a captured jump response", async () => {
    const bridge = bridgeMock();
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedArchive(store, key);
    const adapter = new ConversationQueryAdapter(store, bridge);
    await adapter.open("account", "peer");
    const snapshot = { ...page(["2050"], "2050"), revision: 2050 };
    const reply = deferred<ConversationPageResponse>();
    bridge.getPage.mockReturnValueOnce(reply.promise).mockResolvedValueOnce({
      ...page(["2051", "2050"], "2050"), revision: 2051,
    });

    const jump = adapter.returnToNewest("account", "peer");
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    await adapter.refreshForNotice("account", "peer");
    await adapter.invalidateNewest("account", "peer", 2051);
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    reply.resolve(snapshot);

    expect(await jump).toBe(true);
    await vi.waitFor(() => expect(store.getState().entries[key]?.messages[0]?.archiveSeq).toBe("2051"));
    expect(store.getState().entries[key]?.window.mode).toBe("tail");
    expect(bridge.getPage).toHaveBeenCalledTimes(2);
  });

  it("coalesces invalidations with one trailing read of the latest revision", async () => {
    const bridge = bridgeMock(), first = deferred<ConversationPageResponse>();
    bridge.getPage.mockReturnValueOnce(first.promise).mockResolvedValue(page(["20"], null));
    const store = createConversationStore(), adapter = new ConversationQueryAdapter(store, bridge);
    const initial = adapter.open("account", "peer");
    const updates = [2, 3, 4].map(rev => adapter.invalidateNewest("account", "peer", rev));
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    first.resolve(page(["10"], null));
    await initial;
    await Promise.all(updates);
    expect(bridge.getPage).toHaveBeenCalledTimes(2);
    expect(store.getState().entries[conversationKey("account", "peer")]).toMatchObject({
      status: "ready", newestInvalidationRevision: 4, messages: [{ archiveSeq: "20" }],
    });
  });
  it("applies a confirmed delete only to its current account and rejects older in-flight pages", () => {
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedTail(store, key, ["5", "4"], null);
    const generation = operation(store.getState().beginNewest(key, "refresh"));
    expect(store.getState().applyDeletedMessage("other-account", "peer", "delivery-5"))
      .toBe(false);
    expect(store.getState().applyDeletedMessage("account", "peer", "delivery-5"))
      .toBe(true);
    expect(store.getState().entries[key]?.messages.map((row) => row.archiveSeq)).toEqual(["4"]);
    expect(store.getState().applyNewest(key, generation, page(["5", "4"], null), "refresh"))
      .toBe(false);
    store.getState().activateAccount("other-account");
    expect(store.getState().applyDeletedMessage("account", "peer", "delivery-4"))
      .toBe(false);
    expect(store.getState().entries).toEqual({});
  });
  it("preserves the shared read watermark across older pages and stale refreshes", async () => {
    const bridge = bridgeMock();
    bridge.getPage.mockResolvedValueOnce({ ...page(["5"], "4"), readThroughCreatedAtMs: 2000 })
      .mockResolvedValueOnce({ ...page(["4"], null), readThroughCreatedAtMs: 1000 })
      .mockResolvedValueOnce({ ...page(["6"], null), readThroughCreatedAtMs: null });
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    await adapter.loadNewest("account", "peer");
    await adapter.loadOlder("account", "peer");
    await adapter.refreshNewest("account", "peer");
    expect(store.getState().entries[conversationKey("account", "peer")]?.readThroughCreatedAtMs)
      .toBe(2000);
  });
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
    const oldGeneration = operation(
      store.getState().beginNewest(key, "refresh"),
    );
    const currentGeneration = operation(
      store.getState().beginNewest(key, "refresh"),
    );
    expect(
      store
        .getState()
        .applyNewest(key, oldGeneration, page(["7"], null), "refresh"),
    ).toBe(false);
    expect(
      store
        .getState()
        .applyNewest(key, currentGeneration, page(["8"], null), "refresh"),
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
      .mockRejectedValueOnce({ code: "platform_vault_unavailable" })
      .mockRejectedValueOnce({ code: "platform_vault_access_failed" });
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
    expect(entry?.errorCode).toBe("platform_vault_unavailable");
    expect(entry?.older).toEqual({
      status: "error",
      cursor: "2",
      code: "platform_vault_access_failed",
    });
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

  it("rejects deferred older success after a capped refresh shifts the frontier", async () => {
    const lateOlder = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(sequences(900, 800), "101"))
      .mockReturnValueOnce(lateOlder.promise)
      .mockResolvedValueOnce(page(sequences(950, 51), "900"));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    await adapter.loadNewest("account", "peer");
    const pendingOlder = adapter.loadOlder("account", "peer");
    await adapter.loadNewest("account", "peer");
    expect(store.getState().entries[key]?.nextBeforeSeq).toBe("151");
    expect(store.getState().entries[key]?.older.status).toBe("idle");

    lateOlder.resolve(page(sequences(100, 50), "51"));
    expect(await pendingOlder).toBe(false);
    expect(store.getState().entries[key]?.window.mode).toBe("tail");
    expect(store.getState().entries[key]?.messages).toHaveLength(800);
    expect(store.getState().entries[key]?.messages.at(-1)?.archiveSeq).toBe(
      "151",
    );
  });

  it("rejects deferred older failure after a capped refresh shifts the frontier", async () => {
    const lateOlder = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(sequences(900, 800), "101"))
      .mockReturnValueOnce(lateOlder.promise)
      .mockResolvedValueOnce(page(sequences(950, 51), "900"));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    await adapter.loadNewest("account", "peer");
    const pendingOlder = adapter.loadOlder("account", "peer");
    await adapter.loadNewest("account", "peer");
    lateOlder.reject(new Error("stale older failed"));

    expect(await pendingOlder).toBe(false);
    expect(store.getState().entries[key]?.older).toEqual({ status: "idle" });
    expect(store.getState().entries[key]?.nextBeforeSeq).toBe("151");
  });

  it("accepts deferred older success when refresh preserves the frontier", async () => {
    const lateOlder = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(["5", "4"], "4"))
      .mockReturnValueOnce(lateOlder.promise)
      .mockResolvedValueOnce(page(["6", "5"], "5"));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    await adapter.loadNewest("account", "peer");
    const pendingOlder = adapter.loadOlder("account", "peer");
    await adapter.loadNewest("account", "peer");
    expect(store.getState().entries[key]?.nextBeforeSeq).toBe("4");
    expect(store.getState().entries[key]?.older.status).toBe("loading");

    lateOlder.resolve(page(["3", "2"], null));
    expect(await pendingOlder).toBe(true);
    expect(
      store.getState().entries[key]?.messages.map(
        (entry) => entry.archiveSeq,
      ),
    ).toEqual(["6", "5", "4", "3", "2"]);
  });

  it("does not let a superseded older settlement clean the newer token", () => {
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedTail(store, key, ["5", "4"], "4");
    const first = operation(store.getState().beginOlder(key, "4"));
    const second = operation(store.getState().beginOlder(key, "4"));

    expect(
      store.getState().applyOlder(key, first, "4", page(["3"], null)),
    ).toBe(false);
    expect(store.getState().entries[key]?.older).toEqual({
      status: "loading",
      generation: second,
      cursor: "4",
    });
    expect(
      store.getState().failOlder(key, first, "4", "backend_unavailable"),
    ).toBe(false);
    expect(
      store.getState().applyOlder(key, second, "4", page(["3"], null)),
    ).toBe(true);
    expect(
      store.getState().applyOlder(key, second, "4", page(["2"], null)),
    ).toBe(false);
  });

  it("keeps archive usable after return-to-newest replacement fails", async () => {
    const lateOlder = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockReturnValueOnce(lateOlder.promise)
      .mockRejectedValueOnce({ code: "platform_vault_access_failed" });
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedArchive(store, key);
    const adapter = new ConversationQueryAdapter(store, bridge);
    const before = store.getState().entries[key]?.messages;

    const pendingOlder = adapter.loadOlder("account", "peer");
    expect(await adapter.returnToNewest("account", "peer")).toBe(true);
    lateOlder.resolve(page(["11"], null));
    expect(await pendingOlder).toBe(false);

    expect(store.getState().entries[key]?.window.mode).toBe("archive");
    expect(store.getState().entries[key]?.messages).toEqual(before);
    expect(store.getState().entries[key]?.errorCode).toBe(
      "platform_vault_access_failed",
    );
    expect(store.getState().entries[key]?.newestFailureStrategy).toBe("replace");
    expect(store.getState().entries[key]?.older.status).toBe("idle");
    expect(
      store
        .getState()
        .beginOlder(
          key,
          store.getState().entries[key]?.nextBeforeSeq ?? "",
        ),
    ).not.toBeNull();
  });

  it.each(["initial first", "confirmation first", "initial fails before confirmation"] as const)(
    "follows a confirmed send from evicted history when the %s response arrives",
    async (order) => {
      const initial = deferred<ConversationPageResponse>();
      const confirmed = deferred<ConversationPageResponse>();
      const bridge = bridgeMock();
      bridge.getPage.mockReturnValueOnce(initial.promise).mockReturnValueOnce(confirmed.promise);
      const store = createConversationStore();
      const key = conversationKey("account", "peer");
      seedArchive(store, key);
      const adapter = new ConversationQueryAdapter(store, bridge);
      const position = new TimelinePosition(undefined, true);
      const viewport = { scrollTop: 350, scrollHeight: 1800, clientHeight: 600 };
      const layout = () => position.reconcile(viewport, 20, null, false, () => null);
      layout();
      viewport.scrollTop = 350;
      position.reconcile(viewport, 20, "down", false, () => null);
      const request = {};
      position.follow(request, true);
      const first = adapter.returnToNewest("account", "peer").then((handled) => {
        position.finishNewest(request, handled && store.getState().entries[key]?.window.mode === "tail");
      });
      if (order === "initial fails before confirmation") {
        initial.reject({ code: "backend_unavailable" });
        await first;
        expect(position.awaitingNewest).toBe(false);
        expect(position.followingWriter).toBe(true);
      }
      const afterSend = adapter.refreshAfterSend("account", "peer");
      expect(bridge.getPage).toHaveBeenCalledTimes(2);

      if (order === "initial first") {
        initial.resolve(page(["100"], null));
        // Let the obsolete reply run while the confirmed replacement is still held.
        await new Promise((resolve) => setTimeout(resolve, 0));
        expect(position.awaitingNewest).toBe(true);
        expect(viewport.scrollTop).toBe(350);
      }
      confirmed.resolve(page(["101", "100"], null));
      expect(await afterSend).toBe(true);
      position.windowChanged(store.getState().entries[key]?.window.mode === "archive");
      layout();
      if (order === "confirmation first") initial.resolve(page(["100"], null));
      await first;
      layout();

      expect(store.getState().entries[key]?.messages[0]?.archiveSeq).toBe("101");
      expect(position.atNewest).toBe(true);
      expect(viewport.scrollTop).toBe(1200);
    },
  );

  it("blocks history operations across the clear barrier", async () => {
    const bridge = bridgeMock();
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedArchive(store, key);
    const older = operation(
      store
        .getState()
        .beginOlder(
          key,
          store.getState().entries[key]?.nextBeforeSeq ?? "",
        ),
    );
    const read = operation(store.getState().beginRead(key, "12"));
    const clear = store.getState().beginClear(key);
    const adapter = new ConversationQueryAdapter(store, bridge);

    expect(store.getState().entries[key]?.older.status).toBe("idle");
    expect(store.getState().entries[key]?.read.status).toBe("idle");
    expect(await adapter.loadNewest("account", "peer")).toBe(false);
    expect(await adapter.loadOlder("account", "peer")).toBe(false);
    expect(await adapter.returnToNewest("account", "peer")).toBe(false);
    expect(await adapter.markVisibleRead("account", "peer", "12")).toBe(false);
    expect(bridge.getPage).not.toHaveBeenCalled();
    expect(bridge.markRead).not.toHaveBeenCalled();

    expect(store.getState().applyClear(key, clear, 20)).toBe(true);
    expect(store.getState().applyClear(key, clear, 21)).toBe(false);
    expect(
      store.getState().applyOlder(key, older, "cursor-9", page(["11"], null)),
    ).toBe(false);
    expect(
      store.getState().applyRead(key, read, "12", {
        revision: 21,
        readThroughSeq: "12",
      }),
    ).toBe(false);
  });

  it("restores usable history statuses after clear failure", async () => {
    const bridge = bridgeMock();
    bridge.getPage.mockResolvedValue(page(["3"], null));
    const store = createConversationStore();
    const key = conversationKey("account", "peer");
    seedTail(store, key, ["5", "4"], "4");
    const clear = store.getState().beginClear(key);

    expect(store.getState().failClear(key, clear)).toBe(true);
    expect(store.getState().entries[key]?.status).toBe("ready");
    expect(store.getState().entries[key]?.older.status).toBe("idle");
    expect(store.getState().entries[key]?.read.status).toBe("idle");
    expect(store.getState().entries[key]?.messages.map((item) => item.archiveSeq)).toEqual([
      "5",
      "4",
    ]);

    const adapter = new ConversationQueryAdapter(store, bridge);
    expect(await adapter.loadOlder("account", "peer")).toBe(true);
    expect(store.getState().entries[key]?.messages.at(-1)?.archiveSeq).toBe(
      "3",
    );
  });

  it("keeps a loaded empty conversation usable after clear failure", async () => {
    const bridge = bridgeMock();
    bridge.getPage.mockResolvedValue(page([], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    expect(await adapter.loadNewest("account", "peer")).toBe(true);
    expect(store.getState().entries[key]?.status).toBe("ready");
    const clear = store.getState().beginClear(key);
    expect(store.getState().entries[key]?.status).toBe("ready");

    expect(store.getState().failClear(key, clear)).toBe(true);
    expect(store.getState().entries[key]?.status).toBe("ready");
    expect(await adapter.loadNewest("account", "peer")).toBe(true);
    expect(bridge.getPage).toHaveBeenCalledTimes(2);

    const neverLoaded = conversationKey("account", "never-loaded");
    const neverLoadedClear = store.getState().beginClear(neverLoaded);
    expect(store.getState().entries[neverLoaded]?.status).toBe("idle");
    expect(store.getState().failClear(neverLoaded, neverLoadedClear)).toBe(true);
    expect(store.getState().entries[neverLoaded]?.status).toBe("idle");
  });

  it("rejects reset-to-same-account ABA with non-reused operation ids", async () => {
    const stale = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockReturnValueOnce(stale.promise)
      .mockResolvedValueOnce(page(["20"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    const oldRequest = adapter.loadNewest("account", "peer");
    store.getState().reset();
    store.getState().activateAccount("account");
    expect(await adapter.loadNewest("account", "peer")).toBe(true);
    stale.resolve(page(["10"], null));
    expect(await oldRequest).toBe(false);
    expect(
      store.getState().entries[key]?.messages.map((item) => item.archiveSeq),
    ).toEqual(["20"]);
  });

  it("marks hidden conversations stale without fetching until opened", async () => {
    const bridge = bridgeMock();
    bridge.getPage
      .mockResolvedValueOnce(page(["10"], null))
      .mockResolvedValueOnce(page(["12"], null))
      .mockResolvedValueOnce(page(["13"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    expect(await adapter.open("account", "peer")).toBe(true);
    adapter.close("account", "peer");
    expect(await adapter.invalidateNewest("account", "peer", 7)).toBe(false);
    expect(bridge.getPage).toHaveBeenCalledOnce();

    expect(await adapter.open("account", "peer")).toBe(true);
    expect(bridge.getPage).toHaveBeenCalledTimes(2);
    expect(
      store.getState().entries[conversationKey("account", "peer")]
        ?.newestInvalidationRevision,
    ).toBe(7);

    adapter.close("account", "peer");
    expect(await adapter.open("account", "peer")).toBe(true);
    expect(bridge.getPage).toHaveBeenCalledTimes(3);
  });

  it("does not retain hidden invalidations for conversations never queried", async () => {
    const bridge = bridgeMock();
    bridge.getPage.mockResolvedValue(page(["12"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    expect(await adapter.invalidateNewest("account", "peer", 7)).toBe(false);
    expect(await adapter.open("account", "peer")).toBe(true);
    expect(
      store.getState().entries[conversationKey("account", "peer")]
        ?.newestInvalidationRevision,
    ).toBe(-1);
  });

  it("runs one trailing load when a confirmed send asks while a load runs, which clears its pending row", async () => {
    const bridge = bridgeMock();
    const running = deferred<ConversationPageResponse>();
    bridge.getPage
      .mockReturnValueOnce(running.promise)
      .mockResolvedValueOnce(page(["6", "4"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");
    const queue = createSendQueue(
      directSendDependencies(
        async (): Promise<PacketDeliveryResponse> => ({
          revision: 11,
          snapshot: null,
          accountId: "account",
          peerAccountId: "peer",
          deliveryId: "delivery-6",
          packetId: "packet-6",
          deliveryPath: "direct_receipt",
          receiptVerified: true,
          outboxPending: false,
          deliveryStateDegraded: false,
          snapshotRefreshFailed: false,
        }),
        (target) => void adapter.refreshNewest(target.accountId, target.peerAccountId),
      ),
    );

    // A load is running (an open, an event) when the send is confirmed.
    const first = adapter.loadNewest("account", "peer");
    const localId = queue.enqueue({ accountId: "account", peerAccountId: "peer" }, "message-6");
    await vi.waitFor(() => expect(queue.store.getState().status[localId]?.state).toBe("sent"));
    expect(bridge.getPage).toHaveBeenCalledTimes(1);

    // The running load answers without the new message; the trailing one brings it.
    running.resolve(page(["4"], null));
    await first;
    await vi.waitFor(() => expect(bridge.getPage).toHaveBeenCalledTimes(2));
    await vi.waitFor(() =>
      expect(store.getState().entries[key]?.messages.map((entry) => entry.deliveryId)).toContain("delivery-6"),
    );
    const { rows, status } = queue.store.getState();
    const deliveryIds = new Set(store.getState().entries[key]?.messages.map((entry) => entry.deliveryId));
    expect(visiblePendingRows(rows[key] ?? [], status, deliveryIds)).toEqual([]);
  });

  it("reads the newest invalidation after the active read", async () => {
    const older = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage
      .mockReturnValueOnce(older.promise)
      .mockResolvedValueOnce(page(["20"], null));
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);
    const key = conversationKey("account", "peer");

    const initial = adapter.open("account", "peer");
    const trailing = adapter.invalidateNewest("account", "peer", 11);
    expect(bridge.getPage).toHaveBeenCalledTimes(1);
    older.resolve(page(["10"], null));

    expect(await initial).toBe(true);
    expect(await trailing).toBe(true);
    expect(
      store.getState().entries[key]?.messages.map((item) => item.archiveSeq),
    ).toEqual(["20"]);
    expect(
      store.getState().entries[key]?.newestInvalidationRevision,
    ).toBe(11);
  });

  it("preserves one in-flight request across an immediate strict-mode remount", async () => {
    const request = deferred<ConversationPageResponse>();
    const bridge = bridgeMock();
    bridge.getPage.mockReturnValue(request.promise);
    const store = createConversationStore();
    const adapter = new ConversationQueryAdapter(store, bridge);

    const firstMount = adapter.open("account", "peer");
    adapter.close("account", "peer");
    const secondMount = adapter.open("account", "peer");
    await Promise.resolve();
    request.resolve(page(["10"], null));

    expect(await firstMount).toBe(true);
    expect(await secondMount).toBe(false);
    expect(bridge.getPage).toHaveBeenCalledOnce();
  });

  it("clears only the target entry and rejects late history generations", () => {
    const store = createConversationStore();
    const target = conversationKey("account", "peer");
    const other = conversationKey("account", "other");
    const targetLoad = operation(
      store.getState().beginNewest(target, "replace"),
    );
    const otherLoad = operation(
      store.getState().beginNewest(other, "replace"),
    );
    store
      .getState()
      .applyNewest(target, targetLoad, page(["3"], null), "replace");
    store
      .getState()
      .applyNewest(other, otherLoad, page(["7"], null), "replace");

    const lateLoad = operation(
      store.getState().beginNewest(target, "refresh"),
    );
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
    readThroughSeq: null, readThroughCreatedAtMs: null,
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
    pageCursor: archiveSeq,
    text: `message-${archiveSeq}`,
    replyTo: null,
    attachments: [],
  };
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, reject, resolve };
}

function operation(value: number | null): number {
  if (value === null) throw new Error("expected_operation");
  return value;
}

function sequences(highest: number, count: number): string[] {
  return Array.from({ length: count }, (_, index) =>
    String(highest - index),
  );
}

function seedTail(
  store: ReturnType<typeof createConversationStore>,
  key: string,
  archiveSequences: string[],
  nextBeforeSeq: string | null,
) {
  store.getState().activateAccount("account");
  const generation = operation(
    store.getState().beginNewest(key, "replace"),
  );
  expect(
    store
      .getState()
      .applyNewest(
        key,
        generation,
        page(archiveSequences, nextBeforeSeq),
        "replace",
      ),
  ).toBe(true);
}

function seedArchive(
  store: ReturnType<typeof createConversationStore>,
  key: string,
) {
  seedTail(store, key, ["20"], "cursor-1");
  for (let index = 1; index <= 8; index += 1) {
    const cursor = `cursor-${index}`;
    const generation = operation(
      store.getState().beginOlder(key, cursor),
    );
    expect(
      store
        .getState()
        .applyOlder(
          key,
          generation,
          cursor,
          page([String(20 - index)], `cursor-${index + 1}`),
        ),
    ).toBe(true);
  }
  expect(store.getState().entries[key]?.window.mode).toBe("archive");
}


describe("account-wide unleased conversation budget", () => {
  it("evicts least recently used closed windows, pins multiple readers, and reloads evicted history", async () => {
    vi.useFakeTimers();
    try {
      const store = createConversationStore({ rows: 3, entries: 3 });
      const bridge = bridgeMock(); bridge.getPage.mockResolvedValue(page(["2", "1"], null));
      const adapter = new ConversationQueryAdapter(store, bridge);
      await adapter.open("account", "a");
      await adapter.open("account", "a");
      await adapter.loadNewest("account", "b");
      await vi.runAllTimersAsync();
      expect(store.getState().entries[conversationKey("account", "a")]?.messages).toHaveLength(2);
      expect(store.getState().entries[conversationKey("account", "b")]).toBeUndefined();
      adapter.close("account", "a"); await Promise.resolve();
      await adapter.loadNewest("account", "c"); await vi.runAllTimersAsync();
      expect(store.getState().entries[conversationKey("account", "a")]).toBeDefined();
      adapter.close("account", "a"); await Promise.resolve();
      await adapter.open("account", "b"); await vi.runAllTimersAsync();
      expect(store.getState().entries[conversationKey("account", "a")]).toBeUndefined();
      expect(store.getState().entries[conversationKey("account", "b")]?.messages).toHaveLength(2);
      expect(bridge.getPage.mock.calls.filter(call => call[0] === "b")).toHaveLength(2);
    } finally { vi.useRealTimers(); }
  });
  it("rejects a revalidation from an evicted lifetime and bounds empty entries too", async () => {
    vi.useFakeTimers();
    try {
      const store = createConversationStore({ rows: 1, entries: 1 });
      const a = conversationKey("account", "a"), b = conversationKey("account", "b");
      seedTail(store, a, ["1"], null);
      const old = store.getState().beginRevalidate(a)!;
      seedTail(store, b, ["2"], null);
      await vi.runAllTimersAsync();
      expect(store.getState().entries[a]).toBeUndefined();
      seedTail(store, a, [], null);
      expect(store.getState().applyRevalidation(a, old, { ...page(["1"], null), nextAfterSeq: null, targetFound: true } as never)).toBe(false);
      await vi.runAllTimersAsync();
      expect(Object.keys(store.getState().entries)).toHaveLength(1);
      store.getState().activateAccount("other");
      expect(store.getState().entries).toEqual({});
    } finally { vi.useRealTimers(); }
  });
});
