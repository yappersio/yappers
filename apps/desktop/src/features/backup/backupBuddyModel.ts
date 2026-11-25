import type { AccountBackupStatus, BackupBuddyStatus, BackupTrustChange } from "../settings/accountStateExport";

/** The honest notice a trust change earns when it was a no-op or a stale refusal. */
export type BackupTrustNotice = "alreadyKnown" | "stale";

/** `null` when the change applied; otherwise the notice key the UI shows. */
export function backupTrustNotice(outcome: BackupTrustChange): BackupTrustNotice | null {
  return outcome === "recorded" ? null : outcome;
}

/**
 * One friend's trust state. `trusted` is this account's choice; `trustsBack` the friend's. Only
 * both directions plus a verified copy mean protection; `holdingBytes` is a separate fact (the
 * friend's copy kept here).
 */
export type BuddyProtection = "none" | "requested" | "trusted" | "mutual" | "verified";

export function buddyProtection(buddy: BackupBuddyStatus | undefined): BuddyProtection {
  if (!buddy?.trusted) return buddy?.trustsBack ? "requested" : "none";
  if (!buddy.trustsBack) return "trusted";
  return buddy.verifiedAtMs === null ? "mutual" : "verified";
}

/**
 * Friends whose newest backup this account can rely on: both sides trust and the friend has
 * proved it holds the newest copy. One-sided trust and unchecked mutual trust never count.
 */
export function protectingBuddies(status: AccountBackupStatus | null): BackupBuddyStatus[] {
  if (!status?.enabled) return [];
  return status.buddies.filter(buddy =>
    buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null);
}

/** Friends whose backup this account actually keeps here (`holdingBytes` is the proof). */
export function holdingBuddies(status: AccountBackupStatus | null): BackupBuddyStatus[] {
  return status?.buddies.filter(buddy => buddy.holdingBytes !== null) ?? [];
}

export function backupIsStale(status: AccountBackupStatus, now: number): boolean {
  if (!status.enabled || !status.ownBackup || !status.buddies.some(buddy => buddy.trusted)) return false;
  const checks = status.buddies.filter(buddy => buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null).map(buddy => buddy.verifiedAtMs!);
  const latest = checks.length ? Math.max(...checks) : status.ownBackup.createdAtMs;
  return now - latest >= 14 * 24 * 60 * 60 * 1000;
}
