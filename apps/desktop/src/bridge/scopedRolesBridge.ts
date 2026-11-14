import { suppressInboxChange } from "../state/inboxLocalChanges";
import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: Space roles and the system Admin class (ADR 0055
// plan slice S36b, owner decision 30), and the Space's ownership transfer
// (plan slice S38). Mirrors the nine `scoped_*` Tauri commands registered
// from `src-tauri/src/scoped_role_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_roles.rs`: `scoped_space_roles`,
// `scoped_define_role`, `scoped_update_role`, `scoped_delete_role`,
// `scoped_assign_role`, `scoped_unassign_role`, `scoped_appoint_admin`,
// `scoped_remove_admin`, `scoped_offer_ownership`, `scoped_accept_ownership`
// and `scoped_close_ownership_offer`.
//
// A permission mask crosses as the list of its names (`ScopedPermission`),
// never as raw bits: every list this sends is canonical -- names from the
// closed union only, none twice, in ascending order -- and every list it
// reads must be too. A role name is checked the way the protocol checks one
// (bounded like a channel name) before anything is invoked. Every refusal is
// one of the closed `ScopedErrorCode`s: `scoped_rejected` for one the Space's
// rules decide (no `manage_roles`, a bit the local account does not hold,
// raising its own permission, the owner or an Admin as subject, an Admin
// appointed or removed, or the Space transferred, by anyone but the owner, a
// transfer to the owner itself, a role already held or an Admin already
// appointed), `scoped_not_found` for a role, assignment or
// Admin standing that is not there to act on, `scoped_not_member` for a
// subject or local account that is no member, and `scoped_invalid_input` for
// input the backend's own parsers refuse.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.
//
// Test round 1, T10: a role has a look -- a colour (`0xRRGGBB`), a badge (an
// icon id of the app's built-in set) and `hoist`, whether the member list
// shows its holders as a group of their own. A definition and an update each
// state all three in full, so an update's `null` clears. The role list comes
// in the Space's role order, the first defined highest, and a member row
// (`scopedSpacesBridge.ts`) lists its roles in the same order;
// `scopedMemberRoleLook` resolves what a member's name shows from them.

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertOptionalScopedIconId,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  isScopedIconId,
  parseScopedOperationResponse,
  parseScopedOperationsResponse,
  parseScopedPermissionList,
  record,
  SCOPED_PERMISSIONS,
  U32_MAX,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
  type ScopedPermission,
} from "./scopedValidation";

export {
  SCOPED_PERMISSIONS,
  type ScopedOperationResponse,
  type ScopedOperationsResponse,
  type ScopedPermission,
};

/** `ROOM_CHANNEL_NAME_BYTES` (`crates/hub-core/src/room_channel.rs`): a role name is bounded like a channel name (ADR 0055 owner decision 30). */
export const SCOPED_ROLE_NAME_MAX_BYTES = 100;

/** `RoomRoleColor::MAX_RGB` (`crates/hub-core/src/room_scoped_control.rs`): white. */
export const SCOPED_ROLE_COLOR_MAX = 0xffffff;

/** A role's look: each of `color` and `badge` is `null` for the default. */
export interface ScopedRoleLook {
  /** `0xRRGGBB`, at most `SCOPED_ROLE_COLOR_MAX`. */
  color: number | null;
  /** An icon id of the app's built-in set (`isScopedIconId`). */
  badge: string | null;
  /** Whether the member list shows the role's holders as a group of their own. */
  hoist: boolean;
}

export interface ScopedRoleSummary extends ScopedRoleLook {
  /** The role's definition's own operation id, which every assignment names. */
  roleId: string;
  name: string;
  /** Ascending, never a raw mask. */
  permissions: ScopedPermission[];
  /** How many current members hold the role. */
  memberCount: number;
}

