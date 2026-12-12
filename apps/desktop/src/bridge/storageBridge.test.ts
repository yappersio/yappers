import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  parseStorageSnapshot,
  storageDelete,
  storagePrune,
  storageSnapshot,
  storageUnshare,
  storageYappDelete,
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
    instance: "0".repeat(32), name: "Checklist", iconHash: null, context: "dm", scopeKey: "dm:a",
    chat: "Aiko", bytes: 512, stateBytes: 256, webStorageBytes: 256, bundleBytes: 4_096,
    createdAtMs: 1_700_000_000_000, lastOpenedAtMs: null, hosted: false,
  }],
  unsharedScopes: [],
  yappCleanup: { lastPassAtMs: null, freedBytes: 0, cleaned: 0 },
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

  it("refuses a Yapp row of an unknown place or with a malformed id", () => {
    const yapp = SNAPSHOT.yapps[0]!;
    expect(() => parseStorageSnapshot({ ...SNAPSHOT, yapps: [{ ...yapp, context: "space" }] })).toThrow();
    expect(() => parseStorageSnapshot({ ...SNAPSHOT, yapps: [{ ...yapp, instance: "zz" }] })).toThrow();
    expect(() => parseStorageSnapshot({ ...SNAPSHOT, yappCleanup: { lastPassAtMs: null, freedBytes: -1, cleaned: 0 } }))
      .toThrow();
  });

  it("keeps single and bulk clears scoped to the confirmed instances", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ cleared: 1, failed: 0, freedBytes: 512 });
    await expect(storageYappDelete({ instances: ["0".repeat(32)] }))
      .resolves.toEqual({ cleared: 1, failed: 0, freedBytes: 512 });
    expect(invoke).toHaveBeenLastCalledWith("storage_yapp_delete", {
      input: { instances: ["0".repeat(32)], all: false },
    });
    const instances = ["0".repeat(32), "1".repeat(32)];
    vi.mocked(invoke).mockResolvedValueOnce({ cleared: 2, failed: 0, freedBytes: 9 });
    await storageYappDelete({ instances });
    expect(invoke).toHaveBeenLastCalledWith("storage_yapp_delete", { input: { instances, all: false } });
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
