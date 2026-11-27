import { describe, expect, it } from "vitest";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";

import {
  canAppointScopedAdmin,
  canManageScopedMemberRoles,
  canModerateScopedMember,
  canOfferScopedOwnership,
  holdsScopedPermissions,
  SCOPED_PERMISSION_DISPLAY_ORDER,
  SCOPED_PERMISSION_GROUPS,
  scopedMemberMenuActions,
  scopedMemberRoles,
  scopedPermissionEditable,
  scopedRolePermissionSummary,
  scopedRoleToggleEnabled,
  validateScopedRoleName,
  type ScopedLocalStanding,
} from "./scopedRoleModel";

const MODERATORS: ScopedRoleSummary = {
  roleId: "1".repeat(64),
  name: "Moderators",
  permissions: ["ban", "kick", "unban"],
  color: null,
  badge: null,
  hoist: false,
  memberCount: 1,
};
const KEEPERS: ScopedRoleSummary = {
  roleId: "2".repeat(64),
  name: "Keepers",
  permissions: ["manage_channels"],
  color: null,
  badge: null,
  hoist: false,
  memberCount: 0,
};

function member(overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId: "d".repeat(64),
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
    ...overrides,
  };
}

const OWNER: ScopedLocalStanding = { isOwner: true, permissions: SCOPED_PERMISSIONS };
const ROLE_MANAGER: ScopedLocalStanding = {
  isOwner: false,
  permissions: ["ban", "kick", "manage_roles", "send_message", "unban", "view_channel"],
};
const MEMBER: ScopedLocalStanding = { isOwner: false, permissions: ["send_message", "view_channel"] };
const FULL_MODERATION = { canKick: true, canBan: true, canPurge: false };

describe("SCOPED_PERMISSION_GROUPS", () => {
  it("holds each of the twenty-seven permissions exactly once, in four groups", () => {
    expect(SCOPED_PERMISSION_GROUPS.map((group) => group.id)).toEqual([
      "general",
      "voice",
      "moderation",
      "management",
    ]);
    expect(SCOPED_PERMISSION_DISPLAY_ORDER).toHaveLength(27);
    expect([...SCOPED_PERMISSION_DISPLAY_ORDER].sort()).toEqual([...SCOPED_PERMISSIONS]);
  });
});

describe("scopedRolePermissionSummary", () => {
  it("names the first two permissions in display order and counts the rest", () => {
    expect(scopedRolePermissionSummary(["unban", "ban", "kick"])).toEqual({
      named: ["kick", "ban"],
      more: 1,
    });
    expect(scopedRolePermissionSummary(["view_channel"])).toEqual({
      named: ["view_channel"],
      more: 0,
    });
    expect(scopedRolePermissionSummary([])).toEqual({ named: [], more: 0 });
  });
});

describe("validateScopedRoleName", () => {
  it("trims, then admits a name bounded like a channel name", () => {
    expect(validateScopedRoleName("  Moderators ")).toEqual({ ok: true, name: "Moderators" });
    expect(validateScopedRoleName("   ")).toEqual({ ok: false, reason: "empty" });
    expect(validateScopedRoleName("r".repeat(101))).toEqual({ ok: false, reason: "invalid" });
    expect(validateScopedRoleName("Mods\u0000")).toEqual({ ok: false, reason: "invalid" });
  });
});

describe("granting permissions", () => {
  it("needs every permission granted to be held", () => {
    const held: readonly ScopedPermission[] = ["kick", "manage_roles"];
    expect(holdsScopedPermissions(held, ["kick"])).toBe(true);
    expect(holdsScopedPermissions(held, [])).toBe(true);
    expect(holdsScopedPermissions(held, ["kick", "ban"])).toBe(false);
  });

  it("lets a permission be put into a role only when held, and always be taken out", () => {
    const held: readonly ScopedPermission[] = ["kick", "manage_roles"];
    expect(scopedPermissionEditable("kick", held, [])).toBe(true);
    expect(scopedPermissionEditable("ban", held, [])).toBe(false);
    expect(scopedPermissionEditable("ban", held, ["ban"])).toBe(true);
  });

  it("lets a role be given only when its every permission is held, and always be taken off", () => {
    const held = ROLE_MANAGER.permissions;
    expect(scopedRoleToggleEnabled(MODERATORS, false, held)).toBe(true);
    expect(scopedRoleToggleEnabled(KEEPERS, false, held)).toBe(false);
    expect(scopedRoleToggleEnabled(KEEPERS, true, held)).toBe(true);
  });
});

