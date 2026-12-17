import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { listenMyYappsChanged } from "../../bridge/myYappSessionsBridge";
import {
  webxdcChannelInstance,
  webxdcInstances,
  type WebxdcChannelInstance,
  type WebxdcInstance,
} from "../../bridge/webxdcBridge";
import { startWebxdcUpdateSync, webxdcStore } from "./webxdcStore";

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

beforeEach(() => {
  webxdcStore.setState(webxdcStore.getInitialState(), true);
  webxdcStore.setState({
    accountId: ACCOUNT,
    instances: new Map([[PEER, [dm]]]),
    channelApps: new Map([[OPERATION, channel]]),
  });
});

afterEach(() => {
  vi.resetAllMocks();
  webxdcStore.setState(webxdcStore.getInitialState(), true);
});

describe("Yapp card summaries after an update", () => {
  it("refreshes the listed DM and channel instances on the host's update event", async () => {
    let fire!: () => void;
    const stopListening = vi.fn();
    vi.mocked(listenMyYappsChanged).mockImplementation((onChange) => {
      fire = onChange;
      return Promise.resolve(stopListening);
    });
    vi.mocked(webxdcInstances).mockResolvedValue([
      { ...dm, lastSerial: 5, summary: "5 of 5 done" },
    ]);
    vi.mocked(webxdcChannelInstance).mockResolvedValue({
      ...channel,
      lastSerial: 5,
      summary: "5 of 5 done",
    });

    const stop = startWebxdcUpdateSync();
    await vi.waitFor(() => expect(listenMyYappsChanged).toHaveBeenCalledOnce());
    fire();

    await vi.waitFor(() => {
      expect(webxdcStore.getState().instances.get(PEER)?.[0]?.summary).toBe("5 of 5 done");
      expect(webxdcStore.getState().channelApps.get(OPERATION)?.summary).toBe("5 of 5 done");
    });
    expect(webxdcInstances).toHaveBeenCalledWith(PEER);
    expect(webxdcChannelInstance).toHaveBeenCalledWith(ROOM, CHANNEL, OPERATION);
    stop();
    expect(stopListening).toHaveBeenCalledOnce();
  });
});
