import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  getStorageCompactionStatus,
  parseStorageCompactionStatus,
  requestStorageCompaction,
  STORAGE_COMPACTION_OUTCOMES,
  type StorageCompactionStatus,
} from "./storageCompactionBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const STATUS: StorageCompactionStatus = {
  fileBytes: 734_003_200,
  requested: false,
  lastOutcome: "compacted",
  lastCompactedAtMs: 1_800_000_000_000,
};

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("storage compaction status", () => {
  it("reads the size, the request and the last result", async () => {
    vi.mocked(invoke).mockResolvedValue(STATUS);
    await expect(getStorageCompactionStatus()).resolves.toEqual(STATUS);
    expect(invoke).toHaveBeenCalledWith("storage_compaction_status");
  });

  it("accepts every outcome and the first start's nulls", () => {
    for (const lastOutcome of [...STORAGE_COMPACTION_OUTCOMES, null]) {
      expect(parseStorageCompactionStatus({
        fileBytes: 0,
        requested: false,
        lastOutcome,
        lastCompactedAtMs: null,
      })).toEqual({ fileBytes: 0, requested: false, lastOutcome, lastCompactedAtMs: null });
    }
  });

  it.each([
    ["an extra key", { ...STATUS, extra: 1 }],
    ["no size", { ...STATUS, fileBytes: undefined }],
    ["a fraction of a byte", { ...STATUS, fileBytes: 1.5 }],
    ["a negative size", { ...STATUS, fileBytes: -1 }],
    ["a size as text", { ...STATUS, fileBytes: "734003200" }],
    ["no request flag", { ...STATUS, requested: undefined }],
    ["a request flag as text", { ...STATUS, requested: "false" }],
    ["an unknown outcome", { ...STATUS, lastOutcome: "failed" }],
    ["a missing outcome", { ...STATUS, lastOutcome: undefined }],
    ["a timestamp as text", { ...STATUS, lastCompactedAtMs: "1800000000000" }],
    ["a negative timestamp", { ...STATUS, lastCompactedAtMs: -1 }],
    ["a missing timestamp", { ...STATUS, lastCompactedAtMs: undefined }],
    ["a list", []],
    ["a string", "status"],
  ])("refuses %s", (_label, value) => {
    expect(() => parseStorageCompactionStatus(value)).toThrow();
  });

  it("hands a refusal on with its code", async () => {
    vi.mocked(invoke).mockRejectedValue({ code: "app_locked" });
    const error = await getStorageCompactionStatus().catch((caught: unknown) => caught);
    expect(error).toEqual({ code: "app_locked" });
  });
});

describe("requesting a compaction", () => {
  it("asks for the next start and takes no answer", async () => {
    vi.mocked(invoke).mockResolvedValue(null);
    await expect(requestStorageCompaction()).resolves.toBeUndefined();
    expect(invoke).toHaveBeenCalledWith("request_storage_compaction");
  });
});
