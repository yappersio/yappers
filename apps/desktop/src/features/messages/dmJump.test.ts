import { beforeEach, describe, expect, it, vi } from "vitest";

import type {
  ConversationAroundResponse,
  ConversationMessageSnapshot,
  ConversationPageResponse,
} from "../../bridge/backend";

import { conversationKey, createConversationStore } from "./conversationStore";
import { ConversationQueryAdapter, type ConversationBridge } from "./ConversationQueryAdapter";
import { dmHighlightStore, endDmHighlight, showDmMessage, type DmJumpDependencies } from "./dmJump";

const ACCOUNT = "account";
const PEER = "peer";
const KEY = conversationKey(ACCOUNT, PEER);

function message(seq: number): ConversationMessageSnapshot {
  return {
    direction: "incoming",
    peerAccountId: PEER,
    deliveryId: `delivery-${seq}`,
    packetId: `packet-${seq}`,
    createdAtMs: 100 + seq,
    admittedAtMs: 100 + seq,
    archiveSeq: String(seq),
    pageCursor: String(seq),
    text: `message ${seq}`,
    replyTo: null,
    attachments: [],
  };
}

function page(seqs: number[], nextBeforeSeq: string | null): ConversationPageResponse {
  return { revision: 10, messages: seqs.map(message), nextBeforeSeq, readThroughSeq: null, readThroughCreatedAtMs: null };
}

function around(seqs: number[], nextBeforeSeq: string | null, hasNewer: boolean): ConversationAroundResponse {
  return { ...page(seqs, nextBeforeSeq), hasNewer };
}

/** A conversation store holding the newest page, and the jump's wiring over it. */
async function setup() {
  const store = createConversationStore();
  const bridge: ConversationBridge = {
    getPage: vi.fn().mockResolvedValue(page([30, 29, 28], "28")),
    markRead: vi.fn(),
  };
  const adapter = new ConversationQueryAdapter(store, bridge);
  await adapter.loadNewest(ACCOUNT, PEER);
  const around_ = vi.fn<DmJumpDependencies["around"]>();
  const dependencies: DmJumpDependencies = { store, around: around_ };
  const entry = () => store.getState().entries[KEY];
  return { store, adapter, bridge, around: around_, dependencies, entry };
}

beforeEach(() => {
  dmHighlightStore.setState({ conversation: null, deliveryId: null });
});

