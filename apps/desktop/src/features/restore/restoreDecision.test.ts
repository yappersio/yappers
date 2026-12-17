import { invoke } from "@tauri-apps/api/core";
import { expect, it, vi } from "vitest";

import type { RestoreBackupSearch, RestoreCopyKey } from "../../bridge/backend";
import { completeRestoreBackupInstall } from "../settings/accountStateExport";
import { restoreStepHolds } from "./restoreModel";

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

it("keeps review in the backup step even without a known newer version", () => {
  expect(restoreStepHolds({ kind: "searching", foreground: true, untilMs: 100 })).toBe(true);
  expect(restoreStepHolds(review(copyA))).toBe(true);
  expect(restoreStepHolds(review(copyB))).toBe(true);
});

it("applies the exact read-only install and retries a rejected finish", async () => {
  const delivery = { ...installed(copyB), ciphertextHash: copyB.ciphertextHash };
  vi.mocked(invoke).mockReset().mockResolvedValueOnce(delivery).mockRejectedValueOnce({ code: "account_import_selection_changed" })
    .mockResolvedValueOnce(delivery).mockResolvedValueOnce(null);
  await expect(completeRestoreBackupInstall(account, installed(copyB))).rejects.toMatchObject({ code: "account_import_selection_changed" });
  await expect(completeRestoreBackupInstall(account, installed(copyB))).resolves.toMatchObject({ kind: "finished", reload: false });
  expect(invoke).toHaveBeenNthCalledWith(1, "confirm_restore_backup", { action: { kind: "apply", key: copyB }, rootPassword: undefined });
  expect(invoke).toHaveBeenLastCalledWith("finish_account_backup_import", { accountId: account, ciphertextHash: copyB.ciphertextHash });
});
