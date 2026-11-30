import { describe, expect, it } from "vitest";

import type { StorageFile } from "../../bridge/storageBridge";
import { filterStorageFiles, selectedStorageBytes } from "./storageScreenModel";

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

  it("sums only the selected rows", () => {
    expect(selectedStorageBytes([rows[0]!, rows[2]!])).toBe(500);
    expect(selectedStorageBytes([])).toBe(0);
  });
});