describe("showDmMessage (test round 1, T23: Show in chat)", () => {
  it("only highlights a message the window already holds, without reading anything", async () => {
    const { around: aroundPage, dependencies } = await setup();
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-29", dependencies)).resolves.toBe("shown");
    expect(aroundPage).not.toHaveBeenCalled();
    expect(dmHighlightStore.getState()).toEqual({ conversation: KEY, deliveryId: "delivery-29" });
  });

  it("reads the page around an older message and replaces the window, apart from the newest end", async () => {
    const { around: aroundPage, dependencies, entry, bridge, adapter } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies)).resolves.toBe("shown");
    expect(aroundPage).toHaveBeenCalledWith(PEER, "delivery-11");
    expect(entry()?.messages.map((held) => held.archiveSeq)).toEqual(["12", "11", "10"]);
    expect(entry()?.window.mode).toBe("archive");
    expect(entry()?.nextBeforeSeq).toBe("10");
    expect(entry()?.status).toBe("ready");
    expect(dmHighlightStore.getState().deliveryId).toBe("delivery-11");
    vi.mocked(bridge.getPage).mockResolvedValueOnce(page([31, 30], "30"));
    await adapter.returnToNewest(ACCOUNT, PEER);
    expect(bridge.getPage).toHaveBeenLastCalledWith(PEER, null);
    expect(entry()?.window.mode).toBe("tail");
    expect(entry()?.messages[0]?.archiveSeq).toBe("31");
  });

  it("scrolls forward from a quote without dropping the reader or skipping messages", async () => {
    const { adapter, bridge, around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    bridge.getAround = vi.fn()
      .mockResolvedValueOnce(around([14, 13, 12, 11], "11", true))
      .mockResolvedValueOnce(around([16, 15, 14, 13], "13", false));
    expect(await adapter.loadNewer(ACCOUNT, PEER)).toBe(true);
    expect(entry()?.window.mode).toBe("archive");
    expect(bridge.getAround).toHaveBeenCalledWith(PEER, "delivery-12");
    expect(await adapter.loadNewer(ACCOUNT, PEER)).toBe(true);
    expect(entry()?.window.mode).toBe("tail");
    expect(entry()?.messages.map((row) => row.archiveSeq)).toEqual(["16", "15", "14", "13", "12", "11", "10"]);
    expect(entry()?.nextBeforeSeq).toBe("10");
  });

  it("bounds forward paging and keeps the older cursor on the retained edge", async () => {
    const { adapter, bridge, around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    bridge.getAround = vi.fn(async (_peer: string, id: string) => {
      const n = Number(id.split("-")[1]);
      return around([n + 2, n + 1, n], String(n), true);
    });
    for (let i = 0; i < 12; i++) await adapter.loadNewer(ACCOUNT, PEER);
    expect(entry()?.window.pages).toHaveLength(8);
    expect(entry()?.messages.map((row) => row.archiveSeq)).toEqual(Array.from({ length: 16 }, (_, i) => String(36 - i)));
    expect(entry()?.nextBeforeSeq).toBe("21");
  });

  it("cancels a pending quote jump when the writer asks to follow the live tail", async () => {
    const { adapter, around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    const jump = showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    await adapter.returnToNewest(ACCOUNT, PEER);
    expect(await jump).toBe("stale");
    expect(entry()?.window.mode).toBe("tail");
    expect(entry()?.messages[0]?.archiveSeq).toBe("30");
  });

  it("an own send supersedes a newer page still in flight", async () => {
    const { adapter, bridge, around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    bridge.getAround = vi.fn().mockResolvedValue(around([14, 13, 12], "12", true));
    const stale = adapter.loadNewer(ACCOUNT, PEER);
    vi.mocked(bridge.getPage).mockResolvedValueOnce(page([31, 30], "30"));
    expect(await adapter.refreshAfterSend(ACCOUNT, PEER)).toBe(true);
    expect(await stale).toBe(false);
    expect(entry()?.window.mode).toBe("tail");
    expect(entry()?.messages[0]?.archiveSeq).toBe("31");
  });

  it("keeps the ordinary tail when the page reaches the newest message", async () => {
    const { around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockResolvedValue(around([30, 29, 28, 27], "27", false));
    await showDmMessage(ACCOUNT, PEER, "delivery-27", dependencies);
    expect(entry()?.window.mode).toBe("tail");
  });

  it("reads a message this device archives none of as missing, and leaves the conversation as it was", async () => {
    const { around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockRejectedValue({ code: "message_history_failed" });
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-3", dependencies)).resolves.toBe("missing");
    expect(entry()?.messages.map((held) => held.archiveSeq)).toEqual(["30", "29", "28"]);
    expect(entry()?.status).toBe("ready");
    expect(entry()?.errorCode).toBeNull();
    expect(dmHighlightStore.getState().deliveryId).toBeNull();
  });

  it("reports any other failure as failed, also without a notice on the conversation", async () => {
    const { around: aroundPage, dependencies, entry } = await setup();
    aroundPage.mockRejectedValue({ code: "platform_vault_unavailable" });
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-3", dependencies)).resolves.toBe("failed");
    expect(entry()?.errorCode).toBeNull();
    expect(entry()?.status).toBe("ready");
  });

  it("drops the older jump when a newer one starts before it lands (a double click on two rows)", async () => {
    const { around: aroundPage, dependencies, entry } = await setup();
    let landSlow: (page: ConversationAroundResponse) => void = () => undefined;
    aroundPage.mockImplementationOnce(
      () =>
        new Promise<ConversationAroundResponse>((resolve) => {
          landSlow = resolve;
        }),
    );
    aroundPage.mockResolvedValueOnce(around([6, 5, 4], "4", true));
    const first = showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-5", dependencies)).resolves.toBe("shown");
    landSlow(around([12, 11, 10], "10", true));
    await expect(first).resolves.toBe("stale");
    expect(entry()?.messages.map((held) => held.archiveSeq)).toEqual(["6", "5", "4"]);
    expect(dmHighlightStore.getState().deliveryId).toBe("delivery-5");
  });

  it("does not disturb a conversation that is being cleared", async () => {
    const { store, around: aroundPage, dependencies } = await setup();
    store.getState().beginClear(KEY);
    await expect(showDmMessage(ACCOUNT, PEER, "delivery-3", dependencies)).resolves.toBe("failed");
    expect(aroundPage).not.toHaveBeenCalled();
  });
});

describe("endDmHighlight", () => {
  it("clears only the highlight it was asked to end", () => {
    dmHighlightStore.setState({ conversation: KEY, deliveryId: "delivery-9" });
    endDmHighlight(KEY, "delivery-1");
    expect(dmHighlightStore.getState().deliveryId).toBe("delivery-9");
    endDmHighlight("other", "delivery-9");
    expect(dmHighlightStore.getState().deliveryId).toBe("delivery-9");
    endDmHighlight(KEY, "delivery-9");
    expect(dmHighlightStore.getState()).toEqual({ conversation: null, deliveryId: null });
  });
});

describe("the way back from an older stretch", () => {
  it("goes back to the newest end for a confirmed send, or the message would never show", async () => {
    const { around: aroundPage, dependencies, bridge, adapter, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    expect(entry()?.window.mode).toBe("archive");

    vi.mocked(bridge.getPage).mockResolvedValue(page([31, 30, 29], "29"));
    await expect(adapter.refreshAfterSend(ACCOUNT, PEER)).resolves.toBe(true);
    expect(entry()?.window.mode).toBe("tail");
    expect(entry()?.messages[0]?.archiveSeq).toBe("31");
  });

  it("refreshes the newest page as it always did while the window is the tail", async () => {
    const { adapter, bridge, entry } = await setup();
    vi.mocked(bridge.getPage).mockResolvedValue(page([31, 30, 29, 28], "28"));
    await adapter.refreshAfterSend(ACCOUNT, PEER);
    expect(entry()?.messages[0]?.archiveSeq).toBe("31");
    expect(entry()?.window.mode).toBe("tail");
  });

  it("leaves the archive window alone for an ordinary refresh (a download that ended)", async () => {
    const { around: aroundPage, dependencies, adapter, bridge, entry } = await setup();
    aroundPage.mockResolvedValue(around([12, 11, 10], "10", true));
    await showDmMessage(ACCOUNT, PEER, "delivery-11", dependencies);
    vi.mocked(bridge.getPage).mockClear();
    await expect(adapter.refreshNewest(ACCOUNT, PEER)).resolves.toBe(false);
    expect(bridge.getPage).not.toHaveBeenCalled();
    expect(entry()?.messages.map((held) => held.archiveSeq)).toEqual(["12", "11", "10"]);
  });
});
