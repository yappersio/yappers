import type { ActivityItemSnapshot, AppSnapshot } from "../../bridge/backend";
import type { RefreshState } from "../../state/canonical/canonicalStore";

export type HomeAttention =
  | { kind: "pending-relationships"; count: number }
  | { kind: "content-storage-degraded" }
  | { kind: "network-state"; state: "error" }
  | { kind: "refreshing" }
  | { kind: "refresh-failed"; code: string };

export function deriveHomeAttention({
  pendingContacts,
  contentStorageDegraded,
  networkState,
  refreshState,
}: {
  pendingContacts: number;
  contentStorageDegraded: boolean;
  networkState: AppSnapshot["backend"]["network"]["state"];
  refreshState: RefreshState;
}): HomeAttention[] {
  const attention: HomeAttention[] = [];
  if (pendingContacts > 0) {
    attention.push({ kind: "pending-relationships", count: pendingContacts });
  }
  if (contentStorageDegraded) {
    attention.push({ kind: "content-storage-degraded" });
  }
  // Only a real failure needs the person; a network still starting (a cold start's stopped
  // snapshot included, C27) is not attention.
  if (networkState === "error") {
    attention.push({ kind: "network-state", state: networkState });
  }
  if (refreshState.kind === "refreshing") {
    attention.push({ kind: "refreshing" });
  } else if (refreshState.kind === "error") {
    attention.push({ kind: "refresh-failed", code: refreshState.code });
  }
  return attention;
}

/** One line of Home's recent activity: a person's deliveries that share a direction and state. */
export interface HomeActivityGroup {
  key: string;
  peerAccountId: string;
  direction: ActivityItemSnapshot["direction"];
  state: ActivityItemSnapshot["state"];
  count: number;
  latestMs: number;
}

/**
 * Folds recent deliveries into one line per person, direction and state, newest first, so six
 * messages from one friend read as one line with a count, never six near-identical rows.
 */
export function groupRecentActivity(
  items: readonly ActivityItemSnapshot[],
  limit: number,
): HomeActivityGroup[] {
  const groups = new Map<string, HomeActivityGroup>();
  for (const item of items) {
    const key = `${item.peerAccountId}:${item.direction}:${item.state}`;
    const group = groups.get(key);
    if (group === undefined) {
      groups.set(key, { key, peerAccountId: item.peerAccountId, direction: item.direction,
        state: item.state, count: 1, latestMs: item.createdAtMs });
    } else {
      group.count += 1;
      group.latestMs = Math.max(group.latestMs, item.createdAtMs);
    }
  }
  return [...groups.values()].sort((left, right) => right.latestMs - left.latestMs).slice(0, limit);
}

/** An activity line's time, short: the time of day for today, else the day and month. */
export function formatActivityTime(atMs: number, nowMs: number, localeTag: string): string {
  const at = new Date(atMs), now = new Date(nowMs);
  const today = at.getFullYear() === now.getFullYear() && at.getMonth() === now.getMonth() &&
    at.getDate() === now.getDate();
  return new Intl.DateTimeFormat(localeTag, today ? { hour: "2-digit", minute: "2-digit" }
    : { day: "numeric", month: "short" }).format(at);
}
