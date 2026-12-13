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
// offer or close (ADR 0063) changes the role list (which carries the open
// offers); an acceptance also changes the member rows (the Owner and Admin
// standings), the Space list (who owns it, and the local account's own
// standing) and the moderation standing that rides on it.
//
// A role's look (test round 1, T10) rides on its definition and update, always
// in full: an update states the whole look, so what the role form shows is
// what the role becomes (a cleared colour or badge is `null`).

import {
  scopedAcceptOwnership,
  scopedAppointAdmin,
  scopedAssignRole,
  scopedCloseOwnershipOffer,
  scopedDefineRole,
  scopedDeleteRole,
  scopedOfferOwnership,
  scopedRemoveAdmin,
  scopedSpaceRoles,
  scopedUnassignRole,
  scopedUpdateRole,
  type ScopedPermission,
  type ScopedRoleLook,
} from "../../bridge/scopedRolesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
  fetchScopedSpaceRoles,
} from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function defineScopedRoleAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  name: string,
  permissions: readonly ScopedPermission[],
  look: ScopedRoleLook,
): Promise<ScopedActionResult> {
  try {
    await scopedDefineRole(spaceId, name, permissions, look);
    await fetchScopedSpaceRoles(store, spaceId);
    uiSound("created");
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
  look: ScopedRoleLook,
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
    uiSound("deleted");
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Read the current masks. A role's display name alone cannot authorize
 * assigning all its permissions to a bot. */
export async function grantBotMirror(
  store: ScopedSpaceQueryStore, spaceId: string, accountId: string, roleName: string,
): Promise<ScopedActionResult> {
  const owner = store.getState().accountId;
  try {
    const { roles } = await scopedSpaceRoles(spaceId);
    if (store.getState().accountId !== owner) return { ok: false, errorCode: "scoped_action_changed" };
    const existing = roles.find(role => role.permissions.length === 1 && role.permissions[0] === "mirror_space");
    const { roleId } = existing ?? await scopedDefineRole(spaceId, roleName, ["mirror_space"],
      { color: null, badge: null, hoist: false });
    if (store.getState().accountId !== owner) return { ok: false, errorCode: "scoped_action_changed" };
    return await setScopedMemberRoleAction(store, spaceId, roleId, accountId, true);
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

/** An empty password means the device has none: the backend takes `null`. */
function rootPasswordArgument(rootPassword: string): string | undefined {
  return rootPassword.length === 0 ? undefined : rootPassword;
}

/** The owner offers the Space to `accountId` (ADR 0063), root-signed. */
export async function offerScopedOwnershipAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
  rootPassword: string,
): Promise<ScopedActionResult> {
  try {
    await scopedOfferOwnership(spaceId, accountId, rootPasswordArgument(rootPassword));
    await Promise.all([
      fetchScopedSpaceRoles(store, spaceId),
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceList(store),
      fetchScopedSpaceModeration(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** The owner withdraws the open offer `offerId` (ADR 0063), root-signed. */
export async function withdrawScopedOwnershipOfferAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  offerId: string,
  rootPassword: string,
): Promise<ScopedActionResult> {
  try {
    await scopedCloseOwnershipOffer(spaceId, offerId, rootPasswordArgument(rootPassword));
    await fetchScopedSpaceRoles(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** The heir accepts the open offer `offerId` (ADR 0063), root-signed. */
export async function acceptScopedOwnershipAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  offerId: string,
  rootPassword: string,
): Promise<ScopedActionResult> {
  try {
    await scopedAcceptOwnership(spaceId, offerId, rootPasswordArgument(rootPassword));
    await Promise.all([
      fetchScopedSpaceRoles(store, spaceId),
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceList(store),
      fetchScopedSpaceModeration(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** The heir declines the open offer `offerId` (ADR 0063), root-signed. */
export async function declineScopedOwnershipOfferAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  offerId: string,
  rootPassword: string,
): Promise<ScopedActionResult> {
  try {
    await scopedCloseOwnershipOffer(spaceId, offerId, rootPasswordArgument(rootPassword));
    await fetchScopedSpaceRoles(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
