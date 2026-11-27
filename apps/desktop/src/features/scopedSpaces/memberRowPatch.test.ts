import { describe, expect, it } from "vitest";

import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

import { patchMemberRows } from "./memberRowPatch";

function member(byte: string, changes: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId: byte.repeat(64),
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...changes,
  };
}

describe("patchMemberRows", () => {
  it("puts each fresh row in place of its loaded row, in the list's order", () => {
    const members = [member("1"), member("2"), member("3")];
    const patched = patchMemberRows(members, [
      member("3", { displayName: "Cem", profileRevision: 4 }),
      member("1", { hasAvatar: true, photoHash: null, profileRevision: 2 }),
    ]);
    expect(patched).toEqual([
      member("1", { hasAvatar: true, photoHash: null, profileRevision: 2 }),
      member("2"),
      member("3", { displayName: "Cem", profileRevision: 4 }),
    ]);
    expect(patched[1]).toBe(members[1]);
  });

  it("leaves out a row of an account the list has not loaded", () => {
    const members = [member("1")];
    expect(patchMemberRows(members, [member("9", { displayName: "Ada" })])).toBe(members);
  });

  it("returns the same list when no row changed", () => {
    const members = [member("1", { roleIds: ["f".repeat(64)] })];
    expect(patchMemberRows(members, [member("1", { roleIds: ["f".repeat(64)] })])).toBe(members);
  });
});
