import { createStore } from "zustand/vanilla";
import { describe, expect, it, vi } from "vitest";

import { emptySendQueueState, type PendingSend, type SendQueueState } from "../../state/sendQueue";

import { scopedSendKey, type ScopedSendTarget } from "./scopedSendQueue";
import { subscribeSendSettled } from "./useScopedTypingSender";

const SPACE = "a".repeat(64);
const CHANNEL = "b".repeat(64);
const OTHER = "c".repeat(64);

function row(channelId: string, localId: string): PendingSend<ScopedSendTarget> {
  const target = { spaceId: SPACE, channelId };
  return {
    localId,
    requestId: null,
    key: scopedSendKey(SPACE, channelId),
    target,
    text: localId,
    createdAtMs: 1,
  };
}

function queue() {
  return createStore<SendQueueState<ScopedSendTarget>>()(() =>
    emptySendQueueState<ScopedSendTarget>(),
  );
}

describe("the channel's settled sends", () => {
  it("tells when a row of the channel leaves its queue, and not when one joins", () => {
    const store = queue();
    const settled = vi.fn();
    subscribeSendSettled(store, scopedSendKey(SPACE, CHANNEL), settled);
    const first = row(CHANNEL, "first");
    const second = row(CHANNEL, "second");
    const key = scopedSendKey(SPACE, CHANNEL);
    store.setState({ rows: { [key]: [first] } });
    store.setState({ rows: { [key]: [first, second] } });
    expect(settled).not.toHaveBeenCalled();
    store.setState({ rows: { [key]: [second] } });
    expect(settled).toHaveBeenCalledTimes(1);
    store.setState({ rows: { [key]: [] } });
    expect(settled).toHaveBeenCalledTimes(2);
  });

  it("ignores the queues of other channels and changes that keep every row", () => {
    const store = queue();
    const settled = vi.fn();
    subscribeSendSettled(store, scopedSendKey(SPACE, CHANNEL), settled);
    const other = scopedSendKey(SPACE, OTHER);
    store.setState({ rows: { [other]: [row(OTHER, "one")] } });
    store.setState({ rows: { [other]: [] } });
    store.setState({ status: {} });
    expect(settled).not.toHaveBeenCalled();
  });

  it("counts from the rows the queue holds when it starts, and stops when told", () => {
    const store = queue();
    const key = scopedSendKey(SPACE, CHANNEL);
    store.setState({ rows: { [key]: [row(CHANNEL, "waiting")] } });
    const settled = vi.fn();
    const stop = subscribeSendSettled(store, key, settled);
    store.setState({ rows: { [key]: [] } });
    expect(settled).toHaveBeenCalledTimes(1);
    stop();
    store.setState({ rows: { [key]: [row(CHANNEL, "again")] } });
    store.setState({ rows: { [key]: [] } });
    expect(settled).toHaveBeenCalledTimes(1);
  });
});
