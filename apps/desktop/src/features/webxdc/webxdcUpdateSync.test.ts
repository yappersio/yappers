import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { listenMyYappsChanged } from "../../bridge/myYappSessionsBridge";
import {
  webxdcChannelInstance,
  webxdcInstances,
  type WebxdcChannelInstance,
  type WebxdcInstance,
} from "../../bridge/webxdcBridge";
import {
  startWebxdcUpdateSync,
  WEBXDC_UPDATE_SYNC_DELAY_MS,
  webxdcStore,
} from "./webxdcStore";

vi.mock("../../bridge/myYappSessionsBridge", async (original) => ({
  ...(await original<typeof import("../../bridge/myYappSessionsBridge")>()),
  listenMyYappsChanged: vi.fn(),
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
  const stopListening = vi.fn();
  vi.mocked(listenMyYappsChanged).mockImplementation((onChange) => {
    fire = onChange;
    return Promise.resolve(stopListening);
  });
  const stop = startWebxdcUpdateSync();
  await flush();
  expect(listenMyYappsChanged).toHaveBeenCalledOnce();
  return { fire, stop, stopListening };
}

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
  vi.useRealTimers();
  vi.resetAllMocks();
  webxdcStore.setState(webxdcStore.getInitialState(), true);
});

describe("Yapp card summaries after an update", () => {
  it("refreshes the listed DM and channel instances on the host's update event", async () => {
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
    const { fire, stop, stopListening } = await startSync();
    vi.mocked(webxdcInstances).mockResolvedValue([dm]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue(channel);

    fire();
    stop();
    expect(stopListening).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(WEBXDC_UPDATE_SYNC_DELAY_MS * 5);
    await flush();
    expect(webxdcInstances).not.toHaveBeenCalled();
    expect(webxdcChannelInstance).not.toHaveBeenCalled();
  });

  it("never refreshes again after stop while one refresh is in flight", async () => {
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
});
