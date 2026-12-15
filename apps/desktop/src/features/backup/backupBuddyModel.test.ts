import { expect, it } from "vitest";
import { backupIsStale, backupTrustNotice, buddyProtection, holdingBuddies, protectingBuddies } from "./backupBuddyModel";
import type { AccountBackupStatus, BackupBuddyStatus } from "../settings/accountStateExport";

const now = 1_800_000_000_000;

function buddy(facts: Partial<BackupBuddyStatus> = {}): BackupBuddyStatus {
  return { accountId: "aiko", trusted: false, trustsBack: false, verifiedAtMs: null,
    holdingBytes: null, ...facts };
}

function status(buddies: BackupBuddyStatus[], enabled = true): AccountBackupStatus {
  return { enabled, buddies, ownBackup: { createdAtMs: now - 15 * 86400_000, bytes: 1000,
    versionCounter: "2" }, waitingForUnlock: false, unverified: true, heldForOthers: 0,
    heldBytes: 0, importPending: false };
}

it("reports a no-op or stale trust change and nothing when it applied", () => {
  expect(backupTrustNotice("recorded")).toBeNull();
  expect(backupTrustNotice("alreadyKnown")).toBe("alreadyKnown");
  expect(backupTrustNotice("stale")).toBe("stale");
});

it("derives one trust state from both directions and the verification", () => {
  // trusted, trustsBack → none / requested / trusted / mutual / verified.
  expect(buddyProtection(undefined)).toBe("none");
  expect(buddyProtection(buddy())).toBe("none");
  expect(buddyProtection(buddy({ trustsBack: true }))).toBe("requested");
  expect(buddyProtection(buddy({ trusted: true }))).toBe("trusted");
  expect(buddyProtection(buddy({ trusted: true, trustsBack: true }))).toBe("mutual");
  expect(buddyProtection(buddy({ trusted: true, trustsBack: true, verifiedAtMs: now })))
    .toBe("verified");
  // A verification only counts once both sides trust.
  expect(buddyProtection(buddy({ trustsBack: true, verifiedAtMs: now }))).toBe("requested");
  expect(buddyProtection(buddy({ trusted: true, verifiedAtMs: now }))).toBe("trusted");
});

it("claims protection only from mutual trust with a verified newest copy", () => {
  const oneSided = buddy({ trusted: true });
  const requested = buddy({ trustsBack: true });
  const mutual = buddy({ trusted: true, trustsBack: true });
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now });
  const verifiedWithHolding = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now,
    holdingBytes: 48_213 });
  expect(protectingBuddies(status([oneSided, requested, mutual]))).toEqual([]);
  expect(protectingBuddies(status([verified]))).toEqual([verified]);
  expect(protectingBuddies(status([verifiedWithHolding]))).toEqual([verifiedWithHolding]);
  // The rule is the old protectingFriends one: off means no protection is asserted.
  expect(protectingBuddies(status([verified], false))).toEqual([]);
  expect(protectingBuddies(null)).toEqual([]);
});

it("claims a kept copy only where holdingBytes proves it", () => {
  const held = buddy({ holdingBytes: 48_213 });
  const heldOneSided = buddy({ trusted: true, holdingBytes: 48_213 });
  const empty = buddy({ holdingBytes: 0 });
  expect(holdingBuddies(status([held, buddy()]))).toEqual([held]);
  expect(holdingBuddies(status([heldOneSided]))).toEqual([heldOneSided]);
  expect(holdingBuddies(status([empty]))).toEqual([empty]);
  expect(holdingBuddies(status([]))).toEqual([]);
  expect(holdingBuddies(null)).toEqual([]);
});

it("waits fourteen days from the newest backup or verification, and needs selected buddies", () => {
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now - 86400_000 });
  expect(backupIsStale(status([verified]), now)).toBe(false);
  expect(backupIsStale(status([buddy({ trusted: true })]), now)).toBe(true);
  expect(backupIsStale(status([buddy()]), now)).toBe(false);
  expect(backupIsStale(status([verified], false), now)).toBe(false);
});

it("checks every trusted friend without passing the list as function arguments", () => {
  const verified = buddy({ trusted: true, trustsBack: true, verifiedAtMs: now });
  expect(backupIsStale(status(Array(200_000).fill(verified)), now)).toBe(false);
});
