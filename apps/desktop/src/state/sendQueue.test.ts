import { describe, expect, it, vi } from "vitest";

import type { PacketDeliveryResponse } from "../bridge/backend";
import type { ScopedMessageSentResponse } from "../bridge/scopedMessagesBridge";
import { directSendDependencies, onDirectSent, type DirectSendTarget } from "../features/messages/directSendQueue";
import { scopedSendDependencies, type ScopedSendTarget } from "../features/scopedSpaces/scopedSendQueue";

import { createSendQueue, sendTick, visiblePendingRows, type SendQueue } from "./sendQueue";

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

interface Pending<T> {
  text: string;
  resolve(value: T): void;
  reject(error: unknown): void;
}

/** A backend whose sends answer only when the test says so, recording the order they were asked in. */
function manualBackend<T>() {
  const calls: Pending<T>[] = [];
  const send = (_target: unknown, text: string) =>
    new Promise<T>((resolve, reject) => {
      calls.push({ text, resolve, reject });
    });
  return { calls, send };
}

function sent(index: number): ScopedMessageSentResponse {
  return { messageId: `m${index}`, operationId: `o${index}` };
}

/** Lets the queue's loop run past its awaits. */
async function settle() {
  for (let round = 0; round < 5; round += 1) await Promise.resolve();
}

function spaceQueue() {
  const backend = manualBackend<ScopedMessageSentResponse>();
  const refresh = vi.fn();
  const queue: SendQueue<ScopedSendTarget> = createSendQueue(scopedSendDependencies(backend.send, refresh));
  const states = () =>
    (queue.store.getState().rows[KEY] ?? []).map((row) => queue.store.getState().status[row.localId]?.state);
  return { queue, backend, refresh, states };
}

describe("the channel send queue (MC3 finding F2)", () => {
  it("follows local sends and retries for this timeline only, even at unchanged queue length", async () => {
    const { queue, backend } = spaceQueue();
    const follow = vi.fn();
    const stop = queue.onLocalSend(KEY, follow);
    queue.enqueue({ ...TARGET, channelId: "elsewhere" }, "unrelated");
    expect(follow).not.toHaveBeenCalled();
    const first = await queue.submit(TARGET, "one");
    expect(follow).toHaveBeenCalledTimes(1);
    await settle();
    backend.calls.find((call) => call.text === "one")!.reject({ code: "scoped_access_denied" });
    await settle();
    queue.retry(first);
    expect(follow).toHaveBeenCalledTimes(2);
    await settle();
    backend.calls.at(-1)!.resolve(sent(1));
    await settle();
    queue.settle(KEY, new Set(["m1"]));
    expect(follow).toHaveBeenCalledTimes(2);
    queue.enqueue(TARGET, "two");
    expect(follow).toHaveBeenCalledTimes(3);
    stop();
    queue.enqueue(TARGET, "after unmount");
    expect(follow).toHaveBeenCalledTimes(3);
  });

  it("sends ten messages entered within 100 ms, all of them, one at a time, in order", async () => {
    vi.useFakeTimers();
    const { queue, backend, refresh } = spaceQueue();
    for (let index = 0; index < 10; index += 1) {
      queue.enqueue(TARGET, `message ${index}`);
      vi.advanceTimersByTime(10);
    }
    vi.useRealTimers();
    expect(queue.store.getState().rows[KEY]).toHaveLength(10);
    for (let index = 0; index < 10; index += 1) {
      await settle();
      // One send in flight at a time.
      expect(backend.calls).toHaveLength(index + 1);
      backend.calls[index]?.resolve(sent(index));
    }
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(
      Array.from({ length: 10 }, (_unused, index) => `message ${index}`),
    );
    expect(refresh).toHaveBeenCalledTimes(10);
    const { status, aliases } = queue.store.getState();
    expect(Object.values(status).every((entry) => entry.state === "sent")).toBe(true);
    expect(aliases.get("m3")).toBe(queue.store.getState().rows[KEY]?.[3]?.localId);
  });

  it("keeps a failed message as a failed row, and holds the ones after it back in order", async () => {
    const { queue, backend, states } = spaceQueue();
    queue.enqueue(TARGET, "first");
    queue.enqueue(TARGET, "second");
    await settle();
    backend.calls[0]?.reject({ code: "scoped_network_unavailable" });
    await settle();
    expect(states()).toEqual(["failed", "queued"]);
    expect(backend.calls).toHaveLength(1);
    const failed = queue.store.getState().rows[KEY]?.[0];
    expect(queue.store.getState().status[failed?.localId ?? ""]?.errorCode).toBe("scoped_network_unavailable");
    expect(sendTick("failed")).toBe("failed");
  });

  it("tries a send the Space is still busy with again by itself, then fails it after the last wait", async () => {
    const backend = manualBackend<ScopedMessageSentResponse>();
    const waits: number[] = [];
    const queue: SendQueue<ScopedSendTarget> = createSendQueue({
      ...scopedSendDependencies(backend.send, vi.fn()),
      wait: (ms) => {
        waits.push(ms);
        return Promise.resolve();
      },
    });
    const states = () =>
      (queue.store.getState().rows[KEY] ?? []).map((row) => queue.store.getState().status[row.localId]?.state);
    queue.enqueue(TARGET, "first");
    queue.enqueue(TARGET, "second");
    await settle();
    backend.calls[0]?.reject({ code: "scoped_busy" });
    await settle();
    expect(states()).toEqual(["sending", "queued"]);
    backend.calls[1]?.resolve(sent(1));
    await settle();
    backend.calls[2]?.resolve(sent(2));
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["first", "first", "second"]);
    expect(states()).toEqual(["sent", "sent"]);

    queue.enqueue(TARGET, "third");
    for (let attempt = 0; attempt < 4; attempt += 1) {
      await settle();
      backend.calls[3 + attempt]?.reject({ code: "scoped_busy" });
    }
    await settle();
    expect(backend.calls.slice(3).map((call) => call.text)).toEqual(["third", "third", "third", "third"]);
    expect(waits).toEqual([500, 500, 1_000, 2_000]);
    expect(states()).toEqual(["sent", "sent", "failed"]);
  });

  it("retries a failed row, then sends what waited behind it", async () => {
    const { queue, backend, states } = spaceQueue();
    const first = queue.enqueue(TARGET, "first");
    queue.enqueue(TARGET, "second");
    await settle();
    backend.calls[0]?.reject({ code: "scoped_network_unavailable" });
    await settle();
    queue.retry(first);
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["first", "first"]);
    backend.calls[1]?.resolve(sent(1));
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["first", "first", "second"]);
    backend.calls[2]?.resolve(sent(2));
    await settle();
    expect(states()).toEqual(["sent", "sent"]);
  });

  it("discards a failed row and goes on with the next", async () => {
    const { queue, backend, states } = spaceQueue();
    const first = queue.enqueue(TARGET, "first");
    queue.enqueue(TARGET, "second");
    await settle();
    backend.calls[0]?.reject({ code: "scoped_rejected" });
    await settle();
    queue.discard(first);
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["first", "second"]);
    expect(states()).toEqual(["sending"]);
  });

  it("keeps a sent row until the page holds its message, then settles it under the same key", async () => {
    const { queue, backend } = spaceQueue();
    const localId = queue.enqueue(TARGET, "hello");
    await settle();
    backend.calls[0]?.resolve(sent(7));
    await settle();
    const { rows, status } = queue.store.getState();
    const all = rows[KEY] ?? [];
    expect(visiblePendingRows(all, status, new Set())).toHaveLength(1);
    expect(visiblePendingRows(all, status, new Set(["m7"]))).toHaveLength(0);
    queue.settle(KEY, new Set(["m7"]));
    expect(queue.store.getState().rows[KEY]).toBeUndefined();
    expect(queue.store.getState().aliases.get("m7")).toBe(localId);
  });

  it("never marks a committed message failed, so Retry cannot send it twice (SP-5)", async () => {
    const backend = manualBackend<ScopedMessageSentResponse>();
    const refresh = vi.fn(() => {
      throw new Error("the page refresh failed");
    });
    const queue = createSendQueue(scopedSendDependencies(backend.send, refresh));
    const localId = queue.enqueue(TARGET, "once");
    queue.enqueue(TARGET, "after");
    await settle();
    backend.calls[0]?.resolve(sent(1));
    await settle();
    expect(queue.store.getState().status[localId]).toMatchObject({ state: "sent", confirmationId: "m1" });
    queue.retry(localId);
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["once", "after"]);
  });

  it("goes on sending while no composer shows the channel (a channel switch mid-queue)", async () => {
    const { queue, backend } = spaceQueue();
    queue.enqueue(TARGET, "one");
    queue.enqueue({ spaceId: SPACE_ID, channelId: "c".repeat(64) }, "elsewhere");
    queue.enqueue(TARGET, "two");
    await settle();
    // Each channel drains on its own, in its own order.
    expect(backend.calls.map((call) => call.text)).toEqual(["one", "elsewhere"]);
    backend.calls[0]?.resolve(sent(1));
    await settle();
    expect(backend.calls.map((call) => call.text)).toEqual(["one", "elsewhere", "two"]);
  });
});

