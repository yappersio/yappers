import type { AppSnapshot } from "../../bridge/backend";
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