/** One open offer of the Space's ownership (ADR 0063). */
export interface ScopedOwnershipOffer {
  /** The offer record's own operation id, which accepting or closing names. */
  offerId: string;
  heirAccountId: string;
  /** Whether the local account is the heir the offer names. */
  mine: boolean;
  /** Whether the local account is the owner who made the offer. */
  byMe: boolean;
}

export interface ScopedSpaceRolesResponse {
  /** Every role standing in the Space, in the Space's role order: the order the roles were defined in, the first highest. */
  roles: ScopedRoleSummary[];
  /** Every open ownership offer (ADR 0063); the governance record carries no signing time. */
  offers: ScopedOwnershipOffer[];
}

export interface ScopedDefineRoleResponse {
  roleId: string;
}

/**
 * Whether `value` is a role name the protocol admits (`validate_role_name`
 * in `crates/hub-core/src/room_scoped_control.rs`): nonempty, free of
 * surrounding whitespace and of control characters, and at most
 * `SCOPED_ROLE_NAME_MAX_BYTES` UTF-8 bytes.
 */
export function isScopedRoleName(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.trim() === value &&
    !/\p{Cc}/u.test(value) &&
    new TextEncoder().encode(value).byteLength <= SCOPED_ROLE_NAME_MAX_BYTES
  );
}

function assertScopedRoleName(value: unknown, field: string): asserts value is string {
  if (!isScopedRoleName(value)) throw new BridgeValidationError(`${field} is invalid`);
}

/** Whether `value` is a role colour the protocol admits: an integer `0xRRGGBB`. */
export function isScopedRoleColor(value: unknown): value is number {
  return (
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 0 &&
    value <= SCOPED_ROLE_COLOR_MAX
  );
}

function assertOptionalScopedRoleColor(
  value: unknown,
  field: string,
): asserts value is number | null {
  if (value !== null && !isScopedRoleColor(value))
    throw new BridgeValidationError(`${field} is invalid`);
}

/** `look` as the backend takes it, checked the way the protocol checks it. */
function scopedRoleLookArguments(look: ScopedRoleLook): ScopedRoleLook {
  assertOptionalScopedRoleColor(look.color, "color");
  if (look.badge !== null && !isScopedIconId(look.badge))
    throw new BridgeValidationError("badge is invalid");
  assertBoolean(look.hoist, "hoist");
  return { color: look.color, badge: look.badge, hoist: look.hoist };
}

/** What a member's name shows and where the member list groups it. */
export interface ScopedMemberRoleLook {
  /** The colour of the first of its roles with one; `null` for the default. */
  color: number | null;
  /** The badge of the first of its roles with one; `null` for none. */
  badge: string | null;
  /** The first of its roles that is hoisted, the group it is shown in; `null` for the ungrouped members. */
  hoistRoleId: string | null;
}

/**
 * Resolves a member's look from `roleIds`, its roles in the Space's role
 * order (a member row's own order, top role first), against `roles`, the
 * Space's role list (Discord's rule, test round 1, T10): the colour of the
 * first role with a colour, the badge of the first with a badge, and the
 * first hoisted role as its group. A role id `roles` does not list is passed
 * over.
 */
export function scopedMemberRoleLook(
  roleIds: readonly string[],
  roles: readonly ScopedRoleSummary[],
): ScopedMemberRoleLook {
  const look: ScopedMemberRoleLook = { color: null, badge: null, hoistRoleId: null };
  for (const roleId of roleIds) {
    const role = roles.find((candidate) => candidate.roleId === roleId);
    if (role === undefined) continue;
    if (look.color === null) look.color = role.color;
    if (look.badge === null) look.badge = role.badge;
    if (look.hoistRoleId === null && role.hoist) look.hoistRoleId = role.roleId;
  }
  return look;
}

/** `permissions` as the backend takes a list: every name from the closed union, none twice, sent in ascending order whatever order the caller chose them in. */
export function canonicalScopedPermissions(
  permissions: readonly ScopedPermission[],
  field: string,
): ScopedPermission[] {
  const chosen = new Set<string>();
  for (const permission of permissions) {
    assertClosedValue(permission, SCOPED_PERMISSIONS, field);
    if (chosen.has(permission)) throw new BridgeValidationError(`${field} is invalid`);
    chosen.add(permission);
  }
  return SCOPED_PERMISSIONS.filter((permission) => chosen.has(permission));
}

