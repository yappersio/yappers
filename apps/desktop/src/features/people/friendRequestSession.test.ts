import { describe, expect, it } from "vitest";

import type { FriendControlResponse } from "../../bridge/backend";
import {
  abandonFriendRequest,
  beginFriendRequest,
  deriveFriendRequestOutcome,
  friendRequestNotice,
  initialFriendRequestSession,
  settleFriendRequest,
} from "./friendRequestSession";

describe("friend request session", () => {
  it("says nothing for a request that reached the friend or their mailbox, even with issues", () => {
    expect(friendRequestNotice(deriveFriendRequestOutcome(response("direct_receipt", true)))).toBeNull();
    expect(friendRequestNotice(deriveFriendRequestOutcome(response("mailbox_submitted", false, {
      deliveryStateDegraded: true,
    })))).toBeNull();
  });
  it("names a request that is still on this device once", () => {
    expect(friendRequestNotice(deriveFriendRequestOutcome(response("deferred", false)))).toBe("queued");
    expect(friendRequestNotice(deriveFriendRequestOutcome(response("direct_only", false)))).toBe("queued");
    expect(friendRequestNotice(deriveFriendRequestOutcome(response("retry_later", false)))).toBe("retry_later");
  });
  it("keeps a direct-only request pending without claiming a receipt or mailbox custody", () => {
    expect(deriveFriendRequestOutcome(response("direct_only", false))).toMatchObject({
      kind: "direct_only", receiptVerified: false, outboxPending: true, issues: [],
    });
  });
  it("preserves delivery semantics without upgrading mailbox or deferred paths", () => {
    expect(
      deriveFriendRequestOutcome(response("direct_receipt", true)).kind,
    ).toBe("direct_verified");
    expect(
      deriveFriendRequestOutcome(response("mailbox_submitted", false)).kind,
    ).toBe("mailbox_submitted");
    expect(deriveFriendRequestOutcome(response("deferred", false)).kind).toBe(
      "deferred",
    );
  });

  it("tells a request that reached the friend live as delivered, with nothing queued", () => {
    expect(
      deriveFriendRequestOutcome(response("direct_delivered", false, { outboxPending: false })),
    ).toMatchObject({ kind: "direct_verified", outboxPending: false, issues: [] });
  });

  it("marks unverified direct and degraded results as degraded", () => {
    expect(
      deriveFriendRequestOutcome(response("direct_receipt", false)).issues,
    ).toContain("receipt_unverified");
    expect(
      deriveFriendRequestOutcome(
        response("mailbox_submitted", false, {
          deliveryStateDegraded: true,
          networkRefreshFailed: true,
          localFriendInvitePrepared: false,
        }),
      ),
    ).toMatchObject({
      kind: "degraded",
      issues: [
        "delivery_state_degraded",
        "network_refresh_failed",
        "friend_invite_preparation_failed",
      ],
    });
  });

  it("rejects stale responses after abandon or a newer generation", () => {
    const first = beginFriendRequest(initialFriendRequestSession);
    const abandoned = abandonFriendRequest(first);
    const second = beginFriendRequest(abandoned);
    expect(
      settleFriendRequest(
        second,
        first.generation,
        response("deferred", false),
      ),
    ).toBe(second);
    expect(
      settleFriendRequest(
        second,
        second.generation,
        response("direct_receipt", true),
      ),
    ).toMatchObject({
      generation: second.generation,
      phase: "settled",
      outcome: { kind: "direct_verified" },
    });
  });
});

function response(
  deliveryPath: FriendControlResponse["deliveryPath"],
  receiptVerified: boolean,
  overrides: Partial<FriendControlResponse> = {},
): FriendControlResponse {
  return {
    snapshot: {} as FriendControlResponse["snapshot"],
    requestId: "request",
    deliveryId: "delivery",
    packetId: "packet",
    deliveryPath,
    receiptVerified,
    outboxPending: deliveryPath !== "direct_receipt",
    localFriendInvitePrepared: true,
    deliveryStateDegraded: false,
    networkRefreshFailed: false,
    ...overrides,
  };
}
