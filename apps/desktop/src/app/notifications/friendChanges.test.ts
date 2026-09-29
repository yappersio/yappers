import { describe, expect, it } from "vitest";

import { friendChanges } from "./friendChanges";
import { ALICE, BOB, ME, contact } from "./notificationFixtures";

const incomingRequest = (accountId = ALICE) =>
  contact({ accountId, state: "pending", canAccept: true, requestId: "request-1" });
const outgoingRequest = (accountId = ALICE) =>
  contact({ accountId, state: "pending", canAccept: false, requestId: "request-2" });
const friend = (accountId = ALICE) => contact({ accountId, state: "accepted" });

describe("a friend request that arrived", () => {
  it("is a contact now pending and acceptable that was not in the list", () => {
    const result = friendChanges([], [incomingRequest()]);
    expect(result.requests.map((entry) => entry.accountId)).toEqual([ALICE]);
    expect(result.accepted).toEqual([]);
  });

  it("is also one that was another kind of contact before", () => {
    for (const before of [friend(), contact({ state: "ignored" }), contact({ state: "blocked" }), outgoingRequest()]) {
      expect(friendChanges([before], [incomingRequest()]).requests).toHaveLength(1);
    }
  });

  it("is told once: the same list again is nothing new", () => {
    expect(friendChanges([incomingRequest()], [incomingRequest()])).toEqual({ requests: [], accepted: [] });
  });

  it("is not an outgoing request", () => {
    expect(friendChanges([], [outgoingRequest()])).toEqual({ requests: [], accepted: [] });
  });

  it("names every new request", () => {
    const result = friendChanges([friend(ME)], [friend(ME), incomingRequest(ALICE), incomingRequest(BOB)]);
    expect(result.requests.map((entry) => entry.accountId)).toEqual([ALICE, BOB]);
  });
});

describe("a request of the reader's that was accepted", () => {
  it("is a contact now accepted that was an outgoing request", () => {
    const result = friendChanges([outgoingRequest()], [friend()]);
    expect(result.accepted.map((entry) => entry.accountId)).toEqual([ALICE]);
    expect(result.requests).toEqual([]);
  });

  it("is not a request the reader accepted itself, here or on another device", () => {
    expect(friendChanges([incomingRequest()], [friend()])).toEqual({ requests: [], accepted: [] });
  });

  it("is not a friend that just appears: nothing says it was requested", () => {
    expect(friendChanges([], [friend()])).toEqual({ requests: [], accepted: [] });
    expect(friendChanges([friend(BOB)], [friend(BOB), friend(ALICE)])).toEqual({ requests: [], accepted: [] });
  });

  it("is not a friend that was already one", () => {
    expect(friendChanges([friend()], [friend()])).toEqual({ requests: [], accepted: [] });
  });
});
