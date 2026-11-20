import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  parseWebxdcChannelInstance,
  parseWebxdcInstance,
  parseWebxdcStatus,
  webxdcChannelInstance,
  webxdcSendChannelInstance,
} from "./webxdcBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

const instance = {
  instance: "a".repeat(32),
  peerAccountId: "b".repeat(64),
  createdBy: "c".repeat(64),
  context: "dm",
  manifestName: "Checklist",
  iconHash: null,
  deliveryId: "d".repeat(32),
  bundleContentId: "e".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 62_743,
  storedUpdates: 3,
  storedBytes: 410,
  lastSerial: 3,
  lastSeenSerial: 2,
  summary: "3 of 5 done",
};

describe("mini app bridge", () => {
  it("parses an instance and refuses an unknown field or context", () => {
    expect(parseWebxdcInstance(instance)).toEqual(instance);
    expect(() => parseWebxdcInstance({ ...instance, url: "https://example.com" })).toThrow();
    expect(() => parseWebxdcInstance({ ...instance, context: "web" })).toThrow();
    expect(() => parseWebxdcInstance({ ...instance, instance: "../x" })).toThrow();
  });

  it("reads the status fields the pane uses", () => {
    const status = parseWebxdcStatus({
      available: true, open: true, visible: false, instance: "a".repeat(32), manifestName: "Checklist",
      storageBytes: 12, storageError: false, platform: "windows",
    });
    expect(status).toEqual({
      available: true, open: true, visible: false, instance: "a".repeat(32), manifestName: "Checklist",
      storageBytes: 12, storageError: false,
    });
  });
});

const channelApp = {
  instance: "a".repeat(32),
  roomId: "1".repeat(64),
  channelId: "2".repeat(64),
  operationId: "3".repeat(64),
  createdBy: "c".repeat(64),
  context: "group",
  manifestName: "Checklist",
  iconHash: null,
  bundleOriginId: "4".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 62_743,
  storedUpdates: 3,
  storedBytes: 410,
  lastSerial: 3,
  lastSeenSerial: 2,
  summary: null,
};

describe("mini app bridge in channels (S5)", () => {
  it("parses a channel app and refuses an unknown field, a DM context or a bad id", () => {
    expect(parseWebxdcChannelInstance(channelApp)).toEqual(channelApp);
    expect(() => parseWebxdcChannelInstance({ ...channelApp, peerAccountId: "b".repeat(64) })).toThrow();
    expect(() => parseWebxdcChannelInstance({ ...channelApp, context: "dm" })).toThrow();
    expect(() => parseWebxdcChannelInstance({ ...channelApp, bundleOriginId: "../x" })).toThrow();
  });

  it("asks for a channel message's app by its ids, and reads a plain file as null", async () => {
    vi.mocked(invoke).mockResolvedValueOnce(channelApp).mockResolvedValueOnce(null);
    await expect(webxdcChannelInstance("1".repeat(64), "2".repeat(64), "3".repeat(64))).resolves.toEqual(channelApp);
    expect(invoke).toHaveBeenCalledWith("webxdc_channel_instance", {
      request: { roomId: "1".repeat(64), channelId: "2".repeat(64), operationId: "3".repeat(64) },
    });
    await expect(webxdcChannelInstance("1".repeat(64), "2".repeat(64), "3".repeat(64))).resolves.toBeNull();
    await expect(webxdcChannelInstance("x", "2".repeat(64), "3".repeat(64))).rejects.toThrow();
  });

  it("sends a bundle into a channel and answers the message's create", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ messageId: "5".repeat(64), operationId: "6".repeat(64) });
    await expect(webxdcSendChannelInstance("1".repeat(64), "2".repeat(64), "app.xdc", new Uint8Array([1, 2])))
      .resolves.toBe("6".repeat(64));
    expect(invoke).toHaveBeenCalledWith("webxdc_send_channel_instance", {
      request: { roomId: "1".repeat(64), channelId: "2".repeat(64), fileName: "app.xdc", bundle: [1, 2] },
    });
    vi.mocked(invoke).mockResolvedValueOnce({ messageId: "5".repeat(64), operationId: "6".repeat(64), extra: 1 });
    await expect(webxdcSendChannelInstance("1".repeat(64), "2".repeat(64), "app.xdc", new Uint8Array([1])))
      .rejects.toThrow();
  });
});
