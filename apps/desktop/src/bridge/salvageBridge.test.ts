import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";

import {
  deleteOldData,
  listOldData,
  parseOldData,
  parseSalvageStatus,
  SALVAGE_NOTE_CODES,
  SALVAGE_OUTCOMES,
  salvageImport,
  salvageScan,
  salvageSkip,
  salvageStatus,
  type OldData,
} from "./salvageBridge";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

function rawCategory(overrides: Record<string, unknown> = {}) {
  return {
    key: "profile",
    label: "Profile",
    read: 3,
    damaged: 1,
    skipped: 0,
    bytes: 0,
    done: false,
    available: true,
    another_version: false,
    unreadable: false,
    not_found: false,
    outcome: "skipped",
    note_code: null,
    ...overrides,
  };
}

function rawStatus(overrides: Record<string, unknown> = {}) {
  return {
    state: "scanned",
    source: "C:\\data\\hub-2026-11-14",
    account_id: "a".repeat(64),
    old_device_id: "b".repeat(64),
    old_device_generation: 2,
    root_readable: true,
    root_needs_password: false,
    device_readable: true,
    categories: [rawCategory()],
    error: null,
    reminder_at_ms: null,
    updated_at_ms: 1_800_000_000_000,
    ...overrides,
  };
}

function rawOldData(overrides: Record<string, unknown> = {}) {
  return {
    path: "C:\\data\\hub-2026-11-14",
    name: "hub-2026-11-14",
    bytes: 12_345,
    modified_ms: 1_800_000_000_000,
    has_database: true,
    has_vault: true,
    ...overrides,
  };
}

beforeEach(() => {
  vi.mocked(invoke).mockReset();
});

describe("the salvage status", () => {
  it("reads every category state and count", () => {
    const parsed = parseSalvageStatus(
      rawStatus({
        categories: [
          rawCategory(),
          rawCategory({
            key: "dm_history",
            label: "DM history",
            another_version: true,
            outcome: "another_version",
            available: false,
            read: 0,
            damaged: 0,
          }),
        ],
      }),
    );
    expect(parsed.state).toBe("scanned");
    expect(parsed.categories[1]).toMatchObject({
      key: "dm_history",
      anotherVersion: true,
      available: false,
      read: 0,
      outcome: "another_version",
    });
    expect(parsed.accountId).toBe("a".repeat(64));
    expect(parsed.oldDeviceGeneration).toBe(2);
  });

  it("reads every stable outcome", () => {
    for (const outcome of SALVAGE_OUTCOMES) {
      expect(
        parseSalvageStatus(
          rawStatus({ categories: [rawCategory({ outcome })] }),
        ).categories[0].outcome,
      ).toBe(outcome);
    }
  });

  it("reads every note code and allows none", () => {
    for (const noteCode of SALVAGE_NOTE_CODES) {
      expect(
        parseSalvageStatus(
          rawStatus({
            categories: [rawCategory({ outcome: "noted", note_code: noteCode })],
          }),
        ).categories[0].noteCode,
      ).toBe(noteCode);
    }
    expect(parseSalvageStatus(rawStatus()).categories[0].noteCode).toBeNull();
  });

  it("accepts every state, a missing source and a missing reminder", () => {
    for (const state of [
      "unavailable",
      "available",
      "scanned",
      "importing",
      "completed",
      "skipped",
      "cancelled",
      "failed",
    ]) {
      expect(
        parseSalvageStatus(
          rawStatus({ state, source: null, reminder_at_ms: null, error: null }),
        ).state,
      ).toBe(state);
    }
  });

  it.each([
    ["an extra key", { ...rawStatus(), extra: true }],
    ["an unknown state", rawStatus({ state: "running" })],
    ["a missing state", rawStatus({ state: undefined })],
    ["a category with an extra key", rawStatus({ categories: [{ ...rawCategory(), extra: 1 }] })],
    ["a category with a text count", rawStatus({
      categories: [rawCategory({ read: "3" })],
    })],
    ["a category with an unknown flag", rawStatus({
      categories: [rawCategory({ done: "yes" })],
    })],
    ["a category with an unknown outcome", rawStatus({
      categories: [rawCategory({ outcome: "lost" })],
    })],
    ["a category with no outcome", rawStatus({
      categories: [rawCategory({ outcome: undefined })],
    })],
    ["a category with an unknown note code", rawStatus({
      categories: [rawCategory({ note_code: "left_out" })],
    })],
    ["a category with a missing note code", rawStatus({
      categories: [rawCategory({ note_code: undefined })],
    })],
    ["a category with a text note", rawStatus({
      categories: [rawCategory({ note: "The old database could not be read" })],
    })],
    ["a missing category list", rawStatus({ categories: undefined })],
    ["a source as a number", rawStatus({ source: 5 })],
    ["a generation as text", rawStatus({ old_device_generation: "2" })],
    ["a negative timestamp", rawStatus({ updated_at_ms: -1 })],
    ["a list", []],
    ["a string", "status"],
  ])("refuses %s", (_label, value) => {
    expect(() => parseSalvageStatus(value)).toThrow();
  });
});

