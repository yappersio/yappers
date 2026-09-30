import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import { shortId } from "../../shared/format/shortId";

import {
  addPerson,
  candidateByLabel,
  friendCount,
  inviteCandidates,
  inviteEligibility,
  personNameOf,
  pickerAvailability,
  removePerson,
  searchCandidates,
} from "./inviteCandidates";

const AIKO = "a".repeat(64);
const KENJI = "b".repeat(64);
const ELIF = "c".repeat(64);
const PENDING = "d".repeat(64);
const BLOCKED = "e".repeat(64);
const IGNORED = "f".repeat(64);
const NOBODY = "9".repeat(64);

function contact(
  accountId: string,
  displayName: string | null,
  state: ContactSnapshot["state"] = "accepted",
): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: null,
    profile:
      displayName === null
        ? null
        : { displayName, about: null, status: null, hasAvatar: false, revision: 1 },
    canAccept: false,
    canIgnore: false,
    canBlock: state !== "blocked",
  };
}

const CONTACTS = [
  contact(AIKO, "Aiko Tanaka"),
  contact(KENJI, "Kenji Sato"),
  contact(ELIF, "Elif Y\u0131ld\u0131z"),
  contact(PENDING, "Sam Carter", "pending"),
  contact(BLOCKED, "Spam Account", "blocked"),
  contact(IGNORED, "Noah", "ignored"),
];

describe("inviteCandidates: who the picker offers", () => {
  it("offers the accepted friends, in the account's order", () => {
    expect(inviteCandidates(CONTACTS, new Set()).map((person) => person.name)).toEqual([
      "Aiko Tanaka",
      "Kenji Sato",
      "Elif Y\u0131ld\u0131z",
    ]);
  });

  it("leaves out pending, ignored and blocked people", () => {
    const accountIds = inviteCandidates(CONTACTS, new Set()).map((person) => person.accountId);
    for (const left of [PENDING, BLOCKED, IGNORED]) expect(accountIds).not.toContain(left);
  });

  it("leaves out the people already in the Space", () => {
    const offered = inviteCandidates(CONTACTS, new Set([AIKO, ELIF])).map((person) => person.accountId);
    expect(offered).toEqual([KENJI]);
  });

  it("names a nameless friend by the short account id", () => {
    const [only] = inviteCandidates([contact(AIKO, null)], new Set());
    expect(only).toEqual({ accountId: AIKO, name: shortId(AIKO), label: shortId(AIKO) });
  });

  it("tells two friends of one name apart, and keeps the label when one of them joins", () => {
    const twins = [contact(AIKO, "Deniz"), contact(KENJI, "Deniz"), contact(ELIF, "Elif")];
    expect(inviteCandidates(twins, new Set()).map((person) => person.label)).toEqual([
      `Deniz (${shortId(AIKO)})`,
      `Deniz (${shortId(KENJI)})`,
      "Elif",
    ]);
    // The other twin joined the Space: this one keeps the label it had.
    expect(inviteCandidates(twins, new Set([AIKO])).map((person) => person.label)).toEqual([
      `Deniz (${shortId(KENJI)})`,
      "Elif",
    ]);
  });

  it("counts friends apart from candidates, so 'no friends' differs from 'everyone is in'", () => {
    expect(friendCount(CONTACTS)).toBe(3);
    expect(friendCount([contact(PENDING, "Sam", "pending")])).toBe(0);
  });
});

describe("pickerAvailability", () => {
  it("waits for the member list, then tells no friends from everyone in", () => {
    expect(pickerAvailability("loading", 5, 5)).toBe("loading");
    expect(pickerAvailability("failed", 5, 5)).toBe("failed");
    expect(pickerAvailability("ready", 0, 0)).toBe("no_friends");
    expect(pickerAvailability("ready", 4, 0)).toBe("everyone_in");
    expect(pickerAvailability("ready", 4, 2)).toBe("ready");
  });
});

