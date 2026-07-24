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
    });
  });
});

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
    localFriendCodePublished: true,
    deliveryStateDegraded: false,
    networkRefreshFailed: false,
  };
}
