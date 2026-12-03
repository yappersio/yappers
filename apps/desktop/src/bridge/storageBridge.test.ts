import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  parseStorageSnapshot,
  storageDelete,
  storagePrune,
  storageSnapshot,
  storageUnshare,
  type StorageSnapshot,
} from "./storageBridge";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const SNAPSHOT: StorageSnapshot = {
  capturedAtMs: 1_800_000_000_000,
  totalBytes: 1_536,
  partial: false,
  byScope: [{ key: "dm:a", name: "Aiko", files: 1, bytes: 1_024 }],
  byKind: [{ kind: "attachments", files: 1, bytes: 1_024 }],
  files: [{
    key: "dm:a:b:c", scopeKey: "dm:a", kind: "attachments", chat: "Aiko", name: "photo.png",
    mediaType: "image/png", bytes: 1_024, dateMs: 1_700_000_000_000, ownUpload: false,
    lastKnownHolder: true, unshared: false, removable: true, canDelete: false, needsConfirmation: true,
  }],
  yapps: [{
    instance: "0".repeat(32), name: "Checklist", scopeKey: "dm:a", chat: "Aiko", bytes: 512,
    updatedAtMs: 1_700_000_000_000, declaredQuotaBytes: 512, effectiveQuotaBytes: 512,
  }],
  unsharedScopes: [],
};

beforeEach(() => vi.mocked(invoke).mockReset());

describe("storage bridge", () => {
  it("reads the validated snapshot", async () => {
    vi.mocked(invoke).mockResolvedValue(SNAPSHOT);
    await expect(storageSnapshot()).resolves.toEqual(SNAPSHOT);
    expect(invoke).toHaveBeenCalledWith("storage_snapshot");
  });

  it("refuses an unknown kind or a fractional byte count", () => {
    expect(() => parseStorageSnapshot({
      ...SNAPSHOT,
      byKind: [{ kind: "secrets", files: 1, bytes: 1 }],
    })).toThrow();
    expect(() => parseStorageSnapshot({ ...SNAPSHOT, totalBytes: 1.5 })).toThrow();
  });

  it("deletes and prunes with the host binding", async () => {
    const binding = {
      accountId: "a", localDeviceId: "b", localDeviceGeneration: 1,
      sessionId: "1", networkGeneration: "1",
    };
    vi.mocked(invoke).mockResolvedValueOnce({ removed: 1, failed: 0 });
    await expect(storageDelete(binding, [{
      key: "dm:a:b:c", name: "photo.png", mediaType: "image/png", bytes: 1_024,
    }], true)).resolves.toEqual({ removed: 1, failed: 0 });
    expect(invoke).toHaveBeenLastCalledWith("storage_delete", {
      binding,
      input: {
        items: [{ key: "dm:a:b:c", name: "photo.png", mediaType: "image/png", bytes: 1_024 }],
        confirmLastCopy: true,
      },
    });

    vi.mocked(invoke).mockResolvedValueOnce({ removed: 2, failed: 0, freedBytes: 2_048 });
    const input = { olderThanAgeMs: 86_400_000, targetBytes: null, scopeKey: null, kind: null };
    await expect(storagePrune(binding, input)).resolves.toEqual({ removed: 2, failed: 0, freedBytes: 2_048 });
    expect(invoke).toHaveBeenLastCalledWith("storage_prune", { binding, input });
  });

  it("unshares a file or a chat", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await storageUnshare("chat", "dm:a", true);
    expect(invoke).toHaveBeenLastCalledWith("storage_unshare", {
      input: { kind: "chat", key: "dm:a", unshared: true },
    });
  });
});