describe("searchCandidates", () => {
  const candidates = inviteCandidates(CONTACTS, new Set());

  it("keeps every candidate for an empty search", () => {
    expect(searchCandidates(candidates, [], "  ").map((found) => found.candidate.name)).toHaveLength(3);
    expect(searchCandidates(candidates, [], "")[0]?.match).toBeNull();
  });

  it("matches ignoring case, and marks the run it matched", () => {
    const found = searchCandidates(candidates, [], "TAN");
    expect(found.map((entry) => entry.candidate.name)).toEqual(["Aiko Tanaka"]);
    expect(found[0]?.match).toEqual([5, 8]);
  });

  it("matches a Turkish name without its marks", () => {
    expect(searchCandidates(candidates, [], "yildiz").map((entry) => entry.candidate.accountId)).toEqual([ELIF]);
  });

  it("does not offer a friend already picked", () => {
    const chosen = [{ accountId: AIKO, name: "Aiko Tanaka" }];
    expect(searchCandidates(candidates, chosen, "").map((entry) => entry.candidate.accountId)).toEqual([
      KENJI,
      ELIF,
    ]);
    expect(searchCandidates(candidates, chosen, "aiko")).toEqual([]);
  });
});

describe("candidateByLabel", () => {
  const candidates = inviteCandidates(CONTACTS, new Set());

  it("finds the friend a label names, once trimmed", () => {
    expect(candidateByLabel(candidates, "  Kenji Sato ")?.accountId).toBe(KENJI);
  });

  it("finds nobody for a partial or unknown label, or for a friend already in the Space", () => {
    expect(candidateByLabel(candidates, "Kenji")).toBeNull();
    expect(candidateByLabel(candidates, "")).toBeNull();
    expect(candidateByLabel(inviteCandidates(CONTACTS, new Set([KENJI])), "Kenji Sato")).toBeNull();
  });
});

describe("chips", () => {
  const aiko = { accountId: AIKO, name: "Aiko Tanaka" };
  const kenji = { accountId: KENJI, name: "Kenji Sato" };

  it("adds a person last and never twice", () => {
    expect(addPerson([aiko], kenji)).toEqual([aiko, kenji]);
    expect(addPerson([aiko, kenji], aiko)).toEqual([aiko, kenji]);
  });

  it("removes one person and keeps the rest in order", () => {
    expect(removePerson([aiko, kenji], AIKO)).toEqual([kenji]);
    expect(removePerson([aiko], NOBODY)).toEqual([aiko]);
  });
});

describe("inviteEligibility: asked again when Invite is pressed", () => {
  const members = new Set([KENJI]);

  it("lets an accepted friend who is not in the Space through", () => {
    expect(inviteEligibility(AIKO, CONTACTS, members)).toBe("ok");
  });

  it("stops a friend who joined in the meantime", () => {
    expect(inviteEligibility(KENJI, CONTACTS, members)).toBe("member");
  });

  it("stops a person the account has blocked since", () => {
    expect(inviteEligibility(BLOCKED, CONTACTS, members)).toBe("blocked");
    const nowBlocked = CONTACTS.map((entry) =>
      entry.accountId === AIKO ? { ...entry, state: "blocked" as const } : entry,
    );
    expect(inviteEligibility(AIKO, nowBlocked, members)).toBe("blocked");
  });

  it("stops anyone who is not a friend: a request, an ignored contact, a stranger", () => {
    expect(inviteEligibility(PENDING, CONTACTS, members)).toBe("not_friend");
    expect(inviteEligibility(IGNORED, CONTACTS, members)).toBe("not_friend");
    expect(inviteEligibility(NOBODY, CONTACTS, members)).toBe("not_friend");
  });

  it("does not claim a membership it cannot see: without a member list the backend decides", () => {
    expect(inviteEligibility(KENJI, CONTACTS, null)).toBe("ok");
  });
});

describe("personNameOf", () => {
  it("names a contact by display name, else the short id, and a stranger by the short id", () => {
    expect(personNameOf(CONTACTS, AIKO)).toBe("Aiko Tanaka");
    expect(personNameOf([contact(AIKO, null)], AIKO)).toBe(shortId(AIKO));
    expect(personNameOf(CONTACTS, NOBODY)).toBe(shortId(NOBODY));
  });
});
