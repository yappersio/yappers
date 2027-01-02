import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { encodeBinaryEnvelope } from "./binaryBridge";
import {
  answerYappStorageQuota,
  parseWebxdcAppRoom,
  parseWebxdcChannelInstance,
  parseWebxdcDraft,
  parseWebxdcInstance,
  parseWebxdcIcon,
  parseWebxdcManifest,
  parseYappPermissions,
  parseWebxdcRealtimeChange,
  parseWebxdcStatus,
  webxdcAppRoom,
  webxdcCatalogFetch,
  webxdcChannelInstance,
  webxdcIcon,
  webxdcImportAnswer,
  webxdcOpen,
  webxdcSetVisible,
  webxdcSetBounds,
  webxdcClose,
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
  needsNewer: false,
};

describe("mini app bridge", () => {
  it("parses an instance and refuses an unknown field or context", () => {
    expect(parseWebxdcInstance(instance)).toEqual(instance);
    expect(() => parseWebxdcInstance({ ...instance, url: "https://example.com" })).toThrow();
    expect(() => parseWebxdcInstance({ ...instance, context: "web" })).toThrow();
    expect(() => parseWebxdcInstance({ ...instance, instance: "../x" })).toThrow();
  });

  it("reads a Yapp's manifest self-description and its language fallback", () => {
    const manifest = parseWebxdcManifest({
      description: "Play chess.",
      author: "Yappers",
      homepage: "https://yappers.io/yapps/chess",
      categories: ["games"],
      l10n: { tr: { name: "Satranç", description: null } },
      storageQuotaBytes: 1_048_576, linkVideo: true,
      permissions: ["notifications", "net", 3, "notifications"],
    });
    // Known permissions once each; an unknown one is dropped, never a refusal.
    expect(manifest.permissions).toEqual(["notifications"]);
    expect(manifest.linkVideo).toBe(true);
    expect(manifest.categories).toEqual(["games"]);
    expect(manifest.homepage).toBe("https://yappers.io/yapps/chess");
    expect(manifest.storageQuotaBytes).toBe(1_048_576);
    expect(parseWebxdcManifest({
      description: null, author: null, homepage: "javascript:alert(1)", categories: [], l10n: {},
      storageQuotaBytes: null, permissions: [], linkVideo: false,
    }).homepage).toBeNull();
    expect(manifest.l10n.tr).toEqual({ name: "Satranç", description: null });
    expect(() => parseWebxdcManifest({
      description: null, author: null, homepage: null, categories: ["other"], l10n: {},
      storageQuotaBytes: null, permissions: [], linkVideo: false,
    })).toThrow();
    expect(() => parseWebxdcManifest({
      description: null, author: null, homepage: null, categories: [], l10n: {},
      icon: "assets/icon.svg", storageQuotaBytes: null, permissions: [], linkVideo: false,
    })).toThrow();
  });

  it("records the accepted Yapp storage quota", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await answerYappStorageQuota("a".repeat(64), 1_048_576);
    expect(invoke).toHaveBeenCalledWith("answer_yapp_storage_quota", {
      bundleHash: "a".repeat(64),
      bytes: 1_048_576,
    });
    await expect(answerYappStorageQuota("short", 1)).rejects.toThrow();
  });

  it("reads a Yapp's permission state and refuses an unknown one", () => {
    expect(parseYappPermissions({ notifications: "off" })).toEqual({ notifications: "off" });
    expect(parseYappPermissions({ notifications: "prompt" }).notifications).toBe("prompt");
    expect(() => parseYappPermissions({ notifications: "maybe" })).toThrow();
    expect(() => parseYappPermissions({ notifications: "granted", camera: "granted" })).toThrow();
  });

  it("reads a sendToChat draft for a DM or a Space channel", () => {
    const selection = {
      selectionToken: "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE",
      files: [{ fileName: "hello.txt", sizeBytes: "5" }],
      expiresAtMs: "1700000000000",
      generation: 0,
    };
    expect(parseWebxdcDraft({
      instance: "a".repeat(32),
      target: { kind: "dm", peerAccountId: "b".repeat(64) },
      text: "hello",
      selection,
    }).target).toEqual({ kind: "dm", peerAccountId: "b".repeat(64) });
    expect(parseWebxdcDraft({
      instance: "a".repeat(32),
      target: { kind: "space", spaceId: "c".repeat(64), channelId: "d".repeat(64) },
      text: "",
      selection: null,
    }).target).toEqual({ kind: "space", spaceId: "c".repeat(64), channelId: "d".repeat(64) });
    expect(() => parseWebxdcDraft({
      instance: "a".repeat(32),
      target: { kind: "group", peerAccountId: "b".repeat(64) },
      text: "hello",
      selection: null,
    })).toThrow();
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
      manifestName: "Checklist", storageBytes: 12, storageError: false, failureDetail: null,
    });
    // Owner bug 2026-12-04: what the engine said when the last open could not start the view.
    const failed = parseWebxdcStatus({
      available: true, reasonCode: null, open: false, visible: false, instance: null, manifestName: null,
      storageBytes: 0, storageError: false, failureDetail: "the self-test page did not report in time",
    });
    expect(failed.failureDetail).toBe("the self-test page did not report in time");
    expect(() => parseWebxdcStatus({ ...failed, failureDetail: 7 })).toThrow();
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
  needsNewer: false,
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
    expect(invoke).toHaveBeenCalledWith("webxdc_send_channel_instance", encodeBinaryEnvelope({
      request: { roomId: "1".repeat(64), channelId: "2".repeat(64), fileName: "app.xdc", setup: null },
    }, new Uint8Array([1, 2])));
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
    needsNewer: false,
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
    })).resolves.toBe("4".repeat(64));
    expect(invoke).toHaveBeenCalledWith("webxdc_set_channel_app", encodeBinaryEnvelope({
      request: {
        roomId: "1".repeat(64), channelId: "2".repeat(64), fileName: "chess.xdc", resetState: true, setup: null,
      },
    }, new Uint8Array([7])));
    vi.mocked(invoke).mockResolvedValueOnce({ canInstall: true, pin: null });
    await expect(webxdcAppRoom("1".repeat(64), "2".repeat(64))).resolves.toEqual({ canInstall: true, pin: null });
    expect(invoke).toHaveBeenLastCalledWith("webxdc_app_room", { request: { roomId: "1".repeat(64), channelId: "2".repeat(64) } });
  });
});

