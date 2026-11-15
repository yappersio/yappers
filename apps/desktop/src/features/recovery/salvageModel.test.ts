import { describe, expect, it } from "vitest";

import type { SalvageCategory, SalvageStatus } from "../../bridge/salvageBridge";
import {
  canImportCategory,
  categoryBlockedReason,
  defaultSelection,
  doneCategories,
  importSelection,
  salvageTotals,
  visibleCategories,
} from "./salvageModel";

function category(overrides: Partial<SalvageCategory> = {}): SalvageCategory {
  return {
    key: "profile",
    label: "Profile",
    read: 2,
    damaged: 0,
    skipped: 0,
    bytes: 0,
    done: false,
    available: true,
    anotherVersion: false,
    unreadable: false,
    notFound: false,
    outcome: "skipped",
    noteCode: null,
    ...overrides,
  };
}

function status(overrides: Partial<SalvageStatus> = {}): SalvageStatus {
  return {
    state: "scanned",
    source: "C:\\data\\hub-old",
    accountId: "a".repeat(64),
    oldDeviceId: "b".repeat(64),
    oldDeviceGeneration: 1,
    rootReadable: true,
    rootNeedsPassword: false,
    deviceReadable: true,
    categories: [
      category({ key: "keys", label: "Account and device keys", read: 1 }),
      category({ key: "profile" }),
      category({ key: "friends", read: 213, damaged: 2 }),
      category({ key: "dm_history", read: 48_120, damaged: 37 }),
      category({ key: "settings", read: 4 }),
      category({ key: "sent_files", read: 3, bytes: 1024 }),
      category({ key: "identity", read: 1 }),
    ],
    error: null,
    reminderAtMs: null,
    updatedAtMs: 1,
    ...overrides,
  };
}

describe("the recovery categories", () => {
  it("shows the design's order and never the identity marker", () => {
    expect(visibleCategories(status()).map((row) => row.key)).toEqual([
      "keys",
      "profile",
      "friends",
      "dm_history",
      "settings",
      "sent_files",
    ]);
  });

  it("selects everything the keys can import", () => {
    expect(defaultSelection(status(), true)).toEqual([
      "keys",
      "profile",
      "friends",
      "dm_history",
      "settings",
      "sent_files",
    ]);
  });

  it("always sends the required keys when they can still be imported", () => {
    expect(importSelection(status(), new Set(["settings"]), true)).toEqual([
      "keys",
      "settings",
    ]);
    expect(importSelection(status(), new Set(["friends", "settings"]), true)).toEqual([
      "keys",
      "friends",
      "settings",
    ]);
  });

  it("refuses the account categories without the account root", () => {
    const noRoot = status({ rootReadable: false });
    const rows = new Map(visibleCategories(noRoot).map((row) => [row.key, row]));
    expect(canImportCategory(rows.get("keys")!, noRoot, true)).toBe(false);
    expect(canImportCategory(rows.get("friends")!, noRoot, true)).toBe(false);
    expect(canImportCategory(rows.get("settings")!, noRoot, true)).toBe(true);
    expect(canImportCategory(rows.get("dm_history")!, noRoot, true)).toBe(true);
  });

  it("offers local-only categories before the account exists only when keys bring it back", () => {
    const uninitialized = status();
    const rows = new Map(visibleCategories(uninitialized).map((row) => [row.key, row]));
    expect(canImportCategory(rows.get("dm_history")!, uninitialized, false)).toBe(true);
    expect(canImportCategory(rows.get("sent_files")!, uninitialized, false)).toBe(true);
    expect(defaultSelection(uninitialized, false)).toContain("dm_history");

    const noRoot = status({ rootReadable: false });
    const noRootRows = new Map(visibleCategories(noRoot).map((row) => [row.key, row]));
    expect(canImportCategory(noRootRows.get("dm_history")!, noRoot, false)).toBe(false);
    expect(canImportCategory(noRootRows.get("sent_files")!, noRoot, false)).toBe(false);
    expect(defaultSelection(noRoot, false)).toEqual(["settings"]);
  });

  it("keeps local-only categories out when the old account or device key is unreadable", () => {
    const noAccount = status({ accountId: null });
    const rows = new Map(visibleCategories(noAccount).map((row) => [row.key, row]));
    expect(canImportCategory(rows.get("dm_history")!, noAccount, true)).toBe(false);
    expect(canImportCategory(rows.get("sent_files")!, noAccount, true)).toBe(false);
    expect(canImportCategory(rows.get("settings")!, noAccount, true)).toBe(true);
    const noDevice = status({ deviceReadable: false });
    const dm = visibleCategories(noDevice).find((row) => row.key === "dm_history")!;
    expect(canImportCategory(dm, noDevice, true)).toBe(false);
  });

  it("names why a found row cannot be imported", () => {
    const noRoot = status({ rootReadable: false });
    const noRootRows = new Map(visibleCategories(noRoot).map((row) => [row.key, row]));
    expect(categoryBlockedReason(noRootRows.get("keys")!, noRoot, false)).toBe("accountKey");
    expect(categoryBlockedReason(noRootRows.get("friends")!, noRoot, true)).toBe(
      "accountKey",
    );
    expect(categoryBlockedReason(noRootRows.get("dm_history")!, noRoot, false)).toBe(
      "accountRestored",
    );
    const noDevice = status({ deviceReadable: false });
    const dm = visibleCategories(noDevice).find((row) => row.key === "dm_history")!;
    expect(categoryBlockedReason(dm, noDevice, true)).toBe("oldDeviceKey");
    expect(categoryBlockedReason(noRootRows.get("settings")!, noRoot, false)).toBeNull();
  });

  it("never selects a finished, version-gated or unreadable category again", () => {
    const rows = new Map(
      [
        category({ key: "friends", done: true }),
        category({ key: "spaces", available: false, anotherVersion: true }),
        category({ key: "blocks", available: false, unreadable: true }),
        category({ key: "backup_buddies", available: false, notFound: true }),
      ].map((row) => [row.key, row]),
    );
    for (const row of rows.values()) {
      expect(canImportCategory(row, status(), true)).toBe(false);
    }
  });
});

describe("the finished totals", () => {
  it("counts only the imported categories' read, damaged and bytes", () => {
    const totals = salvageTotals([
      category({ key: "keys", done: true, outcome: "imported", read: 1 }),
      category({
        key: "friends",
        done: true,
        outcome: "imported",
        read: 213,
        damaged: 2,
        skipped: 1,
      }),
      category({ key: "spaces", done: false, read: 99 }),
    ]);
    expect(totals).toEqual({ read: 214, damaged: 2, skipped: 1, bytes: 0, done: 2 });
    expect(doneCategories([
      category({ done: true }),
      category({ done: false }),
      category({ done: true }),
    ])).toBe(2);
  });

  it("keeps a noted category's scan out of the recovered counts", () => {
    const totals = salvageTotals([
      category({
        key: "settings",
        done: true,
        outcome: "imported",
        read: 4,
        damaged: 1,
        bytes: 2_048,
      }),
      category({
        key: "dm_history",
        done: true,
        outcome: "noted",
        noteCode: "database_unreadable",
        read: 48_120,
        damaged: 37,
        skipped: 3,
        bytes: 1_000_000,
      }),
    ]);
    expect(totals).toEqual({ read: 4, damaged: 1, skipped: 3, bytes: 2_048, done: 2 });
  });
});
