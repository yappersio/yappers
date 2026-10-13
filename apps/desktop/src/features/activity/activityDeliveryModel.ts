import type { ActivityItemSnapshot, DeliveryActionResponse, DeliveryRetryOutcome } from "../../bridge/backend";

export function activityIsWaiting(item: ActivityItemSnapshot): boolean {
  return item.direction === "outgoing" && (item.state === "pending" || item.state === "retrying") &&
    !item.issue.needsUserAction;
}

export type ActivityDisplayState = ActivityItemSnapshot["state"] | "waiting" | "cancelled";

/** Local cancellation is stored as Failed; the reader sees the current derived reason instead. */
export function activityDisplayState(item: ActivityItemSnapshot): ActivityDisplayState {
  const reason = item.issue.reason;
  if (reason === "cancelled") return "cancelled";
  if (reason === "expired") return "expired";
  return activityIsWaiting(item) ? "waiting" : item.state;
}

export function activityDeliveryTone(item: ActivityItemSnapshot): "attention" | "success" | "neutral" {
  const { issue } = item;
  if (issue.needsUserAction) return "attention";
  if (issue.reason === "none" && (item.state === "sent" || item.state === "received")) return "success";
  return "neutral";
}

export type ActivityStreamEntry = { kind: "delivery"; item: ActivityItemSnapshot } |
  { kind: "waiting"; peerAccountId: string; items: ActivityItemSnapshot[] };

/** Fold only waiting DMs, preserve the first row's place, and never merge actionable/refused rows. */
export function groupWaitingActivity(items: readonly ActivityItemSnapshot[]): ActivityStreamEntry[] {
  const groups = new Map<string, ActivityItemSnapshot[]>();
  for (const item of items) {
    if (item.packetKind !== "generic" || !activityIsWaiting(item)) continue;
    const group = groups.get(item.peerAccountId) ?? [];
    group.push(item); groups.set(item.peerAccountId, group);
  }
  const emitted = new Set<string>();
  return items.flatMap((item): ActivityStreamEntry[] => {
    const group = groups.get(item.peerAccountId);
    if (item.packetKind !== "generic" || !activityIsWaiting(item) || group === undefined || group.length < 2)
      return [{ kind: "delivery", item }];
    if (emitted.has(item.peerAccountId)) return [];
    emitted.add(item.peerAccountId);
    return [{ kind: "waiting", peerAccountId: item.peerAccountId, items: group }];
  });
}

export type ActivityActionResult =
  | { kind: "retry"; outcome: DeliveryRetryOutcome | null; completedAtMs: number }
  | { kind: "cancel"; state: DeliveryActionResponse["state"]; mailboxDelete: DeliveryActionResponse["mailboxDelete"]; completedAtMs: number }
  | { kind: "error"; code: string; completedAtMs: number };

/** A command owns its account lifetime even when A changes to B and back before its promise answers. */
export function createActivityActionScope(readAccount: () => string | null,
  subscribeAccount: (listener: () => void) => () => void, targetIsCurrent: () => boolean,
  onInvalidated: () => void = () => {}) {
  const account = readAccount();
  let valid = account !== null;
  const unsubscribe = subscribeAccount(() => {
    if (valid && readAccount() !== account) { valid = false; onInvalidated(); }
  });
  return {
    account,
    isCurrent: () => valid && readAccount() === account && targetIsCurrent(),
    dispose: () => { valid = false; unsubscribe(); },
  };
}
