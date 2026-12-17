import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";
import { discardIncompleteHistory, loadAccountBackupStatus, resumeAccountBackupImport, setBackupBuddies } from "./accountStateExport";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const account = "a".repeat(64);
const imported = {
  owner: account, ciphertextHash: "b".repeat(64), finishId: "4:7", versionRelation: "current",
  contacts: 0, contactsWaiting: 0, contactsFailed: 0, omittedPreferences: 0, omittedMetadata: 0,
  blocks: 0, spaces: 0, recordsLeft: 0, lanesLeft: 0, preferences: null, settingsSkipped: [],
  history: { parts: 4, entries: 3_000_000, imported: 1, refused: 0, incomplete: false },
};

it("file_003 resumes to the exact delivery and waits for a successful finish", async () => {
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(imported).mockRejectedValueOnce({ code: "account_import_file_changed" });
  await expect(resumeAccountBackupImport(account, "")).resolves.toMatchObject({ kind: "failed" });
  expect(invoke).toHaveBeenLastCalledWith("finish_account_backup_import", {
    accountId: account, ciphertextHash: imported.ciphertextHash, finishId: imported.finishId,
  });
  vi.mocked(invoke).mockResolvedValueOnce(imported).mockResolvedValueOnce(null);
  await expect(resumeAccountBackupImport(account, "")).resolves.toMatchObject({ kind: "imported" });
});

it("file_003 ignores a finish acknowledgement after the account changes", async () => {
  let current = true;
  let acknowledge!: (value: unknown) => void;
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(imported)
    .mockReturnValueOnce(new Promise((resolve) => { acknowledge = resolve; }));
  const result = resumeAccountBackupImport(account, "", undefined, () => current);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
  current = false;
  acknowledge(null);
  await expect(result).resolves.toEqual({ kind: "cancelled" });
});

it("file_003 leaves refused and gapped history pending until explicit discard", async () => {
  for (const refused of [0, 1]) {
    const history = { ...imported.history, refused, incomplete: true };
    vi.mocked(invoke).mockReset().mockResolvedValueOnce({ ...imported, history });
    await expect(resumeAccountBackupImport(account, "")).resolves.toMatchObject({ kind: "incomplete", history });
    expect(invoke).toHaveBeenCalledTimes(1);
  }
});

it("file_003 rejects changed owners and malformed history before finish", async () => {
  for (const invalid of [
    { owner: imported.ciphertextHash }, { finishId: "" }, { history: undefined },
    { history: { ...imported.history, imported: -1 } }, { history: { ...imported.history, refused: 1 } },
    { history: { ...imported.history, entries: 0 } }, { history: { ...imported.history, incomplete: "false" } },
  ]) {
    vi.mocked(invoke).mockReset().mockResolvedValueOnce({ ...imported, ...invalid });
    await expect(resumeAccountBackupImport(account, "")).resolves.toMatchObject({ kind: "failed" });
    expect(invoke).toHaveBeenCalledTimes(1);
  }
});

it("file_003 keeps the skipped file until its exact replacement is confirmed", async () => {
  vi.mocked(invoke).mockReset().mockResolvedValueOnce({ owner: account, replacementId: "4:6" });
  await expect(resumeAccountBackupImport(account, "")).resolves.toEqual({ kind: "skipped", replacementId: "4:6" });
  expect(invoke).toHaveBeenCalledTimes(1);
  vi.mocked(invoke).mockResolvedValueOnce(imported).mockResolvedValueOnce(null);
  await resumeAccountBackupImport(account, "", "4:6");
  expect(invoke).toHaveBeenNthCalledWith(2, "resume_account_backup_import", {
    accountId: account, rootPassword: null, replacementId: "4:6",
  });
});

it("file_003 discards only after a separate acknowledgment and ignores a superseded import", async () => {
  let current = true;
  vi.mocked(invoke).mockReset().mockImplementationOnce(async () => {
    current = false;
    return imported;
  });
  await expect(resumeAccountBackupImport(account, "", undefined, () => current)).resolves.toEqual({ kind: "cancelled" });
  expect(invoke).toHaveBeenCalledTimes(1);
  const partial = { ...imported, history: { ...imported.history, incomplete: true } };
  vi.mocked(invoke).mockResolvedValueOnce(partial);
  const result = await resumeAccountBackupImport(account, "");
  if (result.kind !== "incomplete") throw new Error("unexpected completion");
  vi.mocked(invoke).mockRejectedValueOnce({ code: "account_import_selection_changed" });
  await expect(discardIncompleteHistory(account, result)).resolves.toMatchObject({ kind: "failed" });
  expect(invoke).toHaveBeenLastCalledWith("finish_account_backup_import", {
    accountId: account, finishId: imported.finishId, ciphertextHash: imported.ciphertextHash, discardIncomplete: true,
  });
});

const buddy = {
  accountId: "a".repeat(64), trusted: true, trustsBack: true,
  verifiedAtMs: null, holdingBytes: 0,
};
const status = {
  importPending: false, ownBackup: null, buddies: [buddy], enabled: true,
  waitingForUnlock: false, heldForOthers: 0, heldBytes: 0, unverified: true,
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