function parseScopedRoleSummary(value: unknown): ScopedRoleSummary {
  const role = record(value, "Scoped role summary");
  exactKeys(
    role,
    ["roleId", "name", "permissions", "color", "badge", "hoist", "memberCount"],
    "Scoped role summary",
  );
  assertScopedId(role.roleId, "roleId");
  assertNonEmptyString(role.name, "Scoped role summary name");
  const permissions = parseScopedPermissionList(
    role.permissions,
    "Scoped role summary permissions",
  );
  assertOptionalScopedRoleColor(role.color, "Scoped role summary color");
  assertOptionalScopedIconId(role.badge, "Scoped role summary badge");
  assertBoolean(role.hoist, "Scoped role summary hoist");
  assertSafeCount(role.memberCount, "Scoped role summary memberCount", U32_MAX);
  return {
    roleId: role.roleId,
    name: role.name,
    permissions,
    color: role.color,
    badge: role.badge,
    hoist: role.hoist,
    memberCount: role.memberCount,
  };
}

function parseScopedOwnershipOffer(value: unknown): ScopedOwnershipOffer {
  const offer = record(value, "Scoped ownership offer");
  exactKeys(
    offer,
    ["offerId", "heirAccountId", "mine", "byMe"],
    "Scoped ownership offer",
  );
  assertScopedId(offer.offerId, "offerId");
  assertScopedId(offer.heirAccountId, "heirAccountId");
  assertBoolean(offer.mine, "Scoped ownership offer mine");
  assertBoolean(offer.byMe, "Scoped ownership offer byMe");
  return {
    offerId: offer.offerId,
    heirAccountId: offer.heirAccountId,
    mine: offer.mine,
    byMe: offer.byMe,
  };
}

function parseScopedSpaceRolesResponse(value: unknown): ScopedSpaceRolesResponse {
  const response = record(value, "Scoped space roles response");
  exactKeys(response, ["roles", "offers"], "Scoped space roles response");
  const roles = array(response.roles, "Scoped space roles roles").map(parseScopedRoleSummary);
  const offers = array(response.offers, "Scoped space roles offers").map(
    parseScopedOwnershipOffer,
  );
  return { roles, offers };
}

function parseScopedDefineRoleResponse(value: unknown): ScopedDefineRoleResponse {
  const response = record(value, "Scoped define role response");
  exactKeys(response, ["roleId"], "Scoped define role response");
  assertScopedId(response.roleId, "roleId");
  return { roleId: response.roleId };
}

export async function scopedSpaceRoles(spaceId: string): Promise<ScopedSpaceRolesResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_roles", { spaceId }).then(parseScopedSpaceRolesResponse);
}

/** Needs `manage_roles` and every one of `permissions`; answers the new role's id. */
export async function scopedDefineRole(
  spaceId: string,
  name: string,
  permissions: readonly ScopedPermission[],
  look: ScopedRoleLook,
): Promise<ScopedDefineRoleResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedRoleName(name, "name");
  const canonical = canonicalScopedPermissions(permissions, "permissions");
  const { color, badge, hoist } = scopedRoleLookArguments(look);
  return invoke<unknown>("scoped_define_role", {
    spaceId,
    name,
    permissions: canonical,
    color,
    badge,
    hoist,
  }).then(parseScopedDefineRoleResponse);
}

