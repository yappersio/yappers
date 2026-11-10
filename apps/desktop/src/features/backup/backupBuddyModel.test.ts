import { expect, it } from "vitest";
import { backupIsStale, buddyProtection } from "./backupBuddyModel";
import type { AccountBackupStatus, BackupBuddyStatus } from "../settings/accountStateExport";
const buddy: BackupBuddyStatus = { accountId: "aiko", trusted: false, trustsBack: true, verifiedAtMs: null, holdingBytes: null };
const now = 1_800_000_000_000;
const status: AccountBackupStatus = { enabled: true, buddies: [buddy], ownBackup: { createdAtMs: now - 15 * 86400_000, bytes: 1000, versionCounter: "2" }, waitingForUnlock: false, unverified: true, heldForOthers: 0, heldBytes: 0, importPending: false };
it("distinguishes a request, trust, mutual trust and verified protection", () => {
  expect(buddyProtection(undefined)).toBe("none");
  expect(buddyProtection({ ...buddy, trustsBack: false })).toBe("none");
  expect(buddyProtection(buddy)).toBe("requested");
  expect(buddyProtection({ ...buddy, trusted: true, trustsBack: false })).toBe("trusted");
  expect(buddyProtection({ ...buddy, trusted: true })).toBe("mutual");
  expect(buddyProtection({ ...buddy, trusted: true, verifiedAtMs: now })).toBe("verified");
});
it("waits fourteen days from the newest backup or verification, and needs selected buddies", () => {
  expect(backupIsStale(status, now)).toBe(false);
  expect(backupIsStale({ ...status, buddies: [{ ...buddy, trusted: true }] }, now)).toBe(true);
  expect(backupIsStale({ ...status, buddies: [{ ...buddy, trusted: true, verifiedAtMs: now - 86400_000 }] }, now)).toBe(false);
  expect(backupIsStale({ ...status, enabled: false }, now)).toBe(false);
});
