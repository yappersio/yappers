import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  parseWebxdcAppRoom,
  parseWebxdcChannelInstance,
  parseWebxdcInstance,
  parseWebxdcRealtimeChange,
  parseWebxdcStatus,
  webxdcAppRoom,
  webxdcCatalogFetch,
  webxdcChannelInstance,
  webxdcOpen,
  webxdcSendChannelInstance,
  webxdcSetChannelApp,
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
  bundleHash: "f".repeat(64),
  deliveryId: "d".repeat(32),
  bundleContentId: "e".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 62_743,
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

  it("reads a realtime change and refuses any other shape", () => {
    const instance = "b".repeat(32);
    expect(parseWebxdcRealtimeChange({ instance, live: true, refused: null })).toEqual({ instance, live: true, refused: null });
    expect(parseWebxdcRealtimeChange({ instance, live: false, refused: "full" }).refused).toBe("full");
    expect(parseWebxdcRealtimeChange({ instance, live: false, refused: "busy" }).refused).toBe("busy");
    expect(() => parseWebxdcRealtimeChange({ instance, live: false, refused: "other" })).toThrow();
    expect(() => parseWebxdcRealtimeChange({ instance, live: "yes", refused: null })).toThrow();
    expect(() => parseWebxdcRealtimeChange({ instance: "not hex", live: false, refused: null })).toThrow();
    expect(() => parseWebxdcRealtimeChange({ instance, live: false, refused: null, peer: "x" })).toThrow();
  });

  it("reads the status fields the pane uses", () => {
    const status = parseWebxdcStatus({
      available: true, reasonCode: null, open: true, visible: false, instance: "a".repeat(32),
      manifestName: "Checklist", storageBytes: 12, storageError: false, platform: "windows",
    });
    expect(status).toEqual({
      available: true, reasonCode: null, open: true, visible: false, instance: "a".repeat(32),
      manifestName: "Checklist", storageBytes: 12, storageError: false,
    });
    const outdated = parseWebxdcStatus({
      available: false, reasonCode: "webview_outdated", open: false, visible: false, instance: null,
      manifestName: null, storageBytes: 0, storageError: false,
    });
    expect(outdated.reasonCode).toBe("webview_outdated");
    expect(() => parseWebxdcStatus({ ...outdated, reasonCode: 7 })).toThrow();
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
  bundleHash: "f".repeat(64),
  bundleOriginId: "4".repeat(64),
  bundleFileName: "checklist.xdc",
  bundleBytes: 62_743,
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

describe("mini app bridge in app rooms (S6)", () => {
  const pin = {
    name: "Chess",
    bundleHash: "a".repeat(64),
    bundleBytes: 48_211,
    stateEpoch: 1,
    ledger: false,
    pinnedBy: "1".repeat(64),
    pinnedAtMs: 1_700_000_000_000,
    instance: "b".repeat(32),
    bundleOperationId: "2".repeat(64),
    bundleOriginId: "3".repeat(64),
    bundleFileName: "chess.xdc",
    bundleMediaType: "application/zip",
    bundleCiphertextBytes: 48_299,
  };
  const waiting = {
    ...pin,
    instance: null,
    bundleOperationId: null,
    bundleOriginId: null,
    bundleFileName: null,
    bundleMediaType: null,
    bundleCiphertextBytes: null,
  };

  it("parses a room with its pin, one still waiting for its bundle, and one without an app", () => {
    expect(parseWebxdcAppRoom({ canInstall: true, pin })).toEqual({ canInstall: true, pin });
    expect(parseWebxdcAppRoom({ canInstall: false, pin: waiting })).toEqual({ canInstall: false, pin: waiting });
    expect(parseWebxdcAppRoom({ canInstall: false, pin: null })).toEqual({ canInstall: false, pin: null });
  });

  it("refuses an extra field, a bad hash and a half-resolved instance", () => {
    expect(() => parseWebxdcAppRoom({ canInstall: true, pin, extra: 1 })).toThrow();
    expect(() => parseWebxdcAppRoom({ canInstall: true, pin: { ...pin, bundleHash: "xyz" } })).toThrow();
    expect(() => parseWebxdcAppRoom({ canInstall: true, pin: { ...pin, bundleOriginId: null } })).toThrow();
    expect(() => parseWebxdcAppRoom({ canInstall: true, pin: { ...waiting, bundleFileName: "x.xdc" } })).toThrow();
  });

  it("sets a room's app with its pin options and answers the pin", async () => {
    vi.mocked(invoke).mockResolvedValueOnce("4".repeat(64));
    await expect(webxdcSetChannelApp("1".repeat(64), "2".repeat(64), "chess.xdc", new Uint8Array([7]), {
      resetState: true,
      ledger: false,
    })).resolves.toBe("4".repeat(64));
    expect(invoke).toHaveBeenCalledWith("webxdc_set_channel_app", {
      request: {
        roomId: "1".repeat(64), channelId: "2".repeat(64), fileName: "chess.xdc", bundle: [7], resetState: true, ledger: false,
      },
    });
    vi.mocked(invoke).mockResolvedValueOnce({ canInstall: true, pin: null });
    await expect(webxdcAppRoom("1".repeat(64), "2".repeat(64))).resolves.toEqual({ canInstall: true, pin: null });
    expect(invoke).toHaveBeenLastCalledWith("webxdc_app_room", { request: { roomId: "1".repeat(64), channelId: "2".repeat(64) } });
  });
});

describe("mini app open", () => {
  it("sends the hash the gate trusted and refuses a malformed one", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      available: true, reasonCode: null, open: true, visible: true, instance: "a".repeat(32),
      manifestName: "Checklist", storageBytes: 1, storageError: false,
    });
    await webxdcOpen("a".repeat(32), { x: 1, y: 2, width: 300, height: 400 }, "Deniz", "b".repeat(64));
    expect(invoke).toHaveBeenCalledWith("webxdc_open", {
      request: { x: 1, y: 2, width: 300, height: 400, instance: "a".repeat(32), selfName: "Deniz", expectedBundleHash: "b".repeat(64) },
    });
    await expect(webxdcOpen("a".repeat(32), { x: 1, y: 2, width: 300, height: 400 }, "Deniz", "not-a-hash")).rejects.toThrow();
  });
});

describe("mini app catalog text", () => {  it("reads an unknown field and another language", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      apps: [{
        id: "org.yappers.checklist",
        name: { en: "Checklist", de: "Checkliste" },
        description: { en: "A shared list.", de: "Eine gemeinsame Liste." },
        version: "1.0.0",
        sha256: "a".repeat(64),
        size: 62_743,
        licence: "MIT",
        source: "https://github.com/yappers/yappers-apps",
        minApi: 1,
        supported: true,
        permissions: ["net"],
      }],
      catalogSha256: "b".repeat(64),
      keyFingerprint: "b3c9",
    });
    const catalog = await webxdcCatalogFetch(true);
    expect(catalog.apps[0]?.name).toEqual({ en: "Checklist", de: "Checkliste" });
    expect(catalog.apps[0]?.description.de).toBe("Eine gemeinsame Liste.");
  });
});