describe("member row controls", () => {
  it("allows role managers to manage themselves and reserves privileged roles for the right class", () => {
    expect(canManageScopedMemberRoles(ROLE_MANAGER, member())).toBe(true);
    expect(canManageScopedMemberRoles(OWNER, member())).toBe(true);
    expect(canManageScopedMemberRoles(ROLE_MANAGER, member({ isLocal: true }))).toBe(true);
    expect(canManageScopedMemberRoles(ROLE_MANAGER, member({ isOwner: true }))).toBe(false);
    expect(canManageScopedMemberRoles(OWNER, member({ isAdmin: true }))).toBe(true);
    expect(canManageScopedMemberRoles(OWNER, member({ isLocal: true, isOwner: true }))).toBe(true);
    expect(canManageScopedMemberRoles(ROLE_MANAGER, member({ isAdmin: true }))).toBe(false);
    const admin = { isOwner: false, isAdmin: true, permissions: SCOPED_PERMISSIONS };
    expect(canManageScopedMemberRoles(admin, member({ isAdmin: true }))).toBe(true);
    expect(canManageScopedMemberRoles(admin, member({ isOwner: true }))).toBe(false);
    expect(canManageScopedMemberRoles({ ...admin, isAdmin: false }, member({ isAdmin: true }))).toBe(false);
    expect(canManageScopedMemberRoles(MEMBER, member())).toBe(false);
  });

  it("offers Make Admin and Remove Admin to the owner only, on every other member's row", () => {
    expect(canAppointScopedAdmin(OWNER, member())).toBe(true);
    expect(canAppointScopedAdmin(OWNER, member({ isAdmin: true }))).toBe(true);
    expect(canAppointScopedAdmin(OWNER, member({ isOwner: true, isLocal: true }))).toBe(false);
    expect(canAppointScopedAdmin(ROLE_MANAGER, member())).toBe(false);
  });

  it("offers Offer ownership to the owner only, on every other member's row", () => {
    expect(canOfferScopedOwnership(OWNER, member())).toBe(true);
    expect(canOfferScopedOwnership(OWNER, member({ isAdmin: true }))).toBe(true);
    expect(canOfferScopedOwnership(OWNER, member({ isOwner: true, isLocal: true }))).toBe(false);
    expect(canOfferScopedOwnership(ROLE_MANAGER, member())).toBe(false);
    expect(canOfferScopedOwnership({ isOwner: false, permissions: SCOPED_PERMISSIONS }, member())).toBe(
      false,
    );
    expect(scopedMemberMenuActions(ROLE_MANAGER, FULL_MODERATION, member())).not.toContain(
      "offerOwnership",
    );
  });

  it("lets only the owner kick or ban an Admin, and nobody the owner", () => {
    expect(canModerateScopedMember(ROLE_MANAGER, member())).toBe(true);
    expect(canModerateScopedMember(ROLE_MANAGER, member({ isAdmin: true }))).toBe(false);
    expect(canModerateScopedMember(OWNER, member({ isAdmin: true }))).toBe(true);
    expect(canModerateScopedMember(OWNER, member({ isOwner: true }))).toBe(false);
  });

  it("builds each row's menu from the standing, the moderation bits and the row", () => {
    expect(scopedMemberMenuActions(OWNER, FULL_MODERATION, member())).toEqual([
      "kick",
      "ban",
      "appointAdmin",
      "offerOwnership",
    ]);
    expect(scopedMemberMenuActions(OWNER, FULL_MODERATION, member({ isAdmin: true }))).toEqual([
      "kick",
      "ban",
      "removeAdmin",
      "offerOwnership",
    ]);
    expect(
      scopedMemberMenuActions(ROLE_MANAGER, FULL_MODERATION, member({ isAdmin: true })),
    ).toEqual([]);
    expect(
      scopedMemberMenuActions(ROLE_MANAGER, { canKick: true, canBan: false, canPurge: false }, member()),
    ).toEqual(["kick"]);
    expect(scopedMemberMenuActions(MEMBER, FULL_MODERATION, member())).toEqual(["kick", "ban"]);
    expect(scopedMemberMenuActions(OWNER, null, member())).toEqual([]);
    expect(scopedMemberMenuActions(OWNER, FULL_MODERATION, member({ isLocal: true }))).toEqual([]);
  });

  it("offers a timeout before the kick, or its early end for a member already in one", () => {
    const timing = { ...FULL_MODERATION, canTimeOut: true };
    expect(scopedMemberMenuActions(MEMBER, timing, member())).toEqual(["timeout", "kick", "ban"]);
    expect(scopedMemberMenuActions(MEMBER, timing, member(), true)).toEqual(["removeTimeout", "kick", "ban"]);
    expect(scopedMemberMenuActions(MEMBER, FULL_MODERATION, member(), true)).toEqual(["kick", "ban"]);
    expect(scopedMemberMenuActions(ROLE_MANAGER, timing, member({ isAdmin: true }))).toEqual([]);
    expect(scopedMemberMenuActions(OWNER, timing, member({ isLocal: true }))).toEqual([]);
  });

  it("offers a purge of a member's messages after the ban, where a kick or a ban reaches the row", () => {
    const purging = { ...FULL_MODERATION, canPurge: true };
    expect(scopedMemberMenuActions(MEMBER, purging, member())).toEqual(["kick", "ban", "purge"]);
    expect(scopedMemberMenuActions(ROLE_MANAGER, purging, member({ isAdmin: true }))).toEqual([]);
    expect(scopedMemberMenuActions(OWNER, purging, member({ isAdmin: true }))).toContain("purge");
    expect(scopedMemberMenuActions(OWNER, purging, member({ isLocal: true }))).toEqual([]);
  });

  it("names a member's roles in the role list's own order, skipping ones it does not know", () => {
    const holder = member({ roleIds: [KEEPERS.roleId, "9".repeat(64), MODERATORS.roleId] });
    expect(scopedMemberRoles(holder, [MODERATORS, KEEPERS])).toEqual([MODERATORS, KEEPERS]);
    expect(scopedMemberRoles(member(), [MODERATORS, KEEPERS])).toEqual([]);
  });
});
