import { describe, expect, it } from "vitest";

import type { SyncStatus } from "../../bridge/syncStatusBridge";
import { syncFileFraction, syncLogoState, syncStatusRows } from "./syncStatusModel";

function status(overrides: Partial<SyncStatus> = {}): SyncStatus {
  return {
    accountId: "a".repeat(64),
    sessionId: 1,
    connection: "online_direct",
    devices: { total: 1, syncingWith: null },
    spaces: { total: 0, catchingUp: 0, recordsToFetch: null },
    messages: { waiting: 0, checkedAtMs: null },
    files: null,
    backup: null,
    call: null,
    ...overrides,
  };
}

describe("syncStatusRows", () => {
  it("always names the connection and this account's devices", () => {
    expect(syncStatusRows(status()).map((row) => row.kind)).toEqual([
      "connection",
      "devices",
    ]);
  });

  it("adds only the rows that apply", () => {
    const rows = syncStatusRows(status({
      spaces: { total: 4, catchingUp: 2, recordsToFetch: 30 },
      messages: { waiting: 3, checkedAtMs: 1_000 },
      files: { uploads: 1, downloads: 2, transferredBytes: 2, totalBytes: 8 },
      backup: { lastBackupAtMs: 500, holdingFor: 0 },
      call: { people: 2 },
    }));
    expect(rows.map((row) => row.kind)).toEqual([
      "connection",
      "devices",
      "spaces",
      "messages",
      "files",
      "backup",
      "call",
    ]);
    expect(rows[4]).toEqual({ kind: "files", uploads: 1, downloads: 2, fraction: 0.25 });
  });

  it("keeps messages for the mailbox check alone and hides an empty backup row", () => {
    const rows = syncStatusRows(status({
      messages: { waiting: 0, checkedAtMs: 5_000 },
      backup: { lastBackupAtMs: null, holdingFor: 2 },
    }));
    expect(rows.map((row) => row.kind)).toEqual(["connection", "devices", "messages", "backup"]);
  });
});

describe("syncFileFraction", () => {
  it("clamps to the whole file set and has no value without bytes", () => {
    expect(syncFileFraction({
      uploads: 1,
      downloads: 0,
      transferredBytes: 5,
      totalBytes: 10,
    })).toBe(0.5);
    expect(syncFileFraction({
      uploads: 1,
      downloads: 0,
      transferredBytes: 12,
      totalBytes: 10,
    })).toBe(1);
    expect(syncFileFraction({
      uploads: 1,
      downloads: 0,
      transferredBytes: 0,
      totalBytes: 0,
    })).toBeNull();
  });
});

describe("syncLogoState", () => {
  it("shows nothing when idle and a dot only for a real problem", () => {
    expect(syncLogoState(status())).toBe("idle");
    expect(syncLogoState(status({ connection: "offline" }))).toBe("attention");
    expect(syncLogoState(status({ connection: "online_servers" }))).toBe("idle");
  });

  it("rings while any work runs", () => {
    for (const working of [
      status({ devices: { total: 2, syncingWith: "Laptop" } }),
      status({ spaces: { total: 3, catchingUp: 1, recordsToFetch: null } }),
      status({ messages: { waiting: 1, checkedAtMs: null } }),
      status({ files: { uploads: 1, downloads: 0, transferredBytes: 1, totalBytes: 4 } }),
      status({ call: { people: 2 } }),
    ]) {
      expect(syncLogoState(working)).toBe("syncing");
    }
  });

  it("stays quiet after a failed read", () => {
    expect(syncLogoState(status({ messages: { waiting: 1, checkedAtMs: null } }), true)).toBe("idle");
    expect(syncLogoState(null)).toBe("idle");
  });
});
