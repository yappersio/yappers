import type { AccountBackupStatus, BackupBuddyStatus } from "../settings/accountStateExport";
export type BuddyProtection = "none" | "requested" | "trusted" | "mutual" | "verified";
export function buddyProtection(buddy: BackupBuddyStatus | undefined): BuddyProtection {
  if (!buddy?.trusted) return buddy?.trustsBack ? "requested" : "none";
  if (!buddy.trustsBack) return "trusted";
  return buddy.verifiedAtMs === null ? "mutual" : "verified";
}
export function backupIsStale(status: AccountBackupStatus, now: number): boolean {
  if (!status.enabled || !status.ownBackup || !status.buddies.some(buddy => buddy.trusted)) return false;
  const checks = status.buddies.filter(buddy => buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null).map(buddy => buddy.verifiedAtMs!);
  const latest = checks.length ? Math.max(...checks) : status.ownBackup.createdAtMs;
  return now - latest >= 14 * 24 * 60 * 60 * 1000;
}