describe("phone imports", () => {
  it("hands over the picked files, or why there are none", async () => {
    vi.mocked(invoke).mockResolvedValue(undefined);
    const instance = "ab".repeat(16);
    await webxdcImportAnswer(instance, "1", [{ name: "a.txt", data: "YQ==" }]);
    await webxdcImportAnswer(instance, "2", "tooLarge");
    expect(vi.mocked(invoke).mock.calls.slice(-2)).toEqual([
      ["webxdc_import_answer", { request: { instance, id: "1", files: [{ name: "a.txt", data: "YQ==" }] } }],
      ["webxdc_import_answer", { request: { instance, id: "2", files: [], refusal: "tooLarge" } }],
    ]);
  });
});

describe("mini app open", () => {
  it("targets the requested mobile instance for visibility, movement and close", async () => {
    const instance = "a".repeat(32);
    const rect = { x: 12, y: 60, width: 350, height: 640 };
    const status = { available: true, reasonCode: null, open: true, visible: false,
      instance, manifestName: "Chess", storageBytes: 1, storageError: false };
    vi.mocked(invoke).mockResolvedValueOnce(status).mockResolvedValueOnce(status).mockResolvedValueOnce(status);
    await webxdcSetVisible(false, instance);
    await webxdcSetBounds(rect, instance);
    await webxdcClose(instance);
    expect(invoke).toHaveBeenCalledWith("webxdc_set_visible", { visible: false, instance });
    expect(invoke).toHaveBeenCalledWith("webxdc_set_bounds", { request: rect, instance });
    expect(invoke).toHaveBeenCalledWith("webxdc_close", { instance });
  });

  it("sends the hash the gate trusted and refuses a malformed one", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({
      available: true, reasonCode: null, open: true, visible: true, instance: "a".repeat(32),
      manifestName: "Checklist", storageBytes: 1, storageError: false,
    });
    await webxdcOpen("a".repeat(32), { x: 1, y: 2, width: 300, height: 400 }, "Deniz", "b".repeat(64), "Ada");
    expect(invoke).toHaveBeenCalledWith("webxdc_open", {
      request: { x: 1, y: 2, width: 300, height: 400, instance: "a".repeat(32), selfName: "Deniz", deployerName: "Ada", expectedBundleHash: "b".repeat(64) },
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

describe("Yapp icons", () => {
  it("reads an icon, or none", () => {
    expect(parseWebxdcIcon(null)).toBeNull();
    expect(parseWebxdcIcon({ mime: "image/svg+xml", base64: "PHN2Zy8+" })).toEqual({ mime: "image/svg+xml", base64: "PHN2Zy8+" });
  });

  it("refuses a type that is not an image, a bad payload and extra fields", () => {
    for (const bad of [
      { mime: "text/html", base64: "AAAA" },
      { mime: "image/png", base64: "" },
      { mime: "image/png", base64: "not base64!" },
      { mime: "image/png", base64: "A".repeat(400_000) },
      { mime: "image/png", base64: "AAAA", extra: 1 },
      "AAAA",
    ]) {
      expect(() => parseWebxdcIcon(bad)).toThrow();
    }
  });

  it("asks the host by held bundle hash or instance, and refuses malformed ids before the call", async () => {
    vi.mocked(invoke).mockResolvedValue({ mime: "image/png", base64: "AAAA" });
    await webxdcIcon({ kind: "held", id: "a".repeat(64) });
    expect(invoke).toHaveBeenLastCalledWith("webxdc_icon", { request: { kind: "held", id: "a".repeat(64) } });
    await webxdcIcon({ kind: "instance", instance: "b".repeat(32) });
    expect(invoke).toHaveBeenLastCalledWith("webxdc_icon", { request: { kind: "instance", instance: "b".repeat(32) } });
    vi.mocked(invoke).mockClear();
    await expect(webxdcIcon({ kind: "held", id: "short" })).rejects.toThrow();
    await expect(webxdcIcon({ kind: "instance", instance: "../x" })).rejects.toThrow();
    expect(invoke).not.toHaveBeenCalled();
  });
});
