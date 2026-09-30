import { beforeEach, describe, expect, it, vi } from "vitest";

import { uiSound } from "../../app/sounds/uiSounds";
import type { FriendControlResponse } from "../../bridge/backend";
import { createPeopleSessionStore } from "./peopleSessionStore";

vi.mock("../../app/sounds/uiSounds", () => ({ uiSound: vi.fn() }));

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

  it("releases a claimed block generation when its modal invalidates", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const claim = store
      .getState()
      .claimRelationship("account-a", "contact-a", "block", "accepted");

    expect(claim.isPending()).toBe(true);
    expect(claim.abandon()).toBe(true);
    expect(store.getState().relationship).toMatchObject({
      generation: claim.generation,
      phase: "idle",
      accountId: null,
      contactAccountId: null,
    });
  });

  it("never lets stale claimed work release a newer relationship", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const stale = store
      .getState()
      .claimRelationship("account-a", "contact-a", "block", "accepted");
    const current = store
      .getState()
      .claimRelationship("account-a", "contact-b", "block", "accepted");

    expect(stale.abandon()).toBe(false);
    expect(stale.complete()).toBe(false);
    expect(store.getState().relationship).toMatchObject({
      generation: current.generation,
      phase: "pending",
      contactAccountId: "contact-b",
    });
  });

  it("keeps claim generations monotonic across account unmount and reactivation", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const stale = store
      .getState()
      .claimRelationship("account-a", "contact-a", "block", "accepted");
    store.getState().deactivate("account-a");
    store.getState().activate("account-a");
    const current = store
      .getState()
      .claimRelationship("account-a", "contact-a", "block", "accepted");

    expect(current.generation).toBeGreaterThan(stale.generation);
    expect(stale.complete()).toBe(false);
    expect(store.getState().relationship).toMatchObject({
      generation: current.generation,
      phase: "pending",
    });
  });

  it("completes a claimed relationship only after caller accepted canonical state", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const claim = store
      .getState()
      .claimRelationship("account-a", "contact-a", "block", "accepted");

    expect(claim.complete()).toBe(true);
    expect(store.getState().relationship).toMatchObject({
      generation: claim.generation,
      phase: "idle",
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

describe("the interface sounds of friend requests", () => {
  const heard = () => vi.mocked(uiSound).mock.calls.map((call) => call[0]);

  beforeEach(() => {
    vi.mocked(uiSound).mockClear();
  });

  it("hears a request sent when it settles, whichever way it went out", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    for (const path of ["direct_receipt", "deferred"] as const) {
      const generation = store.getState().begin("account-a");
      expect(store.getState().settle("account-a", generation, response(path))).toBe(true);
    }
    expect(heard()).toEqual(["friendRequestSent", "friendRequestSent"]);
  });

  it("is silent for a request that failed, was abandoned or settles late for a stale generation", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const failed = store.getState().begin("account-a");
    store.getState().fail("account-a", failed, "friend_request_failed");
    const abandoned = store.getState().begin("account-a");
    store.getState().abandon("account-a", abandoned);
    const stale = store.getState().begin("account-a");
    store.getState().begin("account-a");
    expect(store.getState().settle("account-a", stale, response("deferred"))).toBe(false);
    expect(heard()).toEqual([]);
  });

  it("hears a request accepted when the backend has taken the decision, not an ignored one", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const accepting = store.getState().beginRelationship("account-a", "contact-a", "accept", "pending");
    expect(store.getState().settleRelationship("account-a", "contact-a", accepting)).toBe(true);
    expect(heard()).toEqual(["friendRequestAccepted"]);

    const ignoring = store.getState().beginRelationship("account-a", "contact-b", "ignore", "pending");
    store.getState().settleRelationship("account-a", "contact-b", ignoring);
    const blocking = store.getState().beginRelationship("account-a", "contact-c", "block", "accepted");
    store.getState().settleRelationship("account-a", "contact-c", blocking);
    expect(heard()).toEqual(["friendRequestAccepted"]);
  });

  it("is silent for an accept that failed or that a newer decision replaced", () => {
    const store = createPeopleSessionStore();
    store.getState().activate("account-a");
    const failing = store.getState().beginRelationship("account-a", "contact-a", "accept", "pending");
    store.getState().failRelationship("account-a", "contact-a", failing, "friend_decision_failed");
    const replaced = store.getState().beginRelationship("account-a", "contact-a", "accept", "pending");
    store.getState().beginRelationship("account-a", "contact-a", "ignore", "pending");
    expect(store.getState().settleRelationship("account-a", "contact-a", replaced)).toBe(false);
    expect(heard()).toEqual([]);
  });
});
