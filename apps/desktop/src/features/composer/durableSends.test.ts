import { describe, expect, it, vi } from "vitest";

import type { PacketDeliveryResponse } from "../../bridge/backend";
import type { PendingSendRecord } from "../../bridge/pendingSendsBridge";
import type { ScopedMessageSentResponse } from "../../bridge/scopedMessagesBridge";
import { encodeSendIntent } from "../../state/sendIntents";
import { createSendQueue } from "../../state/sendQueue";
import { directSendDependencies, directSendKey } from "../messages/directSendQueue";
import { scopedSendDependencies, scopedSendKey } from "../scopedSpaces/scopedSendQueue";

import { hydrateDurableSends, switchDurableSendAccount, type DurableSendQueues } from "./durableSends";

vi.mock("../scopedSpaces/scopedChannelMessagesQuery", () => ({
  loadScopedChannelMessages: vi.fn(),
}));
vi.mock("../messages/ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { loadNewest: vi.fn(), refreshAfterSend: vi.fn() },
}));

const ACCOUNT = "a".repeat(64);
const OTHER_ACCOUNT = "b".repeat(64);
const PEER = "c".repeat(64);
const SPACE = "d".repeat(64);
const CHANNEL = "e".repeat(64);

function queues(sent: string[] = []): DurableSendQueues {
  const never = <T,>(_target: unknown, text: string) => {
    sent.push(text);
    return new Promise<T>(() => undefined);
  };
  return {
    direct: createSendQueue({
      ...directSendDependencies(never<PacketDeliveryResponse>, vi.fn()),
      heldAtStart: true,
    }),
    scoped: createSendQueue({
      ...scopedSendDependencies(never<ScopedMessageSentResponse>, vi.fn()),
      heldAtStart: true,
    }),
  };
}

async function settle() {
  for (let round = 0; round < 8; round += 1) await Promise.resolve();
}

function record(requestId: string, intent: string, state: "queued" | "failed" = "queued"): PendingSendRecord {
  return { requestId, intent, state, errorCode: state === "failed" ? "packet_delivery_failed" : null, createdAtMs: 1 };
}

describe("the kept messages a restart puts back (FE-02)", () => {
  it("go back into each queue under the ready account, in order; one that does not read is dropped", async () => {
    const target = queues();
    const discard = vi.fn(async () => true);
    await hydrateDurableSends(
      ACCOUNT,
      {
        list: async () => [
          record("01", encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "dm one" }), "failed"),
          record("02", encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "space" })),
          record("03", "not an intent"),
          record("04", encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "dm two" })),
        ],
        discard,
      },
      target,
      () => true,
    );
    const direct = target.direct.store.getState();
    const dmRows = direct.rows[directSendKey(ACCOUNT, PEER)] ?? [];
    expect(dmRows.map((row) => [row.requestId, row.text, row.target.accountId])).toEqual([
      ["01", "dm one", ACCOUNT],
      ["04", "dm two", ACCOUNT],
    ]);
    expect(dmRows.map((row) => direct.status[row.localId]?.state)).toEqual(["failed", "failed"]);
    const spaceRows = target.scoped.store.getState().rows[scopedSendKey(SPACE, CHANNEL)] ?? [];
    expect(spaceRows.map((row) => row.text)).toEqual(["space"]);
    expect(discard).toHaveBeenCalledWith("03");
  });

  it("go out before what was written during the reload, which waits for it", async () => {
    const sent: string[] = [];
    const target = queues(sent);
    target.scoped.enqueue({ spaceId: SPACE, channelId: CHANNEL }, "written during the reload");
    let finish: (records: PendingSendRecord[]) => void = () => undefined;
    const reload = hydrateDurableSends(
      ACCOUNT,
      { list: () => new Promise((resolve) => (finish = resolve)), discard: async () => true },
      target,
      () => true,
    );
    await settle();
    expect(sent).toEqual([]);
    finish([record("01", encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "kept" }))]);
    await reload;
    await settle();
    expect(sent).toEqual([]);
    const row = target.scoped.store.getState().rows[scopedSendKey(SPACE, CHANNEL)]![0]!;
    target.scoped.retry(row.localId);
    await settle();
    expect(sent).toEqual(["kept"]);
  });

  it("release the queues even when the reload fails, so this session's rows still go", async () => {
    const sent: string[] = [];
    const target = queues(sent);
    target.scoped.enqueue({ spaceId: SPACE, channelId: CHANNEL }, "this session's");
    await expect(
      hydrateDurableSends(
        ACCOUNT,
        { list: async () => Promise.reject(new Error("storage")), discard: async () => true },
        target,
        () => true,
      ),
    ).rejects.toThrow("storage");
    await settle();
    expect(sent).toEqual(["this session's"]);
  });

  it("are not put back once another account became the ready one meanwhile", async () => {
    const target = queues();
    await hydrateDurableSends(
      ACCOUNT,
      {
        list: async () => [record("01", encodeSendIntent({ kind: "direct", peerAccountId: PEER, text: "dm" }))],
        discard: async () => true,
      },
      target,
      () => false,
    );
    expect(target.direct.store.getState().rows).toEqual({});
  });

  it("of one account are forgotten when another account becomes the ready one", async () => {
    const target = queues();
    switchDurableSendAccount(ACCOUNT, target);
    target.scoped.enqueue({ spaceId: SPACE, channelId: CHANNEL }, "the first account's");
    switchDurableSendAccount(ACCOUNT, target);
    expect(Object.keys(target.scoped.store.getState().rows)).toHaveLength(1);
    switchDurableSendAccount(OTHER_ACCOUNT, target);
    expect(target.scoped.store.getState().rows).toEqual({});
    expect(target.direct.store.getState().rows).toEqual({});
  });

  it("hold the queues from an account switch until that account's reload ends", async () => {
    const sent: string[] = [];
    const target = queues(sent);
    target.scoped.release();
    target.direct.release();
    switchDurableSendAccount("f".repeat(64), target);
    target.scoped.enqueue({ spaceId: SPACE, channelId: CHANNEL }, "after the switch");
    await settle();
    expect(sent).toEqual([]);
    await hydrateDurableSends("f".repeat(64), { list: async () => [], discard: async () => true }, target, () => true);
    await settle();
    expect(sent).toEqual(["after the switch"]);
  });
});
