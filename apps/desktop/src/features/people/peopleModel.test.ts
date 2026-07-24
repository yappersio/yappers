import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { buildPeopleLibrary } from "./peopleModel";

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
            hasAvatar: true,
            revision: 1,
          },
  };
}
