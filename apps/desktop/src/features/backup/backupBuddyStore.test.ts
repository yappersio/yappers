import { afterEach, expect, it, vi } from "vitest";
import type { AccountBackupStatus } from "../settings/accountStateExport";
const load = vi.hoisted(() => vi.fn<() => Promise<AccountBackupStatus>>());
vi.mock("../settings/accountStateExport", () => ({ loadAccountBackupStatus: load }));
import { activateBackupBuddies, applyBackupBuddyStatus, backupBuddyStore, refreshBackupBuddies } from "./backupBuddyStore";
const empty: AccountBackupStatus = { importPending: false, ownBackup: null, buddies: [], enabled: true, waitingForUnlock: false, heldForOthers: 0, heldBytes: 0, unverified: false, oldBackupsKept: false };
const trusted = { ...empty, buddies: [{ accountId: "aiko", trusted: true, trustsBack: true, verifiedAtMs: 100, holdingBytes: 1000 }] };
afterEach(() => { activateBackupBuddies(null); load.mockReset(); });
it("a confirmed command answer wins over an older status request", async () => {
  let finish!: (status: AccountBackupStatus) => void;
  load.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  activateBackupBuddies("one");
  const pending = refreshBackupBuddies();
  applyBackupBuddyStatus("one", trusted);
  finish(empty); await pending;
  expect(backupBuddyStore.getState().status).toBe(trusted);
});
it("coalesces invalidations during a read into one fresh follow-up", async () => {
  let finish!: (status: AccountBackupStatus) => void;
  load.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; })).mockResolvedValueOnce(trusted);
  activateBackupBuddies("one");
  const first = refreshBackupBuddies(), second = refreshBackupBuddies();
  void refreshBackupBuddies(); finish(empty); await Promise.all([first, second]);
  expect(load).toHaveBeenCalledTimes(2);
  expect(backupBuddyStore.getState().status).toBe(trusted);
});
it("an old account's result cannot replace the newly activated account", async () => {
  let finish!: (status: AccountBackupStatus) => void;
  load.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; })).mockResolvedValueOnce(trusted);
  activateBackupBuddies("one"); const old = refreshBackupBuddies();
  activateBackupBuddies("two"); await refreshBackupBuddies();
  finish(empty); await old;
  expect(backupBuddyStore.getState().accountId).toBe("two");
  expect(backupBuddyStore.getState().status).toBe(trusted);
});
