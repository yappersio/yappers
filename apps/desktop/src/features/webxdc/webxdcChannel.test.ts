import { describe, expect, it } from "vitest";

import type { WebxdcChannelInstance } from "../../bridge/webxdcBridge";
import { webxdcChatLockKey, webxdcInfoInstance, webxdcStore } from "./webxdcStore";

const app: WebxdcChannelInstance = {
  instance: "a".repeat(32),
  roomId: "1".repeat(64),
  channelId: "2".repeat(64),
  operationId: "3".repeat(64),
  createdBy: "c".repeat(64),
  context: "group",
  manifestName: "Checklist",
  iconHash: null,
  bundleHash: "f".repeat(64),
  bundleOriginId: "4".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 10,
  lastSerial: 0,
  lastSeenSerial: 0,
  summary: null,
  needsNewer: false,
};

describe("mini apps in channels (S5)", () => {
  it("locks with the channel's Space or group, as a DM's app locks with its DM", () => {
    expect(webxdcChatLockKey({ kind: "channel", roomId: app.roomId, channelId: app.channelId, name: "general" }))
      .toBe(`group:${app.roomId}`);
    expect(webxdcChatLockKey({ kind: "dm", peerAccountId: "b".repeat(64), name: "Ada" })).toBe(`dm:${"b".repeat(64)}`);
  });

  it("App info finds a channel's app among the channel apps the cards read", () => {
    const chat = { kind: "channel" as const, roomId: app.roomId, channelId: app.channelId, name: "general" };
    const state = {
      ...webxdcStore.getState(),
      channelApps: new Map([[app.operationId, app], ["5".repeat(64), null]]),
      info: { instance: app.instance, chat, addedBy: "Aiko" },
    };
    expect(webxdcInfoInstance(state)).toEqual(app);
    expect(webxdcInfoInstance({ ...state, info: { instance: "f".repeat(32), chat, addedBy: "Aiko" } })).toBeUndefined();
  });
});
