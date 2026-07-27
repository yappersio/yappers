import { describe, expect, it } from "vitest";

import type { FriendControlResponse } from "../../bridge/backend";
import { createPeopleSessionStore } from "./peopleSessionStore";

describe("People feature session", () => {
  it("scopes outcomes to account and request generation", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const first = store.getState().begin("account-a");
    expect(store.getState().abandon("account-a", first)).toBe(true);
    const second = store.getState().begin("account-a");
    expect(
      store.getState().settle("account-a", first, response("deferred")),
    ).toBe(false);
    expect(
      store
        .getState()
        .settle("account-a", second, response("direct_receipt")),
    ).toBe(true);
    expect(store.getState().request).toMatchObject({
      generation: second,
      phase: "settled",
      outcome: { kind: "direct_verified" },
    });
  });

  it("clears the feature session on account deactivation", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    store.getState().begin("account-a");
    store.getState().deactivate("account-a");
    expect(store.getState()).toMatchObject({
      accountId: null,
      request: { generation: 0, phase: "idle" },
      relationship: { generation: 0, phase: "idle" },
    });
  });

  it("keys relationship mutations by account, contact, and generation", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const first = store
      .getState()
      .beginRelationship("account-a", "contact-a", "accept", "pending");
    const second = store
      .getState()
      .beginRelationship("account-a", "contact-b", "block", "accepted");

    expect(
      store
        .getState()
        .settleRelationship("account-a", "contact-a", first),
    ).toBe(false);
    expect(
      store
        .getState()
        .settleRelationship("account-a", "contact-b", second),
    ).toBe(true);
    expect(store.getState().relationship).toMatchObject({
      generation: second,
      phase: "awaiting_canonical",
      contactAccountId: "contact-b",
      action: "block",
    });
  });

  it("keeps rows canonical until a snapshot changes the relationship", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const generation = store
      .getState()
      .beginRelationship("account-a", "contact-a", "accept", "pending");
    store
      .getState()
      .settleRelationship("account-a", "contact-a", generation);
    store
      .getState()
      .reconcileRelationship("account-a", [
        contact("contact-a", "pending"),
      ]);
    expect(store.getState().relationship.phase).toBe("awaiting_canonical");

    store
      .getState()
      .reconcileRelationship("account-a", [
        contact("contact-a", "accepted"),
      ]);
    expect(store.getState().relationship).toMatchObject({
      generation,
      phase: "idle",
      contactAccountId: null,
    });
  });

  it("preserves the exact backend error code", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const generation = store
      .getState()
      .beginRelationship("account-a", "contact-a", "ignore", "pending");
    expect(
      store.getState().failRelationship(
        "account-a",
        "contact-a",
        generation,
        "friend_decision_failed",
      ),
    ).toBe(true);
    expect(store.getState().relationship).toMatchObject({
      phase: "error",
      errorCode: "friend_decision_failed",
    });
  });
});

function contact(
  accountId: string,
  state: "pending" | "accepted",
) {
  return {
    accountId,
    state,
    requestId: state === "pending" ? "request" : null,
    profile: null,
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: true,
  };
}

function response(
  deliveryPath: FriendControlResponse["deliveryPath"],
): FriendControlResponse {
  return {
    snapshot: {} as FriendControlResponse["snapshot"],
    requestId: "request",
    deliveryId: "delivery",
    packetId: "packet",
    deliveryPath,
    receiptVerified: deliveryPath === "direct_receipt",
    outboxPending: deliveryPath !== "direct_receipt",
    localFriendInvitePrepared: true,
    deliveryStateDegraded: false,
    networkRefreshFailed: false,
  };
}
