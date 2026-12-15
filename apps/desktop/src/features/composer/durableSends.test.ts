import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";

import type { PacketDeliveryResponse } from "../../bridge/backend";
import type { PendingSendRecord } from "../../bridge/pendingSendsBridge";
import type { ScopedMessageSentResponse } from "../../bridge/scopedMessagesBridge";
import { encodeSendIntent, type SpaceReference } from "../../state/sendIntents";
import { createSendQueue } from "../../state/sendQueue";
import { directSendDependencies, directSendKey } from "../messages/directSendQueue";
import { scopedSendDependencies, scopedSendKey, sendScoped, type ScopedSendTarget } from "../scopedSpaces/scopedSendQueue";

import { plainDraft } from "./composerDraft";
import { hydrateDurableSends, switchDurableSendAccount, type DurableSendQueues } from "./durableSends";
import { createTextSends, type DraftField, type KeptDraft } from "./textSend";
import { discardUnreadableSends, unreadableSends } from "./unreadableSends";

vi.mock("@tauri-apps/api/core", async (load) => ({
  ...await load<typeof import("@tauri-apps/api/core")>(),
  invoke: vi.fn(),
}));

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
const PRIVATE_CHANNEL = "b".repeat(64);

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
  it("passes a private channel reference from hydration through the real Space send bridge", async () => {
    const target = {
      ...queues(),
      scoped: createSendQueue({ ...scopedSendDependencies(sendScoped, vi.fn()), heldAtStart: true }),
    };
    const requestId = "1".repeat(32);
    const references: SpaceReference[] = [{ start: 0, end: 6, kind: "channel", id: PRIVATE_CHANNEL }];
    const intent = encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "#staff", references });
    vi.mocked(invoke).mockClear().mockResolvedValue({ messageId: "1".repeat(64), operationId: "2".repeat(64) });
    await hydrateDurableSends(ACCOUNT, { list: async () => [record(requestId, intent)] }, target, () => true);
    expect(invoke).toHaveBeenCalledWith("scoped_send_message", {
      spaceId: SPACE, channelId: CHANNEL, text: "#staff", replyTo: null, references, requestId,
    });
  });

  it.each([["queued", 24], ["queued", 25], ["failed", 25]] as const)(
    "restores a %s Space intent with %i mixed references",
    async (state, count) => {
      const target = queues();
      const references: SpaceReference[] = Array.from({ length: count }, (_, index) => ({
        start: index * 3, end: index * 3 + 2,
        kind: index < 16 ? "channel" : "member", id: index < 16 ? PRIVATE_CHANNEL : PEER,
      }));
      const text = "#c ".repeat(16) + "@m ".repeat(count - 16).trimEnd();
      const intent = encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text, references });
      await hydrateDurableSends(ACCOUNT, { list: async () => [record("01", intent, state)] }, target, () => true);
      const snapshot = target.scoped.store.getState();
      const rows = snapshot.rows[scopedSendKey(SPACE, CHANNEL)] ?? [];
      expect(rows).toHaveLength(1);
      expect(rows[0]?.target.references).toEqual(references);
      expect(snapshot.status[rows[0]!.localId]?.state).toBe(state === "queued" ? "sending" : "failed");
    },
  );

  it.each([255, 256])("keeps opaque rows and protects an ordinary draft with %i durable slots occupied", async (count) => {
    const scope = { spaceId: SPACE, channelId: CHANNEL };
    const opaque = JSON.stringify({ v: 3, kind: "space", text: "future format" });
    const records = Array.from({ length: count }, (_, index) => record(`opaque-${index}`, opaque));
    const send = vi.fn<(target: ScopedSendTarget, text: string, requestId: string | null) => Promise<ScopedMessageSentResponse>>()
      .mockRejectedValue({ code: "scoped_storage_unavailable" });
    const discard = vi.fn(async (requestId: string) => {
      const index = records.findIndex((row) => row.requestId === requestId);
      if (index !== -1) records.splice(index, 1);
      return index !== -1;
    });
    let next = 0;
    const makeQueues = () => ({
      ...queues(),
      scoped: createSendQueue({
        ...scopedSendDependencies(send, vi.fn(), {
          keeps: () => true,
          newRequestId: () => `draft-${(next += 1)}`,
          put: async (id, dest, text) => {
            if (records.length === 256) throw { code: "pending_sends_full" };
            records.push(record(id, encodeSendIntent({ kind: "space", ...dest, text })));
          },
          mark: async (id, failed, code) => {
            const row = records.find((row) => row.requestId === id)!;
            row.state = failed ? "failed" : "queued";
            row.errorCode = code;
          },
          discard,
        }),
        heldAtStart: true,
      }),
    });
    const source = { list: async () => records };
    let listed: readonly string[] = [];
    const target = makeQueues();
    await hydrateDurableSends(ACCOUNT, source, target, () => true, (requestIds) => { listed = requestIds; });
    // Every opaque row is listed for the reader, none dropped.
    expect(listed).toHaveLength(count);

    const sends = createTextSends();
    let draft = "ordinary draft";
    const field: DraftField = { update: (change) => { draft = change(plainDraft(draft)).text; return true; } };
    sends.attach("test", field);
    const kept: KeptDraft = { read: () => plainDraft(""), write: () => undefined };
    const submit = () => {
      const submitted = draft;
      return sends.send({ key: "test", submitted: plainDraft(submitted), kept, keep: () => target.scoped.submit(scope, submitted) });
    };
    if (count === 256) {
      await expect(submit()).rejects.toEqual({ code: "pending_sends_full" });
      expect(draft).toBe("ordinary draft");
      expect(send).not.toHaveBeenCalled();
      expect(target.scoped.store.getState().rows).toEqual({});
      expect(records.map((row) => row.intent)).toEqual(Array(count).fill(opaque));
      expect(discard).not.toHaveBeenCalled();
      // G0 finding 4: the reader discards the rows this version cannot read; the given-back draft goes.
      unreadableSends.setState({ requestIds: listed, discarding: false });
      expect(await discardUnreadableSends(discard)).toBe(true);
      expect(records).toEqual([]);
      expect(unreadableSends.getState().requestIds).toEqual([]);
    }
    await expect(submit()).resolves.toBe("sent");
    expect(draft).toBe("");
    await settle();
    expect(send).toHaveBeenCalledExactlyOnceWith(scope, "ordinary draft", `draft-${next}`);
    const restarted = makeQueues();
    await hydrateDurableSends(ACCOUNT, source, restarted, () => true, () => undefined);
    const snapshot = restarted.scoped.store.getState();
    const [row] = snapshot.rows[scopedSendKey(SPACE, CHANNEL)] ?? [];
    expect(row?.requestId).toBe(`draft-${next}`);
    expect(snapshot.status[row!.localId]?.state).toBe("failed");
    expect(send).toHaveBeenCalledTimes(1);
    if (count === 255) {
      expect(records.slice(0, count).map((row) => row.intent)).toEqual(Array(count).fill(opaque));
      expect(discard).not.toHaveBeenCalled();
    }
  });

  it("keeps the unreadable rows whose discard failed, for another try", async () => {
    unreadableSends.setState({ requestIds: ["a", "b", "c"], discarding: false });
    const discard = vi.fn(async (requestId: string) => {
      if (requestId === "b") throw { code: "pending_send_storage_failed" };
      return true;
    });
    expect(await discardUnreadableSends(discard)).toBe(false);
    expect(unreadableSends.getState()).toEqual({ requestIds: ["b"], discarding: false });
  });

  it("puts readable sends back in order and preserves unreadable durable rows", async () => {
    const target = queues();
    const releaseDraft = JSON.stringify({ v: 1, kind: "direct", peerAccountId: PEER, text: "TEST unsent composer draft" });
    const kept = [
      record("01", releaseDraft, "failed"),
      record("02", encodeSendIntent({ kind: "space", spaceId: SPACE, channelId: CHANNEL, text: "space" })),
      record("03", '{"text":"TEST unsent composer draft"}'),
      record("04", releaseDraft),
      record("05", JSON.stringify({ v: 3, kind: "direct", peerAccountId: PEER, text: "newer format" }), "failed"),
    ];
    const source = {
      list: async () => [...kept],
      discard: vi.fn(async (requestId: string) => {
        const index = kept.findIndex((row) => row.requestId === requestId);
        if (index !== -1) kept.splice(index, 1);
        return index !== -1;
      }),
    };
    let listed: readonly string[] = [];
    await hydrateDurableSends(ACCOUNT, source, target, () => true, (requestIds) => { listed = requestIds; });
    expect(listed).toEqual(["03", "05"]);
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