describe("the direct-message send queue", () => {
  const PEER: DirectSendTarget = { accountId: "a".repeat(64), peerAccountId: "p".repeat(64) };

  function response(index: number): PacketDeliveryResponse {
    return {
      revision: index,
      snapshot: null,
      accountId: PEER.accountId,
      peerAccountId: PEER.peerAccountId,
      deliveryId: `d${index}`,
      packetId: `p${index}`,
      deliveryPath: "direct_receipt",
      receiptVerified: true,
      outboxPending: false,
      deliveryStateDegraded: false,
      snapshotRefreshFailed: false,
    };
  }

  it("sends rapid messages in order, tells the open conversation, and refreshes it", async () => {
    const backend = manualBackend<PacketDeliveryResponse>();
    const refresh = vi.fn();
    const heard: string[] = [];
    const stop = onDirectSent((_target, sentResponse) => heard.push(sentResponse.deliveryId));
    const queue = createSendQueue(directSendDependencies(backend.send, refresh));
    for (let index = 0; index < 10; index += 1) queue.enqueue(PEER, `dm ${index}`);
    for (let index = 0; index < 10; index += 1) {
      await settle();
      backend.calls[index]?.resolve(response(index));
    }
    await settle();
    stop();
    expect(backend.calls.map((call) => call.text)).toEqual(Array.from({ length: 10 }, (_unused, index) => `dm ${index}`));
    expect(heard).toEqual(Array.from({ length: 10 }, (_unused, index) => `d${index}`));
    expect(refresh).toHaveBeenCalledTimes(10);
  });

  it("keeps a failed direct message with its code, and retries it", async () => {
    const backend = manualBackend<PacketDeliveryResponse>();
    const queue = createSendQueue(directSendDependencies(backend.send, vi.fn()));
    const localId = queue.enqueue(PEER, "hello");
    await settle();
    backend.calls[0]?.reject({ code: "friend_network_unavailable" });
    await settle();
    expect(queue.store.getState().status[localId]).toMatchObject({
      state: "failed",
      errorCode: "friend_network_unavailable",
    });
    queue.retry(localId);
    await settle();
    backend.calls[1]?.resolve(response(1));
    await settle();
    expect(queue.store.getState().status[localId]?.state).toBe("sent");
  });
});
