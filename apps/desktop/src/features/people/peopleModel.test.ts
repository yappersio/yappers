import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { buildPeopleLibrary, countIncomingFriendRequests } from "./peopleModel";

const contacts: ContactSnapshot[] = [
  contact("accepted-a", "accepted", "Ada", "Distributed systems", "Ready"),
  contact("accepted-b", "accepted", "Ada", null, null),
  contact("pending", "pending", "Mert", "Private about", "Private status"),
  contact("ignored", "ignored", "Ipek", null, null),
  contact("blocked", "blocked", null, null, null),
];

describe("People library model", () => {
  it("groups canonical relationship states without inventing direction", () => {
    const result = buildPeopleLibrary(contacts, "");
    expect(result.accepted.map((item) => item.accountId)).toEqual([
      "accepted-a",
      "accepted-b",
    ]);
    expect(result.pending.map((item) => item.accountId)).toEqual(["pending"]);
    expect(result.ignored.map((item) => item.accountId)).toEqual(["ignored"]);
    expect(result.blocked.map((item) => item.accountId)).toEqual(["blocked"]);
    expect(result.duplicateNameAccountIds).toEqual(
      new Set(["accepted-a", "accepted-b"]),
    );
  });

  it("searches only loaded safe metadata and excludes restricted contacts", () => {
    expect(
      buildPeopleLibrary(contacts, "distributed").accepted.map(
        (item) => item.accountId,
      ),
    ).toEqual(["accepted-a"]);
    expect(buildPeopleLibrary(contacts, "private").pending).toEqual([]);
    expect(buildPeopleLibrary(contacts, "ipek").ignored).toEqual([]);
    expect(buildPeopleLibrary(contacts, "blocked").blocked).toEqual([]);
  });
});

function contact(
  accountId: string,
  state: ContactSnapshot["state"],
  displayName: string | null,
  about: string | null,
  status: string | null,
): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: state === "pending" ? "opaque-request" : null,
    canAccept: state === "pending",
    canIgnore: state === "pending",
    canBlock: state !== "blocked",
    profile:
      displayName === null
        ? null
        : {
            displayName,
            about,
            status,
            hasAvatar: true, photoHash: null, banner: null, automated: false,
            revision: 1,
          },
  };
}

describe("incoming friend request attention", () => {
  const incoming = contact("incoming", "pending", "Incoming", null, null);
  const outgoing = { ...contact("outgoing", "pending", "Outgoing", null, null), canAccept: false, canIgnore: false };

  it("counts only answerable incoming requests, while keeping both directions in the Pending collection", () => {
    const mixed = [...contacts.filter((item) => item.state !== "pending"), incoming, outgoing];
    expect(countIncomingFriendRequests(mixed)).toBe(1);
    expect(buildPeopleLibrary(mixed, "").pending.map((item) => item.accountId)).toEqual(["incoming", "outgoing"]);
    // Search does not mutate the underlying request attention count.
    expect(buildPeopleLibrary(mixed, "Outgoing").pending.map((item) => item.accountId)).toEqual(["outgoing"]);
    expect(countIncomingFriendRequests(mixed)).toBe(1);
  });

  it("clears attention when the incoming request is answered or loses permission", () => {
    expect(countIncomingFriendRequests([])).toBe(0);
    expect(countIncomingFriendRequests([outgoing])).toBe(0);
    for (const state of ["accepted", "ignored", "blocked"] as const) {
      expect(countIncomingFriendRequests([{ ...incoming, state }])).toBe(0);
    }
    expect(countIncomingFriendRequests([{ ...incoming, canAccept: false }])).toBe(0);
    expect(countIncomingFriendRequests([incoming, { ...incoming, accountId: "second-incoming" }])).toBe(2);
  });
});

it("keeps restored list-only contacts visible without accepted or incoming-request status", () => {
  const waiting = contact("restoring", "restoring", null, null, null);
  const groups = buildPeopleLibrary([waiting], "restoring");
  expect(groups.pending).toEqual([waiting]);
  expect(groups.accepted).toEqual([]);
  expect(countIncomingFriendRequests([waiting])).toBe(0);
});
