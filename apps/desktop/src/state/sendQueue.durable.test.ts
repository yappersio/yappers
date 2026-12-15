import { describe, expect, it, vi } from "vitest";

import type { ScopedMessageSentResponse } from "../bridge/scopedMessagesBridge";
import { scopedSendDependencies, type ScopedSendTarget } from "../features/scopedSpaces/scopedSendQueue";

import { createSendQueue, SEND_DISCARD_FAILED, type HydratedSend, type SendQueueDurability } from "./sendQueue";

vi.mock("../features/scopedSpaces/scopedChannelMessagesQuery", () => ({
  loadScopedChannelMessages: vi.fn(),
}));
vi.mock("../features/messages/ConversationQueryAdapter", () => ({
  conversationQueryAdapter: { loadNewest: vi.fn() },
}));

const SPACE_ID = "a".repeat(64);
const CHANNEL_ID = "b".repeat(64);
const TARGET: ScopedSendTarget = { spaceId: SPACE_ID, channelId: CHANNEL_ID };
const KEY = `${SPACE_ID}:${CHANNEL_ID}`;

interface Pending {
  text: string;
  requestId: string | null;
  resolve(value: ScopedMessageSentResponse): void;
  reject(error: unknown): void;
}

/** Lets the queue's loop run past its awaits. */
async function settle() {
  for (let round = 0; round < 8; round += 1) await Promise.resolve();
}

/** A native store the test reads: what was kept, marked and discarded, in order. */
function fakeDurability(keeps: (target: ScopedSendTarget) => boolean = () => true) {
  const kept: { requestId: string; text: string }[] = [];
  const marks: [string, boolean, string | null][] = [];
  const discarded: string[] = [];
  let next = 0;
  let refuse: unknown = null;
  const durability: SendQueueDurability<ScopedSendTarget> = {
    keeps,
    newRequestId: () => `r${(next += 1)}`,
    put: async (requestId, _target, text) => {
      if (refuse !== null) throw refuse;
      kept.push({ requestId, text });
    },
    mark: async (requestId, failed, errorCode) => {
      marks.push([requestId, failed, errorCode]);
    },
    discard: async (requestId) => {
      discarded.push(requestId);
    },
  };
  return {
    durability,
    kept,
    marks,
    discarded,
    refuseWith(error: unknown) {
      refuse = error;
    },
  };
}

function durableQueue(keeps?: (target: ScopedSendTarget) => boolean, heldAtStart = false) {
  const calls: Pending[] = [];
  const send = (_target: ScopedSendTarget, text: string, requestId: string | null) =>
    new Promise<ScopedMessageSentResponse>((resolve, reject) => {
      calls.push({ text, requestId, resolve, reject });
    });
  const store = fakeDurability(keeps);
  const queue = createSendQueue({ ...scopedSendDependencies(send, vi.fn(), store.durability), heldAtStart });
  const rows = () =>
    (queue.store.getState().rows[KEY] ?? []).map((row) => ({
      text: row.text,
      requestId: row.requestId,
      state: queue.store.getState().status[row.localId]?.state,
      errorCode: queue.store.getState().status[row.localId]?.errorCode ?? null,
    }));
  return { queue, calls, store, rows };
}

function sent(index: number): ScopedMessageSentResponse {
  return { messageId: `m${index}`, operationId: `o${index}` };
}

