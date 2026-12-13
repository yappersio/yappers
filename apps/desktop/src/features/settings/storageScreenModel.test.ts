import { UNLIMITED_CACHE_BYTES } from "./contentPolicyModel";
import { describe, expect, it } from "vitest";

import type { StorageFile } from "../../bridge/storageBridge";
import { cacheUsage, filterStorageFiles, selectedStorageBytes, storageTargetChoices } from "./storageScreenModel";

function file(overrides: Partial<StorageFile>): StorageFile {
  return {
    key: "key", scopeKey: "dm:a", kind: "attachments", chat: "A", name: "a.bin",
    mediaType: "application/octet-stream", bytes: 10, dateMs: 1, ownUpload: false,
    lastKnownHolder: false, unshared: false, removable: true, canDelete: true,
    needsConfirmation: false,
    ...overrides,
  };
}

const rows = [
  file({ key: "1", name: "old-large.bin", bytes: 300, dateMs: 10 }),
  file({ key: "2", name: "new-small.bin", bytes: 100, dateMs: 30 }),
  file({ key: "3", name: "middle.bin", bytes: 200, dateMs: 20, kind: "stickers", scopeKey: "device" }),
];

describe("storage screen model", () => {
  it("filters by kind and chat, then sorts by the chosen column", () => {
    expect(filterStorageFiles(rows, "attachments", "all", "date", "en").map((row) => row.key))
      .toEqual(["2", "1"]);
    expect(filterStorageFiles(rows, "all", "device", "size", "en").map((row) => row.key))
      .toEqual(["3"]);
    expect(filterStorageFiles(rows, "all", "all", "name", "en").map((row) => row.key))
      .toEqual(["3", "2", "1"]);
  });

  it("keeps disabled, unlimited and limited cache readings separate from device storage", () => {
    expect(cacheUsage(null)).toBeNull();
    expect(cacheUsage({ maxDiskBytes: 0, ciphertextBytes: 12 })).toEqual({ kind: "disabled", used: 12 });
    expect(cacheUsage({ maxDiskBytes: UNLIMITED_CACHE_BYTES, ciphertextBytes: 12 })).toEqual({ kind: "unlimited", used: 12 });
    expect(cacheUsage({ maxDiskBytes: 48, ciphertextBytes: 12 })).toEqual({ kind: "limited", used: 12, limit: 48, fraction: 0.25 });
  });

  it("sums only the selected rows", () => {
    expect(selectedStorageBytes([rows[0]!, rows[2]!])).toBe(500);
    expect(selectedStorageBytes([])).toBe(0);
  });

  it("offers only size targets that would remove something, largest first", () => {
    const gib = 1024 * 1024 * 1024;
    expect(storageTargetChoices(6 * gib)).toEqual([5 * gib, gib, 256 * 1024 * 1024, 100 * 1024 * 1024, 50 * 1024 * 1024, 10 * 1024 * 1024]);
    expect(storageTargetChoices(gib)).toEqual([256 * 1024 * 1024, 100 * 1024 * 1024, 50 * 1024 * 1024, 10 * 1024 * 1024]);
    expect(storageTargetChoices(1)).toEqual([]);
    expect(storageTargetChoices(0)).toEqual([]);
  });
});
