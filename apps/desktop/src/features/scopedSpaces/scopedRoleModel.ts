// Pure view-model helpers for Space roles and the system Admin class (ADR
// 0055 plan slice S36b, owner decision 30): the role dialog's permission
// groups, the role-name check it runs before calling the bridge, a role's
// short permission summary, and which role and Admin controls a member row
// offers the local account. No React, no store or bridge calls -- the same
// "no mocking required" precedent as `scopedSpaceViewModel.ts` and
// `scopedSearchModel.ts`.
//
// The rules are owner decision 30's, which hub-app's own use cases refuse
// before signing (`crates/hub-app/src/scoped_room/roles.rs`): an issuer puts
// into a role, and assigns a role carrying, only bits it holds; raising one's
// own permission has no effect. The owner changes its own roles; the owner
// and Admins change an Admin's roles. Only the owner appoints and removes Admins, and only the owner kicks
// or bans one. Taking a permission away -- out of a role, or a role off a
// member -- needs `manage_roles` and nothing more. A control is offered only
// where those rules can let it succeed; the backend still decides, and its
// typed refusal is what the UI shows when it refuses.

import {
  isScopedRoleName,
  type ScopedPermission,
  type ScopedRoleSummary,
} from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

export type ScopedPermissionGroupId = "general" | "voice" | "moderation" | "management";

export interface ScopedPermissionGroup {
  id: ScopedPermissionGroupId;
  permissions: readonly ScopedPermission[];
}

/** The role dialog's checkbox groups in display order; together they hold each of the twenty-seven permissions exactly once. */
export const SCOPED_PERMISSION_GROUPS: readonly ScopedPermissionGroup[] = [
  {
    id: "general",
    permissions: [
      "view_channel",
      "send_message",
      "add_reactions",
      "attach_files",
      "create_threads",
      "send_in_threads",
    ],
  },
  { id: "voice", permissions: ["join_voice", "speak", "stream", "use_soundboard"] },
  {
    id: "moderation",
    permissions: [
      "delete_others_messages",
      "pin_messages",
      "moderate_messages",
      "manage_threads",
      "moderate_members",
      "kick",
      "ban",
      "unban",
    ],
  },
  {
    id: "management",
    permissions: [
      "invite",
      "edit_info",
      "install_app",
      "manage_channels",
      "manage_expressions",
      "manage_roles",
      "manage_sounds",
      "manage_space",
      "mirror_space",
    ],
  },
];

/** Every permission in display order: the groups' own order, flattened. */
export const SCOPED_PERMISSION_DISPLAY_ORDER: readonly ScopedPermission[] =
  SCOPED_PERMISSION_GROUPS.flatMap((group) => group.permissions);

/** How many permissions a role's short summary names before it counts the rest. */
export const SCOPED_ROLE_SUMMARY_NAMED = 2;

/** A role's short summary: its first `SCOPED_ROLE_SUMMARY_NAMED` permissions in display order, and how many more it carries. */
export function scopedRolePermissionSummary(permissions: readonly ScopedPermission[]): {
  named: ScopedPermission[];
  more: number;
} {
  const ordered = SCOPED_PERMISSION_DISPLAY_ORDER.filter((permission) =>
    permissions.includes(permission),
  );
  return {
    named: ordered.slice(0, SCOPED_ROLE_SUMMARY_NAMED),
    more: Math.max(0, ordered.length - SCOPED_ROLE_SUMMARY_NAMED),
  };
}

export type ScopedRoleNameValidation =
  | { ok: true; name: string }
  | { ok: false; reason: "empty" | "invalid" };

/** Trims `raw`, then checks it as `scopedDefineRole`/`scopedUpdateRole` will (`isScopedRoleName`): nothing left is `"empty"`, and a control character or more than a channel name's 100 UTF-8 bytes is `"invalid"`. Never throws. */
export function validateScopedRoleName(raw: string): ScopedRoleNameValidation {
  const name = raw.trim();
  if (name.length === 0) return { ok: false, reason: "empty" };
  if (!isScopedRoleName(name)) return { ok: false, reason: "invalid" };
  return { ok: true, name };
}

/** Whether `held` -- the local account's own permissions -- includes every one of `permissions`: what putting them into a role, or assigning a role carrying them, needs. */
export function holdsScopedPermissions(
  held: readonly ScopedPermission[],
  permissions: readonly ScopedPermission[],
): boolean {
  return permissions.every((permission) => held.includes(permission));
}