describe("the durable send queue (FE-02)", () => {
  it("indexes requests across hydration, submission and removal without scanning older rows", async () => {
    const { queue } = durableQueue(undefined, true);
    queue.hydrate([{ requestId: "old", target: TARGET, text: "old", createdAtMs: 0, state: "queued", errorCode: null }]);
    const first = queue.store.getState().rows[KEY]![0]!;
    expect(await queue.submit(TARGET, "old", "old")).toBe(first.localId);
    let reads = 0;
    for (let i = 0; i < 128; i++) {
      const id = String(i);
      await queue.submit(TARGET, id, id);
      const row = queue.store.getState().rows[KEY]!.at(-1)!;
      Object.defineProperty(row, "requestId", { get() { reads++; return id; } });
    }
    expect(reads).toBeLessThan(256);
    await queue.discard(first.localId);
    expect(await queue.submit(TARGET, "old", "old")).not.toBe(first.localId);
  });
  it("shows the row at once and sends it with its request after the native write", async () => {
    const { queue, calls, store, rows } = durableQueue();
    const submitting = queue.submit(TARGET, "hello");
    expect(rows()).toEqual([{ text: "hello", requestId: "r1", state: "queued", errorCode: null }]);
    const localId = await submitting;
    expect(queue.store.getState().rows[KEY]?.[0]?.localId).toBe(localId);
    await settle();
    expect(store.kept).toEqual([{ requestId: "r1", text: "hello" }]);
    expect(rows()).toEqual([{ text: "hello", requestId: "r1", state: "sending", errorCode: null }]);
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([["hello", "r1"]]);
  });

  it("waits for a slow native write before acknowledging or sending the draft", async () => {
    const { queue, calls, store } = durableQueue();
    let finish!: () => void;
    store.durability.put = (requestId, _target, text) =>
      new Promise<void>((resolve) => { finish = () => { store.kept.push({ requestId, text }); resolve(); }; });
    let returned = false;
    const submitting = queue.submit(TARGET, "slow").then(() => { returned = true; });
    await settle();
    expect(returned).toBe(false);
    expect(calls).toEqual([]);
    finish();
    await submitting;
    await settle();
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([["slow", "r1"]]);
  });

  it("keeps several quick messages in the order written, one send at a time", async () => {
    const { queue, calls } = durableQueue();
    await queue.submit(TARGET, "one");
    await queue.submit(TARGET, "two");
    await queue.submit(TARGET, "three");
    await settle();
    expect(calls.map((call) => call.text)).toEqual(["one"]);
    calls[0]!.resolve(sent(1));
    await settle();
    expect(calls.map((call) => call.text)).toEqual(["one", "two"]);
  });

  it.each(["pending_sends_full", "pending_send_storage_failed"])("returns %s to the composer without sending", async (code) => {
    const { queue, calls, store, rows } = durableQueue();
    store.refuseWith({ code });
    await expect(queue.submit(TARGET, "hello")).rejects.toEqual({ code });
    await settle();
    expect(rows()).toEqual([]);
    expect(calls).toEqual([]);
    expect(store.kept).toEqual([]);
  });

  it("sends a kept second draft after the earlier write refuses its draft", async () => {
    const { queue, calls, store } = durableQueue();
    let refuseFirst!: (error: unknown) => void;
    const put = store.durability.put;
    store.durability.put = (id, target, text) => text === "first"
      ? new Promise((_resolve, reject) => { refuseFirst = reject; })
      : put(id, target, text);
    const first = queue.submit(TARGET, "first");
    await queue.submit(TARGET, "second");
    expect(calls).toEqual([]);
    refuseFirst({ code: "pending_send_storage_failed" });
    await expect(first).rejects.toEqual({ code: "pending_send_storage_failed" });
    await settle();
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([["second", "r2"]]);
  });

  it("keeps only the messages the queue keeps; another goes out under no request", async () => {
    const { queue, calls, store } = durableQueue(() => false);
    await queue.submit(TARGET, "this session's own");
    await settle();
    expect(store.kept).toEqual([]);
    expect(calls.map((call) => call.requestId)).toEqual([null]);
  });

  it("records a failed first row natively and loses none of the rows behind it", async () => {
    const { queue, calls, store, rows } = durableQueue();
    await queue.submit(TARGET, "first");
    await queue.submit(TARGET, "second");
    await queue.submit(TARGET, "third");
    await settle();
    expect(calls).toHaveLength(1);
    calls[0]?.reject({ code: "scoped_storage_unavailable" });
    await settle();
    expect(rows()).toEqual([
      { text: "first", requestId: "r1", state: "failed", errorCode: "scoped_storage_unavailable" },
      { text: "second", requestId: "r2", state: "queued", errorCode: null },
      { text: "third", requestId: "r3", state: "queued", errorCode: null },
    ]);
    expect(store.marks).toEqual([["r1", true, "scoped_storage_unavailable"]]);
    expect(calls).toHaveLength(1);

    const first = queue.store.getState().rows[KEY]?.[0]?.localId ?? "";
    queue.retry(first);
    await settle();
    expect(store.marks).toEqual([
      ["r1", true, "scoped_storage_unavailable"],
      ["r1", false, null],
    ]);
    for (let index = 1; index < 4; index += 1) {
      calls[index]?.resolve(sent(index));
      await settle();
    }
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([
      ["first", "r1"],
      ["first", "r1"],
      ["second", "r2"],
      ["third", "r3"],
    ]);
  });

  it("drops the kept row of a discarded message", async () => {
    const { queue, calls, store, rows } = durableQueue();
    await queue.submit(TARGET, "first");
    await queue.submit(TARGET, "second");
    await settle();
    calls[0]?.reject({ code: "scoped_storage_unavailable" });
    await settle();
    await queue.discard(queue.store.getState().rows[KEY]?.[0]?.localId ?? "");
    await settle();
    expect(store.discarded).toEqual(["r1"]);
    expect(rows().map((row) => row.text)).toEqual(["second"]);
    expect(calls.map((call) => call.text)).toEqual(["first", "second"]);
  });

  it("restores persisted states before this session's rows, once each", async () => {
    const { queue, calls, rows } = durableQueue();
    await queue.submit(TARGET, "written after the restart");
    await settle();
    calls[0]?.reject({ code: "send_paced" });
    await settle();
    const kept = (requestId: string, text: string, state: "queued" | "failed"): HydratedSend<ScopedSendTarget> => ({
      requestId,
      target: TARGET,
      text,
      createdAtMs: 1,
      state,
      errorCode: state === "failed" ? "scoped_storage_unavailable" : null,
    });
    queue.hydrate([
      kept("k1", "failed before the quit", "failed"),
      kept("k2", "waiting behind it", "queued"),
      // This session's own row, also kept natively: not shown twice.
      kept("r1", "written after the restart", "queued"),
      // Listed twice: shown once.
      kept("k2", "waiting behind it", "queued"),
    ]);
    await settle();
    expect(rows()).toEqual([
      { text: "failed before the quit", requestId: "k1", state: "failed", errorCode: "scoped_storage_unavailable" },
      { text: "waiting behind it", requestId: "k2", state: "queued", errorCode: null },
      { text: "written after the restart", requestId: "r1", state: "failed", errorCode: "send_paced" },
    ]);
    // The failed first row still holds the rows behind it.
    expect(calls).toHaveLength(1);

    queue.retry(queue.store.getState().rows[KEY]?.[0]?.localId ?? "");
    await settle();
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([
      ["written after the restart", "r1"],
      ["failed before the quit", "k1"],
    ]);
  });

  it("automatically resumes recovered queued rows before this session's work", async () => {
    const { queue, calls, store, rows } = durableQueue(undefined, true);
    // Typed while the reload runs: kept and queued, so the composer clears, but not sent.
    await queue.submit(TARGET, "typed at launch");
    await settle();
    expect(store.kept).toEqual([{ requestId: "r1", text: "typed at launch" }]);
    expect(calls).toEqual([]);
    const kept = (requestId: string, text: string): HydratedSend<ScopedSendTarget> => ({
      requestId,
      target: TARGET,
      text,
      createdAtMs: 1,
      state: "queued",
      errorCode: null,
    });
    queue.hydrate([kept("k1", "kept before the quit"), kept("k2", "kept behind it")]);
    await settle();
    expect(calls).toEqual([]);
    expect(rows().map((row) => row.text)).toEqual(["kept before the quit", "kept behind it", "typed at launch"]);

    expect(rows().every(row => row.state === "queued")).toBe(true);
    queue.release();
    for (let index = 0; index < 3; index += 1) {
      await settle();
      calls[index]?.resolve(sent(index));
    }
    await settle();
    expect(calls.map((call) => [call.text, call.requestId])).toEqual([
      ["kept before the quit", "k1"],
      ["kept behind it", "k2"],
      ["typed at launch", "r1"],
    ]);
  });

  it("holds again while another account's reload runs; a send already on its way finishes", async () => {
    const { queue, calls } = durableQueue();
    await queue.submit(TARGET, "on its way");
    await queue.submit(TARGET, "waiting");
    await settle();
    expect(calls).toHaveLength(1);
    queue.hold();
    calls[0]?.resolve(sent(0));
    await settle();
    expect(calls).toHaveLength(1);
    queue.release();
    await settle();
    expect(calls.map((call) => call.text)).toEqual(["on its way", "waiting"]);
  });

});


