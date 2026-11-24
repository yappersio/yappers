import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { loadAccountBackupStatus, setBackupBuddies } from "./accountStateExport";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const buddy = {
  accountId: "a".repeat(64), trusted: true, trustsBack: true,
  verifiedAtMs: null, holdingBytes: 0,
};
const status = {
  importPending: false, ownBackup: null, buddies: [buddy], enabled: true,
  waitingForUnlock: false, heldForOthers: 0, heldBytes: 0, unverified: true, oldBackupsKept: false,
};

it.each(["verifiedAtMs", "holdingBytes"])("rejects a buddy missing %s", async (field) => {
  const malformed: Record<string, unknown> = { ...buddy };
  delete malformed[field];
  vi.mocked(invoke).mockResolvedValue({ ...status, buddies: [malformed] });
  await expect(loadAccountBackupStatus()).rejects.toMatchObject({ code: "backup_status_unavailable" });
});

it.each([-1, NaN, Infinity, 0.5])("rejects invalid backup numeric domains: %s", async (number) => {
  const invalid = [
    { ...status, heldForOthers: number }, { ...status, heldBytes: number },
    { ...status, buddies: [{ ...buddy, verifiedAtMs: number }] },
    { ...status, buddies: [{ ...buddy, holdingBytes: number }] },
    { ...status, ownBackup: { versionCounter: "1", createdAtMs: number, bytes: 0 } },
    { ...status, ownBackup: { versionCounter: "1", createdAtMs: 0, bytes: number } },
  ];
  for (const value of invalid) {
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(loadAccountBackupStatus()).rejects.toMatchObject({ code: "backup_status_unavailable" });
  }
});

it.each([undefined, {}, [], { versionCounter: "1", createdAtMs: 0 },
  { versionCounter: "-1", createdAtMs: 0, bytes: 0 }])("rejects malformed ownBackup %j", async (ownBackup) => {
  vi.mocked(invoke).mockResolvedValue({ ...status, ownBackup });
  await expect(loadAccountBackupStatus()).rejects.toMatchObject({ code: "backup_status_unavailable" });
});

it("accepts required null and zero fields", async () => {
  for (const ownBackup of [null, { versionCounter: "1", createdAtMs: 0, bytes: 0 }]) {
    const value = { ...status, ownBackup };
    vi.mocked(invoke).mockResolvedValue(value);
    await expect(loadAccountBackupStatus()).resolves.toEqual(value);
  }
});

it("reads the trust change outcome and refuses a missing or unknown one", async () => {
  vi.mocked(invoke).mockResolvedValue({ status, outcome: "alreadyKnown" });
  await expect(setBackupBuddies("a", ["b"], true, ""))
    .resolves.toEqual({ status, outcome: "alreadyKnown" });
  for (const outcome of [undefined, "done"]) {
    vi.mocked(invoke).mockResolvedValue({ status, outcome });
    await expect(setBackupBuddies("a", ["b"], true, ""))
      .rejects.toMatchObject({ code: "backup_status_unavailable" });
  }
});
