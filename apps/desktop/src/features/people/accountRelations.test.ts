import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ModerationLogRow } from "../../bridge/scopedModerationLogBridge";
import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";
import type { ScopedQueryEntry, ScopedQueryStatus } from "../scopedSpaces/scopedSpaceQueryStore";
import { accountHints, NO_HISTORY, sharedSpacesOf, spaceHistoryOf, type AccountFacts } from "./accountRelations";
import { readerSpaces, spacesKeyOf } from "./accountRelationsStore";

const LOCAL = "1".repeat(64);
const HANA = "2".repeat(64);
const KENJI = "3".repeat(64);
const TOKYO = { spaceId: "a".repeat(64), name: "Tokyo Crew" };
const DEV = { spaceId: "b".repeat(64), name: "Yappers Dev" };
const FILM = { spaceId: "c".repeat(64), name: "Film Club" };

function contact(state: ContactSnapshot["state"], displayName = "Hana Mori"): ContactSnapshot {
  return {
    accountId: HANA,
    state,
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: state !== "blocked",
  };
}

function facts(overrides: Partial<AccountFacts> = {}): AccountFacts {
  return {
    accountId: HANA,
    localAccountId: LOCAL,
    contact: null,
    sharedSpaces: null,
    spaceId: null,
    history: NO_HISTORY,
    link: null,
    impersonates: null,
    sameNameMember: false,
    ...overrides,
  };
}

function row(
  action: ModerationLogRow["action"],
  target: string,
  status: ModerationLogRow["status"] = "effective",
): ModerationLogRow {
  return {
    operationId: "d".repeat(64),
    createdAtMs: 1,
    actorAccountId: KENJI,
    actorDisplayName: null,
    action,
    status,
    reason: null,
    targetAccountId: target,
    channelId: null,
    targetOperationId: null,
    roleId: null,
    untilMs: null,
    joinMax: null,
    joinPerMinutes: null,
    voidable: false,
    arrivedAfterRemoval: false,
  };
}

describe("accountHints", () => {
  it("says nothing about an account nothing is known of", () => {
    expect(accountHints(facts())).toEqual([]);
    expect(accountHints(facts({ sharedSpaces: [] }))).toEqual([]);
  });

  it("names a friend by their own card, first of all", () => {
    expect(accountHints(facts({ contact: contact("accepted"), sharedSpaces: [DEV] }))).toEqual([
      { kind: "friend", name: "Hana Mori" },
      { kind: "sharedSpaces", spaces: [DEV] },
    ]);
    expect(accountHints(facts({ contact: contact("accepted", "  ") }))).toEqual([{ kind: "friend", name: null }]);
  });

  it("takes no friendship from a request or an ignored one, and says a block", () => {
    expect(accountHints(facts({ contact: contact("pending") }))).toEqual([]);
    expect(accountHints(facts({ contact: contact("ignored") }))).toEqual([]);
    expect(accountHints(facts({ contact: contact("blocked") }))).toEqual([{ kind: "blocked" }]);
  });

  it("names the invite link's maker, or says it is the reader's own", () => {
    expect(accountHints(facts({ link: { creatorAccountId: KENJI, creatorName: "Kenji Sato" } }))).toEqual([
      { kind: "inviteLink", own: false, creatorName: "Kenji Sato" },
    ]);
    expect(accountHints(facts({ link: { creatorAccountId: LOCAL, creatorName: null } }))).toEqual([
      { kind: "inviteLink", own: true, creatorName: null },
    ]);
  });

  it("never counts the Space the decision is about as shared", () => {
    expect(accountHints(facts({ spaceId: TOKYO.spaceId, sharedSpaces: [TOKYO] }))).toEqual([]);
    expect(accountHints(facts({ spaceId: TOKYO.spaceId, sharedSpaces: [TOKYO, DEV, FILM] }))).toEqual([
      { kind: "sharedSpaces", spaces: [DEV, FILM] },
    ]);
  });

  it("warns of an earlier ban, and of a removal", () => {
    const now = accountHints(facts({ history: { removed: false, banned: true } }));
    expect(now).toEqual([{ kind: "bannedBefore" }]);
    expect(accountHints(facts({ history: { removed: true, banned: true } }))).toEqual([
      { kind: "bannedBefore" },
      { kind: "removedBefore" },
    ]);
  });

  it("orders a friendship, the link, shared Spaces, then warnings", () => {
    const kinds = accountHints(
      facts({
        contact: contact("accepted"),
        link: { creatorAccountId: KENJI, creatorName: "Kenji Sato" },
        sharedSpaces: [DEV],
        history: { removed: true, banned: false },
      }),
    ).map((hint) => hint.kind);
    expect(kinds).toEqual(["friend", "inviteLink", "sharedSpaces", "removedBefore"]);
  });

  it("warns first of a friend's name on another account, and never of a friend's own", () => {
    const copied = accountHints(facts({ impersonates: "Hana Mori", sameNameMember: true, sharedSpaces: [DEV] }));
    expect(copied).toEqual([
      { kind: "notFriend", friendName: "Hana Mori" },
      { kind: "sharedSpaces", spaces: [DEV] },
    ]);
    expect(accountHints(facts({ contact: contact("accepted"), impersonates: "Hana Mori" }))).toEqual([
      { kind: "notFriend", friendName: "Hana Mori" },
      { kind: "friend", name: "Hana Mori" },
    ]);
  });

  it("warns of a member's name on another account when no friend's is copied", () => {
    expect(accountHints(facts({ sameNameMember: true }))).toEqual([{ kind: "sameNameMember" }]);
    expect(accountHints(facts({ contact: contact("blocked"), sameNameMember: true }))).toEqual([
      { kind: "sameNameMember" },
      { kind: "blocked" },
    ]);
  });

  it("has nothing to say about the reader's own account", () => {
    expect(accountHints(facts({ accountId: LOCAL, sharedSpaces: [DEV] }))).toEqual([]);
  });
});

