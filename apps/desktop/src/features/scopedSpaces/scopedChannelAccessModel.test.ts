import { replacementKeepsEditorAccess } from "./scopedChannelAccessModel";
import { describe, expect, it } from "vitest";

import type { ScopedChannelAccessGrant } from "../../bridge/scopedChannelAccessBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

import {
  orderedScopedChannelGrants,
  scopedChannelAccessChoice,
  scopedChannelGrantsPrivate,
  scopedCreationGranteeOptions,
  scopedGrantableOptions,
  scopedGranteeKey,
  scopedGranteeName,
} from "./scopedChannelAccessModel";
import { scopedMemberNames } from "./scopedTimelineAdapter";

function member(byte: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId: byte.repeat(64),
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: byte.repeat(32) + "0".repeat(32),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    ...overrides,
  };
}

const OWNER = member("1", { isOwner: true });
const LOCAL = member("2", { isLocal: true });
const ADMIN = member("3", { isAdmin: true });
const ALICE = member("4");
const BOB = member("5");
const MEMBERS = [OWNER, LOCAL, ADMIN, ALICE, BOB];

const WRITERS: ScopedRoleSummary = {
  roleId: "6".repeat(64),
  name: "Writers",
  permissions: [],
  color: null,
  badge: null,
  hoist: false,
  memberCount: 1,
};
const READERS: ScopedRoleSummary = {
  roleId: "7".repeat(64),
  name: "Readers",
  permissions: [],
  color: null,
  badge: null,
  hoist: false,
  memberCount: 0,
};
const ROLES = [WRITERS, READERS];

const TEXT = {
  granteeEveryone: "Everyone",
  granteeDeletedRole: "Deleted role",
  granteeYou: (name: string) => `${name} (you)`,
};

function grant(
  byte: string,
  grantee: ScopedChannelAccessGrant["grantee"],
  mode: ScopedChannelAccessGrant["mode"] = "read_write",
): ScopedChannelAccessGrant {
  return { grantId: byte.repeat(64), grantee, mode };
}

function memberGrantee(subject: ScopedSpaceMember) {
  return {
    kind: "member" as const,
    accountId: subject.accountId,
    membershipOperationId: subject.membershipOperationId,
  };
}

describe("scopedCreationGranteeOptions", () => {
  it("offers every role, then every member but the local account, the owner and the Admins", () => {
    expect(scopedCreationGranteeOptions(MEMBERS, ROLES)).toEqual([
      { kind: "role", roleId: WRITERS.roleId },
      { kind: "role", roleId: READERS.roleId },
      memberGrantee(ALICE),
      memberGrantee(BOB),
    ]);
  });

  it("offers nothing to a Space with no roles and no other member", () => {
    expect(scopedCreationGranteeOptions([OWNER, LOCAL], [])).toEqual([]);
  });
});

describe("scopedChannelAccessChoice", () => {
  const chosen = [memberGrantee(ALICE), { kind: "role" as const, roleId: WRITERS.roleId }];

  it("states an open channel, or a private one with the members and roles picked", () => {
    expect(scopedChannelAccessChoice(false, [])).toEqual({ kind: "open" });
    expect(scopedChannelAccessChoice(true, chosen)).toEqual({
      kind: "private",
      grantees: chosen,
    });
  });

  it("names nobody for an open channel, whatever was picked before it turned open", () => {
    expect(scopedChannelAccessChoice(false, chosen)).toEqual({ kind: "open" });
  });
});

describe("scopedGranteeKey", () => {
  it("names a member by account, whatever its incarnation", () => {
    const stale = { ...memberGrantee(ALICE), membershipOperationId: "9".repeat(64) };
    expect(scopedGranteeKey(stale)).toBe(scopedGranteeKey(memberGrantee(ALICE)));
    expect(scopedGranteeKey({ kind: "everyone" })).toBe("everyone");
    expect(scopedGranteeKey({ kind: "role", roleId: WRITERS.roleId })).not.toBe(
      scopedGranteeKey({ kind: "role", roleId: READERS.roleId }),
    );
  });
});

