import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";

import { readLockIndicators } from "./lockIndicatorsBridge";

describe("the lock indicators boundary", () => {
  it("reads the content-free counts and the connection mode", async () => {
    vi.mocked(invoke).mockResolvedValue({ mirroredSpaces: 2, heldBackups: 1, privateMode: false });
    await expect(readLockIndicators()).resolves.toEqual({
      mirroredSpaces: 2,
      heldBackups: 1,
      privateMode: false,
    });
    expect(invoke).toHaveBeenCalledWith("lock_indicators");
  });

  it("refuses a mistyped or extra field", async () => {
    for (const value of [
      null,
      {},
      { mirroredSpaces: 0, heldBackups: 0, privateMode: "no" },
      { mirroredSpaces: -1, heldBackups: 0, privateMode: false },
      { mirroredSpaces: 0, heldBackups: 0, privateMode: false, spaceName: "Club" },
    ]) {
      vi.mocked(invoke).mockResolvedValue(value);
      await expect(readLockIndicators()).rejects.toThrow();
    }
  });
});