describe("the old data list", () => {
  it("reads a folder's name, size, date and contents", () => {
    expect(parseOldData(rawOldData())).toEqual<OldData>({
      path: "C:\\data\\hub-2026-11-14",
      name: "hub-2026-11-14",
      bytes: 12_345,
      modifiedMs: 1_800_000_000_000,
      hasDatabase: true,
      hasVault: true,
    });
  });

  it("accepts a folder with no date and neither part", () => {
    expect(
      parseOldData(rawOldData({ modified_ms: null, has_database: false, has_vault: false })),
    ).toMatchObject({ modifiedMs: null, hasDatabase: false, hasVault: false });
  });

  it.each([
    ["an extra key", { ...rawOldData(), extra: true }],
    ["a missing name", rawOldData({ name: undefined })],
    ["an empty path", rawOldData({ path: "" })],
    ["a text size", rawOldData({ bytes: "12345" })],
    ["a missing vault flag", rawOldData({ has_vault: undefined })],
  ])("refuses %s", (_label, value) => {
    expect(() => parseOldData(value)).toThrow();
  });
});

describe("the salvage commands", () => {
  it("reads the journal", async () => {
    const status = rawStatus();
    vi.mocked(invoke).mockResolvedValue(status);
    await expect(salvageStatus()).resolves.toMatchObject({
      state: "scanned",
      source: status.source,
    });
    expect(invoke).toHaveBeenCalledWith("salvage_status");
  });

  it("scans and keeps a refusal code", async () => {
    vi.mocked(invoke).mockResolvedValue(rawStatus());
    await expect(salvageScan()).resolves.toMatchObject({ state: "scanned" });
    expect(invoke).toHaveBeenCalledWith("salvage_scan");
    vi.mocked(invoke).mockRejectedValue({ code: "salvage_busy" });
    await expect(salvageScan()).rejects.toEqual({ code: "salvage_busy" });
  });

  it("sends the chosen categories and only a password that was typed", async () => {
    vi.mocked(invoke).mockResolvedValue(rawStatus({ state: "importing" }));
    await salvageImport(["keys", "friends"]);
    expect(invoke).toHaveBeenLastCalledWith("salvage_import", {
      categories: ["keys", "friends"],
    });
    await salvageImport(["settings"], "old-password");
    expect(invoke).toHaveBeenLastCalledWith("salvage_import", {
      categories: ["settings"],
      password: "old-password",
    });
  });

  it("skips, lists and deletes", async () => {
    vi.mocked(invoke).mockResolvedValue(rawStatus({ state: "skipped" }));
    await expect(salvageSkip()).resolves.toMatchObject({ state: "skipped" });
    expect(invoke).toHaveBeenCalledWith("salvage_skip");

    vi.mocked(invoke).mockResolvedValue([rawOldData()]);
    await expect(listOldData()).resolves.toHaveLength(1);
    expect(invoke).toHaveBeenCalledWith("list_old_data");

    vi.mocked(invoke).mockResolvedValue(null);
    await expect(deleteOldData("C:\\data\\hub-2026-11-14")).resolves.toBeUndefined();
    expect(invoke).toHaveBeenLastCalledWith("delete_old_data", {
      path: "C:\\data\\hub-2026-11-14",
    });
  });
});