describe("acknowledged durable cancellation", () => {
  it("does not acknowledge forget on a restored cancellation until deletion succeeds", async () => {
    const { queue, store, rows } = durableQueue();
    queue.hydrate([{ requestId: "r1", target: TARGET, text: "old", createdAtMs: 1,
      state: "failed", errorCode: SEND_DISCARD_FAILED }]);
    const discard = store.durability.discard;
    store.durability.discard = async () => { throw Error("storage"); };
    await expect(queue.forget("r1")).rejects.toEqual({ code: SEND_DISCARD_FAILED });
    expect(rows()).toHaveLength(1);
    store.durability.discard = discard;
    await queue.forget("r1");
    expect(store.discarded).toEqual(["r1"]);
    expect(rows()).toEqual([]);
  });

  it("ignores a snapshot taken after forget starts but before deletion is acknowledged", async () => {
    const { queue, calls, store, rows } = durableQueue();
    store.refuseWith({ code: "pending_send_storage_failed" });
    await expect(queue.submit(TARGET, "original", "r1")).rejects.toBeDefined();
    const deleting = queue.forget("r1");
    queue.hold();
    const snapshot = { requestId: "r1", target: TARGET, text: "original", createdAtMs: 1,
      state: "queued" as const, errorCode: null };
    await deleting;
    queue.hydrate([snapshot]);
    queue.release();
    await settle();
    expect(calls).toEqual([]);
    expect(rows()).toEqual([]);
  });

  it("retries a failed forget across reload even without a local put", async () => {
    const { queue, store, rows } = durableQueue();
    const discard = store.durability.discard;
    store.durability.discard = async () => { throw Error("storage"); };
    await expect(queue.forget("r1")).rejects.toEqual({ code: SEND_DISCARD_FAILED });
    queue.hold();
    queue.hydrate([{ requestId: "r1", target: TARGET, text: "old", createdAtMs: 1,
      state: "failed", errorCode: SEND_DISCARD_FAILED }]);
    queue.release();
    store.durability.discard = discard;
    await queue.forget("r1");
    expect(store.discarded).toEqual(["r1"]);
    expect(rows()).toEqual([]);
  });

  it("reports failed deletion and keeps the live row blocked, but resumes a queued record if both cancellation writes failed", async () => {
    const records: HydratedSend<string>[] = [];
    const send = vi.fn<() => Promise<string>>(async () => { throw { code: "send_failed" }; });
    const durability: SendQueueDurability<string> = {
      keeps: () => true, newRequestId: () => "request",
      put: async (requestId, target, text) => { records.push({ requestId, target, text, createdAtMs: 1, state: "queued", errorCode: null }); },
      mark: async () => { throw { code: "storage_failed" }; },
      discard: vi.fn(async () => { throw { code: "storage_failed" }; }),
    };
    let id = 0;
    const make = () => createSendQueue({ keyOf: (target: string) => target, send,
      confirmationIdOf: () => "sent", onSent: () => {}, errorCodeOf: () => "storage_failed",
      now: () => 1, newLocalId: () => String(++id), durability });
    const queue = make(); const localId = await queue.submit("peer", "private text"); await settle();
    await expect(queue.discard(localId)).rejects.toEqual({ code: "storage_failed" });
    expect(durability.discard).toHaveBeenCalledTimes(1);
    expect(queue.store.getState().rows.peer).toHaveLength(1);
    expect(queue.store.getState().status[localId]).toMatchObject({ state: "failed", discard: "failed", errorCode: "storage_failed" });
    queue.retry(localId); await settle();
    expect(send).toHaveBeenCalledTimes(1);
    expect(records[0]!.state).toBe("queued"); // Neither native write succeeded.
    send.mockResolvedValueOnce("sent");
    const restarted = make(); restarted.hydrate(records); restarted.release(); await settle();
    expect(Object.values(restarted.store.getState().status)).toEqual([
      { state: "sent", errorCode: null, confirmationId: "sent" },
    ]);
    expect(send).toHaveBeenCalledTimes(2);
    durability.discard = vi.fn(async () => { records.splice(0); });
    expect(await queue.discard(localId)).toBe(true);
    expect(records).toEqual([]);
    expect(queue.store.getState().rows.peer).toBeUndefined();
  });

  it("serializes the earlier failure mark with cancellation, coalesces clicks and waits for deletion acknowledgement", async () => {
    const { queue, calls, store } = durableQueue();
    let finishMark!: () => void, finishDelete!: () => void;
    const order: string[] = [];
    store.durability.mark = vi.fn(async (_id, _failed, code) => {
      order.push(code!);
      if (code !== SEND_DISCARD_FAILED) await new Promise<void>(resolve => { finishMark = resolve; });
    });
    store.durability.discard = vi.fn(async () => {
      order.push("delete"); await new Promise<void>(resolve => { finishDelete = resolve; });
    });
    const id = await queue.submit(TARGET, "first");
    await queue.submit(TARGET, "second");
    calls[0]!.reject({ code: "scoped_storage_unavailable" }); await settle();
    const first = queue.discard(id), second = queue.discard(id);
    expect(first).toBe(second);
    queue.retry(id); await settle();
    expect(order).toEqual(["scoped_storage_unavailable"]);
    expect(queue.store.getState().rows[KEY]).toHaveLength(2);
    finishMark(); await settle();
    expect(order).toEqual(["scoped_storage_unavailable", SEND_DISCARD_FAILED, "delete"]);
    expect(calls).toHaveLength(1);
    expect(queue.store.getState().status[id]?.discard).toBe("pending");
    finishDelete(); await expect(first).resolves.toBe(true); await settle();
    expect(queue.store.getState().rows[KEY]).toHaveLength(1);
    expect(calls.map(call => call.text)).toEqual(["first", "second"]);
  });

  it.each(["queued", "failed"] as const)("keeps a persisted cancellation marker blocked even when its record says %s", async state => {
    const { queue, calls } = durableQueue(undefined, true);
    queue.hydrate([{ requestId: "cancelled", target: TARGET, text: "private", createdAtMs: 1,
      state, errorCode: SEND_DISCARD_FAILED }]);
    queue.release();
    const id = queue.store.getState().rows[KEY]![0]!.localId;
    expect(queue.store.getState().status[id]?.discard).toBe("failed");
    queue.retry(id); await settle();
    expect(calls).toEqual([]);
  });
});
