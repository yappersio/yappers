import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { listenMyYappsChanged } from "../../bridge/myYappSessionsBridge";
import { listenForInvalidations, type AppInvalidatedEvent } from "../../bridge/stateEvents";
import {
  webxdcChannelInstance,
  webxdcInstances,
  type WebxdcChannelInstance,
  type WebxdcInstance,
} from "../../bridge/webxdcBridge";
import {
  startWebxdcUpdateSync,
  trackWebxdcCard,
  trackWebxdcPinned,
  WEBXDC_UPDATE_SYNC_DELAY_MS,
  webxdcStore,
} from "./webxdcStore";

vi.mock("../../bridge/myYappSessionsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/myYappSessionsBridge")>()),
  listenMyYappsChanged: vi.fn(),
}));
vi.mock("../../bridge/stateEvents", async (original) => ({
  ...(await original<typeof import("../../bridge/stateEvents")>()),
  listenForInvalidations: vi.fn(),
}));
vi.mock("../../bridge/webxdcBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/webxdcBridge")>()),
  webxdcInstances: vi.fn(),
  webxdcChannelInstance: vi.fn(),
}));

const ACCOUNT = "a".repeat(64);
const PEER = "b".repeat(64);
const ROOM = "c".repeat(64);
const CHANNEL = "d".repeat(64);
const OPERATION = "e".repeat(64);

const dm: WebxdcInstance = {
  instance: "1".repeat(32),
  peerAccountId: PEER,
  createdBy: ACCOUNT,
  context: "dm",
  manifestName: "Checklist",
  iconHash: null,
  bundleHash: "f".repeat(64),
  deliveryId: "2".repeat(32),
  bundleContentId: "3".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 100,
  lastSerial: 3,
  lastSeenSerial: 3,
  summary: "3 of 5 done",
  needsNewer: false,
};

const channel: WebxdcChannelInstance = {
  instance: "4".repeat(32),
  roomId: ROOM,
  channelId: CHANNEL,
  operationId: OPERATION,
  createdBy: ACCOUNT,
  context: "group",
  manifestName: "Checklist",
  iconHash: null,
  bundleHash: "e".repeat(64),
  bundleOriginId: "5".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 100,
  lastSerial: 3,
  lastSeenSerial: 3,
  summary: "3 of 5 done",
  needsNewer: false,
};

async function flush() {
  await Promise.resolve();
  await Promise.resolve();
}

async function startSync() {
  let fire!: () => void;
  let fireInvalidation!: (event: AppInvalidatedEvent) => void;
  const stopListening = vi.fn();
  const stopInvalidations = vi.fn();
  vi.mocked(listenMyYappsChanged).mockImplementation((onChange) => {
    fire = onChange;
    return Promise.resolve(stopListening);
  });
  vi.mocked(listenForInvalidations).mockImplementation((onInvalidated) => {
    fireInvalidation = onInvalidated;
    return Promise.resolve(stopInvalidations);
  });
  const stop = startWebxdcUpdateSync();
  await flush();
  expect(listenMyYappsChanged).toHaveBeenCalledOnce();
  expect(listenForInvalidations).toHaveBeenCalledOnce();
  return { fire, fireInvalidation, stop, stopListening, stopInvalidations };
}

const tracked: (() => void)[] = [];
function mountCard(chat: Parameters<typeof trackWebxdcCard>[0], operationId: string | null = null) {
  const stop = trackWebxdcCard(chat, operationId);
  tracked.push(stop);
  return stop;
}
const mountDm = () => mountCard({ kind: "dm", peerAccountId: PEER, name: "Peer" });
const mountChannel = () => mountCard({ kind: "channel", roomId: ROOM, channelId: CHANNEL, name: "Channel" }, OPERATION);

beforeEach(() => {
  vi.useFakeTimers();
  webxdcStore.setState(webxdcStore.getInitialState(), true);
  webxdcStore.setState({
    accountId: ACCOUNT,
    instances: new Map([[PEER, [dm]]]),
    channelApps: new Map([[OPERATION, channel]]),
  });
});

afterEach(() => {
  for (const stop of tracked.splice(0)) stop();
  vi.useRealTimers();
  vi.resetAllMocks();
  webxdcStore.setState(webxdcStore.getInitialState(), true);
});

