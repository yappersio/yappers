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
  it("puts readable sends back in order and preserves unreadable durable rows", async () => {
    const target = queues();
    const releaseDraft = JSON.stringify({ v: 1, kind: "direct", peerAccountId: PEER, text: "TEST unsent composer draft" });
    const kept = [
      record("01", releaseDraft, "failed"),
      record("02", encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "space" })),
      record("03", '{"text":"TEST unsent composer draft"}'),
      record("04", releaseDraft),
      record("05", JSON.stringify({ v: 2, kind: "direct", peerAccountId: PEER, text: "newer format" }), "failed"),
    ];
    const source = {
      list: async () => [...kept],
      discard: vi.fn(async (requestId: string) => {
        const index = kept.findIndex((row) => row.requestId === requestId);
        if (index !== -1) kept.splice(index, 1);
        return index !== -1;
      }),
    };
    await hydrateDurableSends(
      ACCOUNT,
      source,
      target,
      () => true,
    );
    const direct = target.direct.store.getState();
    const dmRows = direct.rows[directSendKey(ACCOUNT, PEER)] ?? [];
    expect(dmRows.map((row) => [row.requestId, row.text, row.target.accountId])).toEqual([
      ["01", "TEST unsent composer draft", ACCOUNT],
      ["04", "TEST unsent composer draft", ACCOUNT],
    ]);
    expect(dmRows.map((row) => direct.status[row.localId]?.state)).toEqual(["failed", "queued"]);
    const spaceRows = target.scoped.store.getState().rows[scopedSendKey(SPACE, CHANNEL)] ?? [];
    expect(spaceRows.map((row) => row.text)).toEqual(["space"]);
    expect(source.discard).not.toHaveBeenCalled();
    expect((await source.list()).map((row) => row.requestId)).toEqual(["01", "02", "03", "04", "05"]);
  });

  it("go out before what was written during the reload, which waits for it", async () => {
    const sent: string[] = [];
    const target = queues(sent);
    target.scoped.enqueue({ spaceId: SPACE, channelId: CHANNEL }, "written during the reload");
    let finish: (records: PendingSendRecord[]) => void = () => undefined;
    const reload = hydrateDurableSends(
      ACCOUNT,
      { list: () => new Promise((resolve) => (finish = resolve)) },
      target,
      () => true,
    );
    await settle();
    expect(sent).toEqual([]);
    finish([record("01", encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "kept" }))]);
    await reload;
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
        { list: async () => Promise.reject(new Error("storage")) },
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
      },
      target,
      () => false,
    );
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
    await hydrateDurableSends("f".repeat(64), { list: async () => [] }, target, () => true);
    await settle();
    expect(sent).toEqual(["after the switch"]);
  });
});
