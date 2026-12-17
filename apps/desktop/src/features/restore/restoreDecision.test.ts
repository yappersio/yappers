import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";

import type { RestoreBackupSearch, RestoreCopyKey } from "../../bridge/backend";
import { completeRestoreBackupInstall, resumeAccountBackupImport } from "../settings/accountStateExport";
import { rememberRestoreDisposition, restoreDecisionView, restoreDisposition, restoreReadGuard, restoreStepHolds } from "./restoreModel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const account = "a".repeat(64);
const copyA: RestoreCopyKey = {
  owner: account, version: "7", authorDeviceId: "b".repeat(64), authorGeneration: 1, ciphertextHash: "c".repeat(64),
};
const copyB: RestoreCopyKey = { ...copyA, authorDeviceId: "d".repeat(64), ciphertextHash: "e".repeat(64) };

function review(key: RestoreCopyKey): Extract<RestoreBackupSearch, { kind: "confirm_install" }> {
  return { kind: "confirm_install", action: { kind: "install", key, token: key.ciphertextHash }, version: key.version,
    holderAccount: null, holderName: null, foundAtMs: 1, preview: null, newerKnown: null };
}

function installed(key: RestoreCopyKey): Extract<RestoreBackupSearch, { kind: "installed" }> {
  return { kind: "installed", key, version: key.version, contacts: 1, contactsWaiting: 0, contactsFailed: 0,
    spaces: 0, recordsLeft: 0, ciphertextHash: null, preferences: null, settingsSkipped: [], history: null };
}

it("defers one review across a remount, then retries an exact finish for a copy with the same counter", async () => {
  const saved = new Map<string, string>();
  const session = () => ({
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => { saved.set(key, value); },
  });
  expect(restoreStepHolds({ kind: "searching", foreground: true, untilMs: 100 })).toBe(true);
  expect(restoreStepHolds(review(copyA))).toBe(true);
  expect(restoreDecisionView(review(copyA), false)).toBe("review");
  rememberRestoreDisposition(copyA, "deferred", session());
  const remounted = session();
  expect(restoreDecisionView(review(copyA), restoreDisposition(copyA, remounted) !== null)).toBeNull();
  expect(restoreDecisionView(review(copyB), restoreDisposition(copyB, remounted) !== null)).toBe("review");
  expect(restoreDecisionView(installed(copyB), restoreDisposition(copyB, remounted) !== null)).toBe("finish");

  const delivery = { ...installed(copyB), ciphertextHash: copyB.ciphertextHash };
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(delivery).mockRejectedValueOnce({ code: "account_import_selection_changed" })
    .mockResolvedValueOnce(delivery).mockResolvedValueOnce(null);
  await expect(completeRestoreBackupInstall(account, installed(copyB))).rejects.toMatchObject({ code: "account_import_selection_changed" });
  expect(restoreDisposition(copyB, remounted)).toBeNull();
  await expect(completeRestoreBackupInstall(account, installed(copyB))).resolves.toMatchObject({ kind: "finished", reload: false });
  expect(invoke).toHaveBeenNthCalledWith(1, "confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined });
  expect(invoke).toHaveBeenLastCalledWith("finish_account_backup_import", { accountId: account, ciphertextHash: copyB.ciphertextHash });
});

it("joins concurrent attempts for one copy and keeps partial history pending", async () => {
  const history = { parts: 2, entries: 10, imported: 6, refused: 1, incomplete: true };
  let deliver!: (value: unknown) => void;
  vi.mocked(invoke).mockReset().mockReturnValueOnce(new Promise((resolve) => { deliver = resolve; }));
  const first = completeRestoreBackupInstall(account, installed(copyB));
  expect(completeRestoreBackupInstall(account, installed(copyB))).toBe(first);
  await expect(completeRestoreBackupInstall(account, installed(copyA))).rejects.toMatchObject({ code: "account_import_selection_changed" });
  await expect(resumeAccountBackupImport(account, "")).resolves.toEqual({ kind: "failed", code: "account_import_file_changed" });
  deliver({ ...installed(copyB), history });
  await expect(first).resolves.toEqual({ kind: "incomplete", history });
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("ignores an old status and a late delivery after the account changes", async () => {
  let active = account;
  const current = () => active === account;
  const guard = restoreReadGuard(current);
  const beforeCommand = guard.read();
  guard.supersede();
  expect(beforeCommand()).toBe(false);
  const beforeSwitch = guard.read();
  let deliver!: (value: unknown) => void;
  vi.mocked(invoke).mockReset().mockReturnValueOnce(new Promise((resolve) => { deliver = resolve; }));
  const finishing = completeRestoreBackupInstall(account, installed(copyB), undefined, current);
  active = "f".repeat(64);
  deliver({ ...installed(copyB), ciphertextHash: copyB.ciphertextHash });
  expect(beforeSwitch()).toBe(false);
  await expect(finishing).resolves.toEqual({ kind: "cancelled" });
  expect(invoke).toHaveBeenCalledTimes(1);
});
