import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import {
  distinctiveName,
  impersonatedFriend,
  impersonatedFriendInLists,
  memberNameIndex,
  nameIndex,
  nameSkeleton,
  nameSkeletons,
  sameNameElsewhere,
} from "./nameMatch";

const ADA = "a".repeat(64);
const COPY = "c".repeat(64);
const SAM = "5".repeat(64);

function contact(accountId: string, state: ContactSnapshot["state"], displayName: string): ContactSnapshot {
  return {
    accountId,
    state,
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

function member(accountId: string, displayName: string | null): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName,
    membershipOperationId: "d".repeat(64),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    profileRevision: null,
    photoHash: null,
    automated: false,
  };
}

/** Whether two names share a form, as the indexes match them. */
function same(left: string, right: string): boolean {
  const forms = new Set(nameSkeletons(left));
  return nameSkeletons(right).some((form) => forms.has(form));
}

describe("nameSkeletons", () => {
  it("reads case, spacing, accents and full-width letters the same", () => {
    expect(same("  Ada   PARK ", "ada park")).toBe(true);
    expect(same("\u00c1d\u00e0 P\u00e4rk", "Ada Park")).toBe(true);
    expect(same("\uff21\uff44\uff41 \uff30\uff41\uff52\uff4b", "Ada Park")).toBe(true);
  });

  it("folds the Turkish dotted and dotless i like i", () => {
    expect(same("\u0130SMA\u0130L", "ismail")).toBe(true);
    expect(same("\u0131sma\u0131l", "ismail")).toBe(true);
    expect(same("ISMAIL", "ismail")).toBe(true);
  });

  it("drops invisible, direction and tag characters", () => {
    expect(same("Ada\u200b Pa\u200drk", "Ada Park")).toBe(true);
    expect(same("\u202eAda\u202c Park\u2066", "Ada Park")).toBe(true);
    expect(same("Ada\u{e0041}\u{e007f} Park", "Ada Park")).toBe(true);
    expect(nameSkeletons("\u200b\u200d\u{e0020}")).toEqual([]);
  });

  it("reads look-alike letters and digits as the letter they copy", () => {
    expect(same("Kenji Sat0", "Kenji Sato")).toBe(true);
    expect(same("1ina", "Lina")).toBe(true);
    expect(same("Iina", "Lina")).toBe(true);
    expect(same("AIi", "Ali")).toBe(true);
    // Cyrillic a, e, o, r, s, h and the dotless d, h, palochka; Greek upsilon.
    expect(nameSkeleton("\u0430\u0435\u043e\u0440\u0441\u0445")).toBe("aeopcx");
    expect(same("\u0410da Park", "Ada Park")).toBe(true);
    expect(same("\u0501ana", "Dana")).toBe(true);
    expect(same("\u04bbana", "Hana")).toBe(true);
    expect(same("\u04cfina", "Lina")).toBe(true);
    expect(same("Y\u03c5ki", "Yuki")).toBe(true);
  });

  it("reads small-letter pairs drawn like one small letter as that letter", () => {
    expect(same("Ada Parn", "Ada Pam")).toBe(true);
    expect(same("Edvvard", "Edward")).toBe(true);
    expect(same("clara", "dara")).toBe(true);
    expect(same("Nicla Ross", "Nida Ross")).toBe(true);
  });

  it("never reads a pair with a capital as one letter", () => {
    expect(same("Clara", "Dara")).toBe(false);
    expect(same("RNert", "Mert")).toBe(false);
    expect(same("Vvei", "Wei")).toBe(false);
  });

  it("keeps a dotted i apart from an l, and names that only share letters", () => {
    expect(same("Ali", "All")).toBe(false);
    expect(same("Aiko", "Akio")).toBe(false);
    expect(same("Ada Park", "Ada Parker")).toBe(false);
  });
});

describe("distinctiveName", () => {
  it("marks only names of two words or more", () => {
    expect(distinctiveName("Lina Haddad")).toBe(true);
    expect(distinctiveName("Ali")).toBe(false);
    expect(distinctiveName("  Mehmet  ")).toBe(false);
  });
});

