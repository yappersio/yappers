import { describe, expect, it } from "vitest";

import { parseWebxdcInstance, parseWebxdcStatus } from "./webxdcBridge";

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
