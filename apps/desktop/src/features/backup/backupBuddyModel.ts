import type { AccountBackupStatus, BackupBuddyStatus, BackupTrustChange } from "../settings/accountStateExport";

// The native bridge validates the first page. Validate the additive fields and
// every continuation before using any of them to claim protection.
export function backupStatusDetails(status: AccountBackupStatus | null) {
  const buddies: BackupBuddyStatus[] = [];
  let unsigned = 0, unconfirmed = 0;
  const invalid = () => ({ buddies: [] as BackupBuddyStatus[], unsigned: 0, unconfirmed: 0,
    importUnavailable: true, unavailable: true });
  const extra = status as (AccountBackupStatus & { importUnavailable?: unknown; buddyPages?: unknown }) | null;
  if (extra?.importUnavailable !== undefined && typeof extra.importUnavailable !== "boolean") return invalid();
  const pages: unknown = extra?.buddyPages === undefined ? [] : extra.buddyPages;
  if (!Array.isArray(pages)) return invalid();
  const count = (value: unknown) => value === null || (typeof value === "number" && Number.isSafeInteger(value) && value >= 0);
  for (let i = -1; i < pages.length; i++) {
    const page: unknown = i < 0 ? status?.buddies ?? [] : pages[i];
    if (!Array.isArray(page) || page.length > 65_536) return invalid();
    for (const entry of page as unknown[]) {
      if (typeof entry !== "object" || entry === null) return invalid();
      const row = entry as BackupBuddyStatus & { withdrawn?: unknown };
      if (typeof row.accountId !== "string" || typeof row.trusted !== "boolean" || typeof row.trustsBack !== "boolean"
        || !count(row.verifiedAtMs) || !count(row.holdingBytes)
        || (row.withdrawn !== undefined && typeof row.withdrawn !== "boolean")
        || (row.trusted && row.withdrawn)) return invalid();
      buddies.push(row);
      if (row.trusted) unsigned++;
      if (row.withdrawn) unconfirmed++;
    }
  }
  return { buddies, unsigned, unconfirmed, importUnavailable: extra?.importUnavailable === true, unavailable: false };
}

export function partialSaveWarning(code: string): "partial" | "partialUnconfirmed" | null {
  if (code === "account_export_partial_saved") return "partial";
  if (code === "account_export_partial_unconfirmed") return "partialUnconfirmed";
  return null;
}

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
  return backupStatusDetails(status).buddies.filter(buddy =>
    buddy.trusted && buddy.trustsBack && buddy.verifiedAtMs !== null);
}

/** Friends whose backup this account actually keeps here (`holdingBytes` is the proof). */
export function holdingBuddies(status: AccountBackupStatus | null): BackupBuddyStatus[] {
  return backupStatusDetails(status).buddies.filter(buddy => buddy.holdingBytes !== null);
}

export function backupIsStale(status: AccountBackupStatus, now: number): boolean {
  if (!status.enabled || !status.ownBackup) return false;
  let trusted = false;
  let latestCheck: number | null = null;
  const details = backupStatusDetails(status);
  if (details.unavailable) return true;
  for (const buddy of details.buddies) {
    if (!buddy.trusted) continue;
    trusted = true;
    if (buddy.trustsBack && buddy.verifiedAtMs !== null) {
      latestCheck = Math.max(latestCheck ?? buddy.verifiedAtMs, buddy.verifiedAtMs);
    }
  }
  if (!trusted) return false;
  const latest = latestCheck ?? status.ownBackup.createdAtMs;
  return now - latest >= 14 * 24 * 60 * 60 * 1000;
}