/** Whether the role dialog lets the local account change `permission`'s checkbox: it holds the permission, or the role being edited already carries it -- a permission can always be taken out of a role, but only a held one can be put in. `initial` is the role's permissions as the dialog opened on it; none for a new role. */
export function scopedPermissionEditable(
  permission: ScopedPermission,
  held: readonly ScopedPermission[],
  initial: readonly ScopedPermission[],
): boolean {
  return held.includes(permission) || initial.includes(permission);
}

/** Whether "Manage roles" can toggle `role` for a member: a role the member holds can always be taken off, and one it lacks can be given only when the local account holds every permission it carries. */
export function scopedRoleToggleEnabled(
  role: ScopedRoleSummary,
  assigned: boolean,
  held: readonly ScopedPermission[],
): boolean {
  return assigned || holdsScopedPermissions(held, role.permissions);
}

/** The local account's own standing in one Space, from its Space summary. */
export interface ScopedLocalStanding {
  isOwner: boolean;
  /** The Admin class, distinct from a regular member holding every permission. */
  isAdmin?: boolean;
  permissions: readonly ScopedPermission[];
}

/** A role manager may edit its own roles within its held bits. Only the owner edits the owner's roles, and only the owner or an Admin edits an Admin's. */
export function canManageScopedMemberRoles(
  standing: ScopedLocalStanding,
  member: ScopedSpaceMember,
): boolean {
  return (
    standing.permissions.includes("manage_roles") &&
    (!member.isOwner || standing.isOwner) &&
    (!member.isAdmin || standing.isOwner || standing.isAdmin === true)
  );
}

/** Whether a member row offers "Make Admin" or "Remove Admin": only the owner appoints and removes Admins, on every other member's row. */
export function canAppointScopedAdmin(
  standing: ScopedLocalStanding,
  member: ScopedSpaceMember,
): boolean {
  return standing.isOwner && !member.isLocal && !member.isOwner;
}

/** Whether a member row may offer a kick or a ban at all, whatever the local account's own `kick` and `ban` bits: never on the owner's row, and on an Admin's only to the owner. */
export function canModerateScopedMember(
  standing: ScopedLocalStanding,
  member: ScopedSpaceMember,
): boolean {
  return !member.isOwner && (!member.isAdmin || standing.isOwner);
}

/** Whether a member row offers "Offer ownership" (ADR 0063): only the owner offers the Space, to another member. */
export function canOfferScopedOwnership(
  standing: ScopedLocalStanding,
  member: ScopedSpaceMember,
): boolean {
  return standing.isOwner && !member.isLocal && !member.isOwner;
}

export type ScopedMemberMenuAction =
  | "timeout"
  | "removeTimeout"
  | "kick"
  | "ban"
  | "purge"
  | "appointAdmin"
  | "removeAdmin"
  | "offerOwnership";

/**
 * What another member's row menu offers the local account, in menu order:
 * a timeout (or, for a member already in one, its early end), a kick, a ban and
 * a purge of its messages (P-MODERATION-SCALE) where its
 * moderation standing allows them and
 * `canModerateScopedMember` lets them reach this row, then the owner's
 * "Make Admin" or "Remove Admin" and "Offer ownership". Nothing on the local
 * account's own row or the owner's, and nothing before the standing is known
 * (`moderation` null) -- S36a's own rule for the member panel.
 */
export function scopedMemberMenuActions(
  standing: ScopedLocalStanding,
  moderation: { canKick: boolean; canBan: boolean; canPurge: boolean; canTimeOut?: boolean } | null,
  member: ScopedSpaceMember,
  timedOut = false,
): ScopedMemberMenuAction[] {
  if (moderation === null || member.isOwner || member.isLocal) return [];
  const actions: ScopedMemberMenuAction[] = [];
  if (canModerateScopedMember(standing, member)) {
    if (moderation.canTimeOut === true) actions.push(timedOut ? "removeTimeout" : "timeout");
    if (moderation.canKick) actions.push("kick");
    if (moderation.canBan) actions.push("ban");
    if (moderation.canPurge) actions.push("purge");
  }
  if (canAppointScopedAdmin(standing, member)) {
    actions.push(member.isAdmin ? "removeAdmin" : "appointAdmin");
  }
  if (canOfferScopedOwnership(standing, member)) actions.push("offerOwnership");
  return actions;
}

/** The roles `member` holds, in `roles`' own order; a role id the list does not know -- not fetched yet, or deleted since -- is left out. */
export function scopedMemberRoles(
  member: ScopedSpaceMember,
  roles: readonly ScopedRoleSummary[],
): ScopedRoleSummary[] {
  return roles.filter((role) => member.roleIds.includes(role.roleId));
}