describe("Yapp card summaries after an update", () => {
  it("refreshes the listed DM and channel instances on the host's update event", async () => {
    mountDm();
    mountChannel();
    const { fire, stop, stopListening } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([
      { ...dm, lastSerial: 5, summary: "5 of 5 done" },
    ]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue({
      ...channel,
      lastSerial: 5,
      summary: "5 of 5 done",
    });

    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();

    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    stop();
    expect(stopListening).toHaveBeenCalledOnce();
  });

  it("coalesces a 50-event burst into at most two refresh passes", async () => {
    mountDm();
    mountChannel();
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue({ ...channel, summary: "5 of 5 done" });

    for (let index = 0; index < 50; index += 1) fire();
    await flush();
    expect(webxdcInstances).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcChannelInstance).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS * 5);
    await flush();
    expect(vi.mocked(webxdcInstances).mock.calls.length).toBeLessThanOrEqual(2);
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    stop();
  });

  it("runs exactly one more refresh when an event arrives during a running refresh", async () => {
    mountDm();
    mountChannel();
    const { fire, stop } = await startSync();
    let releaseFirst!: () => void;
    const firstRefresh = new Promise<WebxdcInstance[]>((resolve) => {
      releaseFirst = () => resolve([{ ...dm, lastSerial: 5, summary: "5 of 5 done" }]);
    });
    vi.mocked(webxdcInstances)
      .mockReturnValueOnce(firstRefresh)
      .mockResolvedValue([{ ...dm, lastSerial: 5, summary: "5 of 5 done" }]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue({ ...channel, summary: "5 of 5 done" });

    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    for (let index = 0; index < 10; index += 1) fire();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    releaseFirst();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS - 1);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(1);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(2);
    expect(webxdcChannelInstance).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS * 5);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(2);
    stop();
  });

  it("never refreshes after stop while a trailing timer waits", async () => {
    mountDm();
    mountChannel();
    const { fire, stop, stopListening, stopInvalidations } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([dm]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue(channel);

    fire();
    stop();
    expect(stopListening).toHaveBeenCalledOnce();
    expect(stopInvalidations).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS * 5);
    await flush();
    expect(webxdcInstances).not.toHaveBeenCalled();
    expect(webxdcChannelInstance).not.toHaveBeenCalled();
  });

  it("never refreshes again after stop while one refresh is in flight", async () => {
    mountDm();
    mountChannel();
    const { fire, stop } = await startSync();
    let releaseFirst!: () => void;
    const firstRefresh = new Promise<WebxdcInstance[]>((resolve) => {
      releaseFirst = () => resolve([dm]);
    });
    vi.mocked(webxdcInstances)
      .mockReturnValueOnce(firstRefresh)
      .mockResolvedValue([dm]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue(channel);

    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    fire();
    stop();
    releaseFirst();
    await flush();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS * 5);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcChannelInstance).toHaveBeenCalledTimes(1);
  });

  it("refreshes only conversations with mounted cards, not previously visited empty DMs", async () => {
    const emptyPeer = "9".repeat(64);
    webxdcStore.setState({
      instances: new Map([[emptyPeer, []], [PEER, [dm]]]),
      channelApps: new Map(),
    });
    mountDm();
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcInstances).not.toHaveBeenCalledWith(emptyPeer);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("refreshes a stale DM conversation when its first card remounts after scrolling out (#70)", async () => {
    const stopFirst = mountDm();
    stopFirst();
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).not.toHaveBeenCalled();
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("3 of 5 done");

    mountDm();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("refreshes a DM conversation whose card unmounted between notification and refresh delay (#70)", async () => {
    const stopCard = mountDm();
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    fire();
    stopCard();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).not.toHaveBeenCalled();
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("3 of 5 done");

    mountDm();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("keeps a summary stale when its refresh read fails so a remount retries (#70)", async () => {
    const stopCard = mountDm();
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances)
      .mockRejectedValueOnce(new Error("busy"))
      .mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("3 of 5 done");

    stopCard();
    mountDm();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(2);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("keeps a summary stale when a second update arrives during an in-flight read (#70)", async () => {
    const stopCard = mountDm();
    const { fire, stop } = await startSync();
    let releaseFirst!: (value: WebxdcInstance[]) => void;
    const firstRead = new Promise<WebxdcInstance[]>((resolve) => { releaseFirst = resolve; });
    vi.mocked(webxdcInstances)
      .mockReturnValueOnce(firstRead)
      .mockResolvedValue([{ ...dm, lastSerial: 5, summary: "5 of 5 done" }]);
    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    fire();
    releaseFirst([{ ...dm, lastSerial: 4, summary: "4 of 5 done" }]);
    await flush();
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("4 of 5 done");
    stopCard();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    mountDm();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(2);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("does not let an older read response replace a newer one (#70)", async () => {
    const stopCard = mountDm();
    const { fire, stop } = await startSync();
    let releaseFirst!: (value: WebxdcInstance[]) => void;
    let releaseSecond!: (value: WebxdcInstance[]) => void;
    const firstRead = new Promise<WebxdcInstance[]>((resolve) => { releaseFirst = resolve; });
    const secondRead = new Promise<WebxdcInstance[]>((resolve) => { releaseSecond = resolve; });
    vi.mocked(webxdcInstances).mockReturnValueOnce(firstRead).mockReturnValueOnce(secondRead);
    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(1);

    stopCard();
    mountDm();
    await flush();
    expect(webxdcInstances).toHaveBeenCalledTimes(2);
    releaseSecond([{ ...dm, lastSerial: 5, summary: "5 of 5 done" }]);
    await flush();
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    releaseFirst([{ ...dm, lastSerial: 4, summary: "4 of 5 done" }]);
    await flush();
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    stop();
  });

  it("refreshes visible pinned DM and channel summaries without a mounted card (#70)", async () => {
    tracked.push(trackWebxdcPinned({ kind: "dm", peerAccountId: PEER, name: "Peer" }, null));
    tracked.push(trackWebxdcPinned({ kind: "channel", roomId: ROOM, channelId: CHANNEL, name: "Channel" }, OPERATION));
    const { fire, stop } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([{ ...dm, summary: "5 of 5 done" }]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue({ ...channel, summary: "5 of 5 done" });

    fire();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();

    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
    expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    stop();
  });

  it("applies a channel invalidation to a visible pinned channel summary without a card (#70)", async () => {
    tracked.push(trackWebxdcPinned({ kind: "channel", roomId: ROOM, channelId: CHANNEL, name: "Channel" }, OPERATION));
    const { fireInvalidation, stop } = await startSync();
    vi.mocked(webxdcChannelInstance).mockResolvedValue({ ...channel, summary: "5 of 5 done" });
    fireInvalidation({
      revision: 1,
      accountId: ACCOUNT,
      sessionId: 1,
      full: false,
      fullCause: null,
      scopes: [{ kind: "spaceChannel", spaceId: ROOM, channelId: CHANNEL }],
    });
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    stop();
  });

  it("refreshes a stale channel card when it remounts after a channel change (#70)", async () => {
    const stopFirst = mountChannel();
    stopFirst();
    const { fireInvalidation, stop } = await startSync();
    vi.mocked(webxdcChannelInstance).mockResolvedValue({ ...channel, summary: "5 of 5 done" });
    fireInvalidation({
      revision: 1,
      accountId: ACCOUNT,
      sessionId: 1,
      full: false,
      fullCause: null,
      scopes: [{ kind: "spaceChannel", spaceId: ROOM, channelId: CHANNEL }],
    });
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcChannelInstance).not.toHaveBeenCalled();

    mountChannel();
    await flush();
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    stop();
  });

  it("applies a channel card's queued remote update on a channel change with no pane open", async () => {
    const otherChannel = { ...channel, channelId: "8".repeat(64), operationId: "7".repeat(64) };
    webxdcStore.setState({
      instances: new Map(),
      channelApps: new Map([[OPERATION, channel], [otherChannel.operationId, otherChannel]]),
    });
    mountChannel();
    mountCard({ kind: "channel", roomId: ROOM, channelId: otherChannel.channelId, name: "Other" }, otherChannel.operationId);
    const { fireInvalidation, stop } = await startSync();
    vi.mocked(webxdcChannelInstance).mockResolvedValue({
      ...channel,
      lastSerial: 5,
      summary: "5 of 5 done",
    });
    fireInvalidation({
      revision: 1,
      accountId: ACCOUNT,
      sessionId: 1,
      full: false,
      fullCause: null,
      // The channel invalidated by another member's synced checklist update.
      scopes: [{ kind: "spaceChannel", spaceId: ROOM, channelId: CHANNEL }],
    });
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS);
    await flush();
    expect(webxdcChannelInstance).toHaveBeenCalledTimes(1);
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    expect(webxdcStore.getState().channelApps.get(otherChannel.operationId)?.summary).toBe("3 of 5 done");
    expect(webxdcInstances).not.toHaveBeenCalled();
    stop();
  });
});
