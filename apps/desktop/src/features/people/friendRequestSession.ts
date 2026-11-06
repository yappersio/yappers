import type { FriendControlResponse } from "../../bridge/backend";

export type FriendRequestOutcomeKind =
  | "direct_verified"
  | "mailbox_submitted"
  | "deferred"
  | "direct_only"
  | "retry_later"
  | "degraded";

export interface FriendRequestOutcome {
  kind: FriendRequestOutcomeKind;
  deliveryPath: FriendControlResponse["deliveryPath"];
  receiptVerified: boolean;
  outboxPending: boolean;
  issues: FriendRequestIssue[];
}

export type FriendRequestIssue =
  | "receipt_unverified"
  | "delivery_state_degraded"
  | "network_refresh_failed"
  | "friend_invite_preparation_failed";

export type FriendRequestSession =
  | { generation: number; phase: "idle" }
  | { generation: number; phase: "pending" }
  | {
      generation: number;
      phase: "settled";
      outcome: FriendRequestOutcome;
    }
  | { generation: number; phase: "failed"; errorCode: string };

export const initialFriendRequestSession: FriendRequestSession = {
  generation: 0,
  phase: "idle",
};

export function beginFriendRequest(
  session: FriendRequestSession,
): FriendRequestSession {
  return { generation: session.generation + 1, phase: "pending" };
}

export function abandonFriendRequest(
  session: FriendRequestSession,
): FriendRequestSession {
  return { generation: session.generation + 1, phase: "idle" };
}

export function settleFriendRequest(
  session: FriendRequestSession,
  generation: number,
  response: FriendControlResponse,
): FriendRequestSession {
  if (session.generation !== generation || session.phase !== "pending") {
    return session;
  }
  return {
    generation,
    phase: "settled",
    outcome: deriveFriendRequestOutcome(response),
  };
}

export function failFriendRequest(
  session: FriendRequestSession,
  generation: number,
  errorCode: string,
): FriendRequestSession {
  if (session.generation !== generation || session.phase !== "pending") {
    return session;
  }
  return { generation, phase: "failed", errorCode };
}

export function deriveFriendRequestOutcome(
  response: FriendControlResponse,
): FriendRequestOutcome {
  const issues: FriendRequestIssue[] = [];
  if (
    response.deliveryPath === "direct_receipt" &&
    !response.receiptVerified
  ) {
    issues.push("receipt_unverified");
  }
  if (response.deliveryStateDegraded) {
    issues.push("delivery_state_degraded");
  }
  if (response.networkRefreshFailed) {
    issues.push("network_refresh_failed");
  }
  if (!response.localFriendInvitePrepared) {
    issues.push("friend_invite_preparation_failed");
  }
  const kind =
    issues.length > 0
      ? "degraded"
      : response.deliveryPath === "direct_receipt" || response.deliveryPath === "direct_delivered"
        ? "direct_verified"
        : response.deliveryPath;
  return {
    kind,
    deliveryPath: response.deliveryPath,
    receiptVerified: response.receiptVerified,
    outboxPending: response.outboxPending,
    issues,
  };
}