describe("sharedSpacesOf", () => {
  it("keeps the Space list's order and is unknown until read", () => {
    expect(sharedSpacesOf(null, [TOKYO, DEV])).toBeNull();
    expect(sharedSpacesOf(new Set([DEV.spaceId, TOKYO.spaceId]), [TOKYO, FILM, DEV])).toEqual([TOKYO, DEV]);
  });
});

describe("spaceHistoryOf", () => {
  it("reads only removals and bans of the account that took effect", () => {
    expect(spaceHistoryOf([row("member_kicked", HANA)], HANA)).toEqual({ removed: true, banned: false });
    expect(spaceHistoryOf([row("member_banned", HANA), row("member_unbanned", HANA)], HANA)).toEqual({
      removed: false,
      banned: true,
    });
    expect(spaceHistoryOf([row("member_kicked", KENJI), row("member_banned", HANA, "held")], HANA)).toEqual(NO_HISTORY);
  });
});

describe("readerSpaces", () => {
  const summary = (spaceId: string, isMember = true, archived = false): ScopedSpaceSummary => ({
    spaceId,
    name: spaceId.slice(0, 4),
    ownerAccountId: null,
    isOwner: false,
    isMember,
    permissions: [],
    isAdmin: false,
    channelCount: 1,
    avatar: null,
    archived,
    updateRequired: false,
  });
  const list = (status: ScopedQueryStatus, spaces: ScopedSpaceSummary[]): ScopedQueryEntry => ({
    kind: "spaceList",
    status,
    requestGeneration: 1,
    errorCode: null,
    spaces,
    syncing: [],
  });

  it("knows nothing while the Space list is first read", () => {
    expect(readerSpaces(undefined)).toBeNull();
    expect(readerSpaces(list("loading", []))).toBeNull();
    expect(readerSpaces(list("ready", []))).toEqual([]);
  });

  it("keeps the Spaces the reader is in and has not seen deleted", () => {
    const shown = readerSpaces(
      list("refreshing", [summary(TOKYO.spaceId), summary(DEV.spaceId, false), summary(FILM.spaceId, true, true)]),
    );
    expect(shown?.map((space) => space.spaceId)).toEqual([TOKYO.spaceId]);
  });

  it("keys a membership read by the Spaces it was made against, in any order", () => {
    expect(spacesKeyOf([TOKYO, DEV])).toBe(spacesKeyOf([DEV, TOKYO]));
    expect(spacesKeyOf([TOKYO])).not.toBe(spacesKeyOf([TOKYO, DEV]));
  });
});
