import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import {
  impersonatedFriend,
  memberNameIndex,
  nameIndex,
  nameSkeleton,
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
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1 },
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
  };
}

describe("nameSkeleton", () => {
  it("reads case, spacing and accents the same", () => {
    expect(nameSkeleton("  Ada   PARK ")).toBe(nameSkeleton("ada park"));
    expect(nameSkeleton("Ádà Pärk")).toBe(nameSkeleton("Ada Park"));
    expect(nameSkeleton("Ａｄａ Ｐａｒｋ")).toBe(nameSkeleton("Ada Park"));
  });

  it("folds the Turkish dotted and dotless i like i", () => {
    const ismail = nameSkeleton("ismail");
    expect(nameSkeleton("İSMAİL")).toBe(ismail);
    expect(nameSkeleton("ISMAIL")).toBe(ismail);
    expect(nameSkeleton("ısmaıl")).toBe(ismail);
  });

  it("drops invisible and direction marks", () => {
    expect(nameSkeleton("Ada​ Pa‍rk")).toBe(nameSkeleton("Ada Park"));
    expect(nameSkeleton("‮Ada‬ Park⁦")).toBe(nameSkeleton("Ada Park"));
    expect(nameSkeleton("​‍")).toBe("");
  });

  it("reads the usual look-alike letters and digits as the letter they copy", () => {
    expect(nameSkeleton("Kenji Sat0")).toBe(nameSkeleton("Kenji Sato"));
    expect(nameSkeleton("AIiko")).toBe(nameSkeleton("Aliko"));
    expect(nameSkeleton("1ina")).toBe(nameSkeleton("Lina"));
    // Cyrillic а, е, о, р, с, х.
    expect(nameSkeleton("аеорсх")).toBe("aeopcx");
    expect(nameSkeleton("Аda Park")).toBe(nameSkeleton("Ada Park"));
  });

  it("keeps names that only share letters apart", () => {
    expect(nameSkeleton("Aiko")).not.toBe(nameSkeleton("Akio"));
    expect(nameSkeleton("Ada Park")).not.toBe(nameSkeleton("Ada Parker"));
  });
});

describe("sameNameElsewhere", () => {
  const index = nameIndex([
    { accountId: ADA, name: "Ada Park" },
    { accountId: SAM, name: "Sam Carter" },
  ]);

  it("finds another account whose name reads the same", () => {
    expect(sameNameElsewhere(index, COPY, "ADA  pаrk")).toEqual({ accountId: ADA, name: "Ada Park" });
  });

  it("never matches an account with itself, a different name, or no name", () => {
    expect(sameNameElsewhere(index, ADA, "Ada Park")).toBeNull();
    expect(sameNameElsewhere(index, COPY, "Ada Parker")).toBeNull();
    expect(sameNameElsewhere(index, COPY, null)).toBeNull();
    expect(sameNameElsewhere(index, COPY, "​")).toBeNull();
  });
});

describe("impersonatedFriend", () => {
  const contacts = [
    contact(ADA, "accepted", "Ada Park"),
    contact(SAM, "pending", "Sam Carter"),
  ];

  it("names the friend a stranger copies", () => {
    expect(impersonatedFriend(contacts, COPY, "Ada Park")).toEqual({ accountId: ADA, name: "Ada Park" });
    expect(impersonatedFriend(contacts, COPY, "Аda Pаrk")).toEqual({ accountId: ADA, name: "Ada Park" });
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
    expect(impersonatedFriend(later, COPY, "Ada Park")).toBeNull();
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
