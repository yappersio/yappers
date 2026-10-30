import { expect, it } from "vitest";
import { backupIsStale, buddyProtection, protectingFriends } from "./backupBuddyModel";
import type { AccountBackupStatus, BackupBuddyStatus } from "../settings/accountStateExport";
const buddy: BackupBuddyStatus = { accountId: "aiko", trusted: false, trustsBack: true, verifiedAtMs: null, holdingBytes: null };
const now = 1_800_000_000_000;
const status: AccountBackupStatus = { enabled: true, buddies: [buddy], ownBackup: { createdAtMs: now - 15 * 86400_000, bytes: 1000, versionCounter: "2" }, waitingForUnlock: false, unverified: true, heldForOthers: 0, heldBytes: 0, importPending: false };
it("distinguishes trust, mutual trust and verified protection", () => {
  expect(buddyProtection(undefined)).toBe("none");
  expect(buddyProtection(buddy)).toBe("none");
  expect(buddyProtection({ ...buddy, trusted: true, trustsBack: false })).toBe("trusted");
  expect(buddyProtection({ ...buddy, trusted: true })).toBe("mutual");
  expect(buddyProtection({ ...buddy, trusted: true, verifiedAtMs: now })).toBe("verified");
});
it("does not claim an unverified or disabled backup is protected", () => {
  expect(protectingFriends(status)).toBe(0);
  expect(protectingFriends({ ...status, buddies: [{ ...buddy, trusted: true, verifiedAtMs: now }] })).toBe(1);
  expect(protectingFriends({ ...status, enabled: false, buddies: [{ ...buddy, trusted: true, verifiedAtMs: now }] })).toBe(0);
});
it("waits fourteen days from the newest backup or verification, and needs selected buddies", () => {
  expect(backupIsStale(status, now)).toBe(false);
  expect(backupIsStale({ ...status, buddies: [{ ...buddy, trusted: true }] }, now)).toBe(true);
  expect(backupIsStale({ ...status, buddies: [{ ...buddy, trusted: true, verifiedAtMs: now - 86400_000 }] }, now)).toBe(false);
  expect(backupIsStale({ ...status, enabled: false }, now)).toBe(false);
});