describe("scopedGrantableOptions", () => {
  it("offers everyone, every role and every member but the owner and Admins while no live grant names them", () => {
    expect(scopedGrantableOptions([], MEMBERS, ROLES)).toEqual([
      { kind: "everyone" },
      { kind: "role", roleId: WRITERS.roleId },
      { kind: "role", roleId: READERS.roleId },
      memberGrantee(LOCAL),
      memberGrantee(ALICE),
      memberGrantee(BOB),
    ]);
  });

  it("leaves out every grantee a live grant already names", () => {
    const grants = [
      grant("a", { kind: "everyone" }, "read_only"),
      grant("b", { kind: "role", roleId: WRITERS.roleId }),
      grant("c", memberGrantee(ALICE)),
    ];
    expect(scopedGrantableOptions(grants, MEMBERS, ROLES)).toEqual([
      { kind: "role", roleId: READERS.roleId },
      memberGrantee(LOCAL),
      memberGrantee(BOB),
    ]);
  });

  it("offers again a member whose only grant names an ended membership", () => {
    const stale = { ...memberGrantee(ALICE), membershipOperationId: "9".repeat(64) };
    const options = scopedGrantableOptions([grant("c", stale)], MEMBERS, ROLES);
    expect(options).toContainEqual(memberGrantee(ALICE));
  });
});

describe("orderedScopedChannelGrants", () => {
  it("lists everyone first, then roles, then members, each kind in the backend's order", () => {
    const alice = grant("a", memberGrantee(ALICE));
    const writers = grant("b", { kind: "role", roleId: WRITERS.roleId });
    const everyone = grant("c", { kind: "everyone" }, "read_only");
    const readers = grant("d", { kind: "role", roleId: READERS.roleId }, "read_only");
    const bob = grant("e", memberGrantee(BOB));
    expect(orderedScopedChannelGrants([alice, writers, everyone, readers, bob])).toEqual([
      everyone,
      writers,
      readers,
      alice,
      bob,
    ]);
  });
});

describe("scopedChannelGrantsPrivate", () => {
  it("is private exactly while no grant to everyone stands", () => {
    expect(scopedChannelGrantsPrivate([grant("a", memberGrantee(LOCAL))])).toBe(true);
    expect(scopedChannelGrantsPrivate([grant("b", { kind: "everyone" }, "read_only")])).toBe(false);
  });
});

describe("scopedGranteeName", () => {
  const naming = (localName: string | null, members: readonly ScopedSpaceMember[] = MEMBERS) => ({
    localAccountId: LOCAL.accountId,
    localName,
    youLabel: "You",
    contacts: [],
    memberNames: scopedMemberNames(members),
  });

  it("names everyone, a role, a deleted role, a member and the local account", () => {
    const plain = naming(null);
    expect(scopedGranteeName({ kind: "everyone" }, MEMBERS, ROLES, TEXT, plain)).toBe("Everyone");
    const role = (roleId: string) => scopedGranteeName({ kind: "role", roleId }, MEMBERS, ROLES, TEXT, plain);
    expect(role(WRITERS.roleId)).toBe("Writers");
    expect(role("8".repeat(64))).toBe("Deleted role");
    expect(scopedGranteeName(memberGrantee(ALICE), MEMBERS, ROLES, TEXT, plain)).toBe("4".repeat(12));
    expect(scopedGranteeName(memberGrantee(LOCAL), MEMBERS, ROLES, TEXT, plain)).toBe(
      `${"2".repeat(12)} (you)`,
    );
  });

  it("names a member by their own Space name, and the reader by their profile name (S47)", () => {
    const named = MEMBERS.map((entry) =>
      entry.accountId === ALICE.accountId ? { ...entry, displayName: "Alice" } : entry,
    );
    expect(scopedGranteeName(memberGrantee(ALICE), named, ROLES, TEXT, naming(null, named))).toBe("Alice");
    expect(scopedGranteeName(memberGrantee(LOCAL), named, ROLES, TEXT, naming("Deniz", named))).toBe(
      "Deniz (you)",
    );
  });
});

it("requires an independent grant when replacing a non-admin editor's only access", () => {
  const local = { accountId: "me", membershipOperationId: "joined", roleIds: ["manager"], isLocal: true,
    isOwner: false, isAdmin: false } as ScopedSpaceMember;
  const everyone = { grantId: "everyone", grantee: { kind: "everyone" }, mode: "read_write" } as const;
  expect(replacementKeepsEditorAccess([everyone], "everyone", local)).toBe(false);
  const other = { grantId: "role", grantee: { kind: "role", roleId: "manager" }, mode: "read_only" } as const;
  expect(replacementKeepsEditorAccess([everyone, other], "everyone", local)).toBe(true);
  expect(replacementKeepsEditorAccess([other], "role", local)).toBe(false);
  expect(replacementKeepsEditorAccess([everyone], "everyone", { ...local, isAdmin: true })).toBe(true);
});