describe("sameNameElsewhere", () => {
  const index = nameIndex([
    { accountId: ADA, name: "Ada Park" },
    { accountId: SAM, name: "Sam Carter" },
  ]);

  it("finds another account whose name reads the same", () => {
    expect(sameNameElsewhere(index, COPY, "ADA  p\u0430rk")).toEqual({ accountId: ADA, name: "Ada Park" });
  });

  it("never matches an account with itself, a different name, or no name", () => {
    expect(sameNameElsewhere(index, ADA, "Ada Park")).toBeNull();
    expect(sameNameElsewhere(index, COPY, "Ada Parker")).toBeNull();
    expect(sameNameElsewhere(index, COPY, null)).toBeNull();
    expect(sameNameElsewhere(index, COPY, "\u200b")).toBeNull();
  });

  it("matches a capital I either way it reads", () => {
    const ian = nameIndex([{ accountId: ADA, name: "Ian Moss" }]);
    expect(sameNameElsewhere(ian, COPY, "lan Moss")).toEqual({ accountId: ADA, name: "Ian Moss" });
    expect(sameNameElsewhere(ian, COPY, "ian moss")).toEqual({ accountId: ADA, name: "Ian Moss" });
  });
});

describe("impersonatedFriend", () => {
  const contacts = [contact(ADA, "accepted", "Ada Park"), contact(SAM, "pending", "Sam Carter")];

  it("names the friend a stranger copies", () => {
    expect(impersonatedFriend(contacts, COPY, "Ada Park")).toEqual({ accountId: ADA, name: "Ada Park" });
    expect(impersonatedFriend(contacts, COPY, "\u0410da P\u0430rk")).toEqual({ accountId: ADA, name: "Ada Park" });
  });

  it("never flags the friend themself", () => {
    expect(impersonatedFriend(contacts, ADA, "Ada Park")).toBeNull();
  });

  it("copies only friends: a pending request's name is nobody's to copy", () => {
    expect(impersonatedFriend(contacts, COPY, "Sam Carter")).toBeNull();
  });

  it("answers the same from its memo, and anew for a new friends list", () => {
    expect(impersonatedFriend(contacts, COPY, "Ada Park")).toBe(impersonatedFriend(contacts, COPY, "Ada Park"));
    const later = [contact(COPY, "accepted", "Ada Park"), ...contacts];
    expect(impersonatedFriend(later, COPY, "Ada Park")).toEqual({ accountId: ADA, name: "Ada Park" });
  });

  it("warns when one accepted friend renames to another accepted friend's name", () => {
    const friends = [contact(ADA, "accepted", "Ada Park"), contact(COPY, "accepted", "Ada Park")];
    expect(impersonatedFriend(friends, COPY, "Ada Park")).toEqual({ accountId: ADA, name: "Ada Park" });
    expect(impersonatedFriend(friends, ADA, "Ada Park")).toEqual({ accountId: COPY, name: "Ada Park" });
  });
});

describe("impersonatedFriendInLists", () => {
  it("marks a stranger in a list only under a friend's name of two words or more", () => {
    const contacts = [contact(ADA, "accepted", "Ada Park"), contact(SAM, "accepted", "Mehmet")];
    expect(impersonatedFriendInLists(contacts, COPY, "Ada Park")).toEqual({ accountId: ADA, name: "Ada Park" });
    expect(impersonatedFriendInLists(contacts, COPY, "Mehmet")).toBeNull();
    // A decision still warns of the single name.
    expect(impersonatedFriend(contacts, COPY, "Mehmet")).toEqual({ accountId: SAM, name: "Mehmet" });
  });
});

describe("memberNameIndex", () => {
  it("indexes the names members signed, once per list", () => {
    const members = [member(ADA, "Ada Park"), member(SAM, null)];
    const index = memberNameIndex(members);
    expect(memberNameIndex(members)).toBe(index);
    expect(sameNameElsewhere(index, COPY, "ada park")).toEqual({ accountId: ADA, name: "Ada Park" });
    expect(index.size).toBe(1);
  });
});