/** Replaces the role's name, permissions and look in full: a `null` colour or badge clears it. */
export async function scopedUpdateRole(
  spaceId: string,
  roleId: string,
  name: string,
  permissions: readonly ScopedPermission[],
  look: ScopedRoleLook,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
  assertScopedRoleName(name, "name");
  const canonical = canonicalScopedPermissions(permissions, "permissions");
  const { color, badge, hoist } = scopedRoleLookArguments(look);
  suppressInboxChange(`permissionsEdited:${spaceId}`);
  return invoke<unknown>("scoped_update_role", {
    spaceId,
    roleId,
    name,
    permissions: canonical,
    color,
    badge,
    hoist,
  }).then(parseScopedOperationResponse);
}

export async function scopedDeleteRole(
  spaceId: string,
  roleId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
  suppressInboxChange(`permissionsEdited:${spaceId}`);
  return invoke<unknown>("scoped_delete_role", { spaceId, roleId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedAssignRole(
  spaceId: string,
  roleId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
  assertScopedId(accountId, "accountId");
  suppressInboxChange(`roleChanged:${spaceId}:${accountId}`);
  return invoke<unknown>("scoped_assign_role", { spaceId, roleId, accountId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedUnassignRole(
  spaceId: string,
  roleId: string,
  accountId: string,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
  assertScopedId(accountId, "accountId");
  suppressInboxChange(`roleChanged:${spaceId}:${accountId}`);
  return invoke<unknown>("scoped_unassign_role", { spaceId, roleId, accountId }).then(
    parseScopedOperationsResponse,
  );
}

/** Owner-only. */
export async function scopedAppointAdmin(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  suppressInboxChange(`roleChanged:${spaceId}:${accountId}`);
  return invoke<unknown>("scoped_appoint_admin", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
}

/** Owner-only. */
/**
 * P-SPACE-AUTHZ section 4: cuts `accountId`'s use of the latest role or permission change that took
 * something of it, one record in every channel where it writes. `operationIds` is empty when there is
 * nothing to cut. Shown to `manage_roles` holders.
 */
export async function scopedCutMemberUse(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_cut_member_use", { spaceId, accountId }).then(parseCutUseResponse);
}

/** `scopedCutMemberUse`'s answer: its records, none when there was nothing to cut. */
function parseCutUseResponse(value: unknown): ScopedOperationsResponse {
  const response = record(value, "Scoped cut use response");
  exactKeys(response, ["operationIds"], "Scoped cut use response");
  const operationIds = array(response.operationIds, "Scoped cut use response operationIds").map(
    (operationId) => {
      assertScopedId(operationId, "operationId");
      return operationId;
    },
  );
  return { operationIds };
}

export async function scopedRemoveAdmin(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  suppressInboxChange(`roleChanged:${spaceId}:${accountId}`);
  return invoke<unknown>("scoped_remove_admin", { spaceId, accountId }).then(
    parseScopedOperationsResponse,
  );
}

/**
 * Owner-only (ADR 0063): offers the Space to another current member, signed
 * by the account root that `rootPassword` unlocks (the platform user without
 * one). Nothing moves until the heir accepts.
 */
export async function scopedOfferOwnership(
  spaceId: string,
  accountId: string,
  rootPassword?: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_offer_ownership", {
    spaceId,
    accountId,
    rootPassword: rootPassword ?? null,
  }).then(parseScopedOperationResponse);
}

/** The heir accepts the open offer `offerId` (ADR 0063), root-signed. */
export async function scopedAcceptOwnership(
  spaceId: string,
  offerId: string,
  rootPassword?: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(offerId, "offerId");
  suppressInboxChange(`ownershipTransferred:${spaceId}`);
  return invoke<unknown>("scoped_accept_ownership", {
    spaceId,
    offerId,
    rootPassword: rootPassword ?? null,
  }).then(parseScopedOperationResponse);
}

/** Withdraws, declines or steps back from the offer `offerId` (ADR 0063), root-signed. */
export async function scopedCloseOwnershipOffer(
  spaceId: string,
  offerId: string,
  rootPassword?: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(offerId, "offerId");
  return invoke<unknown>("scoped_close_ownership_offer", {
    spaceId,
    offerId,
    rootPassword: rootPassword ?? null,
  }).then(parseScopedOperationResponse);
}
