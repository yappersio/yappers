// Scoped-protocol bridge: Space roles and the system Admin class (ADR 0055
// plan slice S36b, owner decision 30), and the Space's ownership transfer
// (plan slice S38). Mirrors the nine `scoped_*` Tauri commands registered
// from `src-tauri/src/scoped_role_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_roles.rs`: `scoped_space_roles`,
// `scoped_define_role`, `scoped_update_role`, `scoped_delete_role`,
// `scoped_assign_role`, `scoped_unassign_role`, `scoped_appoint_admin`,
// `scoped_remove_admin` and `scoped_transfer_ownership`.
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

import { invoke } from "@tauri-apps/api/core";

import {
  array,
  assertClosedValue,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  parseScopedPermissionList,
  record,
  SCOPED_PERMISSIONS,
  U32_MAX,
  type ScopedOperationResponse,
  type ScopedPermission,
} from "./scopedValidation";

export { SCOPED_PERMISSIONS, type ScopedOperationResponse, type ScopedPermission };

/** `ROOM_CHANNEL_NAME_BYTES` (`crates/hub-core/src/room_channel.rs`): a role name is bounded like a channel name (ADR 0055 owner decision 30). */
export const SCOPED_ROLE_NAME_MAX_BYTES = 100;

export interface ScopedRoleSummary {
  /** The role's definition's own operation id, which every assignment names. */
  roleId: string;
  name: string;
  /** Ascending, never a raw mask. */
  permissions: ScopedPermission[];
  /** How many current members hold the role. */
  memberCount: number;
}

export interface ScopedSpaceRolesResponse {
  /** Every role standing in the Space, in the order the roles were defined. */
  roles: ScopedRoleSummary[];
}

export interface ScopedDefineRoleResponse {
  roleId: string;
}

/** An unassignment's or an Admin removal's own operation ids: one per assignment or appointment of the subject it ended, in the order they were authored, so never empty. */
export interface ScopedOperationsResponse {
  operationIds: string[];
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
  if (!isScopedRoleName(value)) throw new Error(`${field} is invalid`);
}

/** `permissions` as the backend takes a list: every name from the closed union, none twice, sent in ascending order whatever order the caller chose them in. */
function canonicalScopedPermissions(
  permissions: readonly ScopedPermission[],
  field: string,
): ScopedPermission[] {
  const chosen = new Set<string>();
  for (const permission of permissions) {
    assertClosedValue(permission, SCOPED_PERMISSIONS, field);
    if (chosen.has(permission)) throw new Error(`${field} is invalid`);
    chosen.add(permission);
  }
  return SCOPED_PERMISSIONS.filter((permission) => chosen.has(permission));
}

function parseScopedRoleSummary(value: unknown): ScopedRoleSummary {
  const role = record(value, "Scoped role summary");
  exactKeys(role, ["roleId", "name", "permissions", "memberCount"], "Scoped role summary");
  assertScopedId(role.roleId, "roleId");
  assertNonEmptyString(role.name, "Scoped role summary name");
  const permissions = parseScopedPermissionList(
    role.permissions,
    "Scoped role summary permissions",
  );
  assertSafeCount(role.memberCount, "Scoped role summary memberCount", U32_MAX);
  return { roleId: role.roleId, name: role.name, permissions, memberCount: role.memberCount };
}

function parseScopedSpaceRolesResponse(value: unknown): ScopedSpaceRolesResponse {
  const response = record(value, "Scoped space roles response");
  exactKeys(response, ["roles"], "Scoped space roles response");
  const roles = array(response.roles, "Scoped space roles roles").map(parseScopedRoleSummary);
  return { roles };
}

function parseScopedDefineRoleResponse(value: unknown): ScopedDefineRoleResponse {
  const response = record(value, "Scoped define role response");
  exactKeys(response, ["roleId"], "Scoped define role response");
  assertScopedId(response.roleId, "roleId");
  return { roleId: response.roleId };
}

function parseScopedOperationsResponse(value: unknown): ScopedOperationsResponse {
  const response = record(value, "Scoped operations response");
  exactKeys(response, ["operationIds"], "Scoped operations response");
  const operationIds = array(response.operationIds, "Scoped operations response operationIds").map(
    (operationId) => {
      assertScopedId(operationId, "operationId");
      return operationId;
    },
  );
  if (operationIds.length === 0) {
    throw new Error("Scoped operations response operationIds is invalid");
  }
  return { operationIds };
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
): Promise<ScopedDefineRoleResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedRoleName(name, "name");
  const canonical = canonicalScopedPermissions(permissions, "permissions");
  return invoke<unknown>("scoped_define_role", { spaceId, name, permissions: canonical }).then(
    parseScopedDefineRoleResponse,
  );
}

/** Replaces the role's name and permissions in full. */
export async function scopedUpdateRole(
  spaceId: string,
  roleId: string,
  name: string,
  permissions: readonly ScopedPermission[],
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
  assertScopedRoleName(name, "name");
  const canonical = canonicalScopedPermissions(permissions, "permissions");
  return invoke<unknown>("scoped_update_role", {
    spaceId,
    roleId,
    name,
    permissions: canonical,
  }).then(parseScopedOperationResponse);
}

export async function scopedDeleteRole(
  spaceId: string,
  roleId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(roleId, "roleId");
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
  return invoke<unknown>("scoped_appoint_admin", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
}

/** Owner-only. */
export async function scopedRemoveAdmin(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_remove_admin", { spaceId, accountId }).then(
    parseScopedOperationsResponse,
  );
}

/** Owner-only: hands the Space to another current member. */
export async function scopedTransferOwnership(
  spaceId: string,
  accountId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(accountId, "accountId");
  return invoke<unknown>("scoped_transfer_ownership", { spaceId, accountId }).then(
    parseScopedOperationResponse,
  );
}
