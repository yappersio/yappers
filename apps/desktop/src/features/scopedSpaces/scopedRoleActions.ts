// Mutation orchestration for Space roles and the system Admin class (ADR 0055
// plan slice S36b). Each action calls its one bridge command, then re-runs the
// already-tested store fetch for exactly the cached entries that write
// changes -- `scopedModerationActions.ts`'s own "call the bridge, then
// refetch" rule, so nothing here writes a row by hand and nothing renders as
// done before the backend confirms it. The backend's own `space`/`spaceList`
// invalidation scopes refetch the same entries again once they arrive
// (`scopedSpaceInvalidation.ts`), and carry a role write another device made.
//
// A role's definition changes the role list; its update the role list and,
// should the local account hold the role, its own permissions (the Space
// list); its deletion both and the member rows, whose roles it ends. An
// assignment or unassignment changes a member row and the role's member
// count, and an Admin appointment or removal only a member row. An ownership
// transfer (S38) changes the member rows (the Owner and Admin standings), the
// Space list (who owns it, and the local account's own standing) and the
// moderation standing that rides on it.
//
// A role's look (test round 1, T10) rides on its definition and update: a
// definition without one is plain, and an update without one keeps the look
// the cached role list shows, so a rename never clears a colour or badge.

import {
  scopedAppointAdmin,
  scopedAssignRole,
  scopedDefineRole,
  scopedDeleteRole,
  scopedRemoveAdmin,
  scopedTransferOwnership,
  scopedUnassignRole,
  scopedUpdateRole,
  type ScopedPermission,
  type ScopedRoleLook,
} from "../../bridge/scopedRolesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
} from "./scopedSpaceQueries";
import { scopedRolesKey } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** No colour, no badge, not hoisted. */
const PLAIN_ROLE_LOOK: ScopedRoleLook = { color: null, badge: null, hoist: false };

/** Role `roleId`'s look as `store`'s cached role list of `spaceId` shows it; plain if unlisted. */
function cachedRoleLook(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  roleId: string,
): ScopedRoleLook {
  const entry = store.getState().entries[scopedRolesKey(spaceId)];
  const role =
    entry?.kind === "roles" ? entry.roles.find((candidate) => candidate.roleId === roleId) : null;
  return role ? { color: role.color, badge: role.badge, hoist: role.hoist } : PLAIN_ROLE_LOOK;
}

export async function defineScopedRoleAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  name: string,
  permissions: readonly ScopedPermission[],
  look: ScopedRoleLook = PLAIN_ROLE_LOOK,
): Promise<ScopedActionResult> {
  try {
    await scopedDefineRole(spaceId, name, permissions, look);
    await fetchScopedSpaceRoles(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function updateScopedRoleAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  roleId: string,
  name: string,
  permissions: readonly ScopedPermission[],
  look: ScopedRoleLook = cachedRoleLook(store, spaceId, roleId),
): Promise<ScopedActionResult> {
  try {
    await scopedUpdateRole(spaceId, roleId, name, permissions, look);
    await Promise.all([fetchScopedSpaceRoles(store, spaceId), fetchScopedSpaceList(store)]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function deleteScopedRoleAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  roleId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedDeleteRole(spaceId, roleId);
    await Promise.all([
      fetchScopedSpaceRoles(store, spaceId),
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceList(store),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Gives `accountId` the role when `assign`, takes it off otherwise. */
export async function setScopedMemberRoleAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  roleId: string,
  accountId: string,
  assign: boolean,
): Promise<ScopedActionResult> {
  try {
    if (assign) {
      await scopedAssignRole(spaceId, roleId, accountId);
    } else {
      await scopedUnassignRole(spaceId, roleId, accountId);
    }
    await Promise.all([
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceRoles(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function appointScopedAdminAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedAppointAdmin(spaceId, accountId);
    await fetchScopedSpaceMembers(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function removeScopedAdminAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedRemoveAdmin(spaceId, accountId);
    await fetchScopedSpaceMembers(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function transferScopedOwnershipAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedTransferOwnership(spaceId, accountId);
    await Promise.all([
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceList(store),
      fetchScopedSpaceModeration(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
