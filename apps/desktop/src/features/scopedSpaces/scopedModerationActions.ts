// Mutation orchestration for kick, ban, unban and leave (ADR 0055 plan slice
// S36a). Each action calls its one bridge command, then re-runs the
// already-tested store fetch for exactly the cached entries that write
// changes -- the same "call the bridge, then refetch" rule every other scoped
// action in this feature follows, so nothing here writes a row by hand. The
// backend's own `space`/`spaceList` invalidation scopes refetch the same
// entries again through `scopedSpaceInvalidation.ts` once they arrive, and
// carry a kick, ban or unban another device made. A kick changes the member
// list, a ban the member list and the bans, an unban only the bans, and a
// leave the Space list: that refresh takes the Space off the rail, and the
// route then leaves its view (`scopedSpaceDeparture.ts`), so the left
// Space's own entries are not refetched here only to fail.
//
// ADR 0055 plan slice S36b: the owner's Admin appointment and removal run
// behind the same confirmation, through `scopedRoleActions.ts`.

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedUnbanMember,
} from "../../bridge/scopedModerationBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import { appointScopedAdminAction, removeScopedAdminAction } from "./scopedRoleActions";
import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
} from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** A member-row action that runs only once its confirmation is given: another member's kick or ban, the local account's own leave, or (S36b) the owner making another member an Admin or removing one. An unban restores no membership and needs none. */
export type ScopedModerationTarget =
  | { kind: "kick"; accountId: string }
  | { kind: "ban"; accountId: string }
  | { kind: "leave" }
  | { kind: "appointAdmin"; accountId: string }
  | { kind: "removeAdmin"; accountId: string };

export async function kickScopedMemberAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedKickMember(spaceId, accountId);
    await fetchScopedSpaceMembers(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function banScopedMemberAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedBanMember(spaceId, accountId);
    await Promise.all([
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceModeration(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function unbanScopedMemberAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedUnbanMember(spaceId, accountId);
    await fetchScopedSpaceModeration(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function leaveScopedSpaceAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedLeaveSpace(spaceId);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Runs `target`'s own action once its confirmation is given. */
export function runScopedModerationAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  target: ScopedModerationTarget,
): Promise<ScopedActionResult> {
  switch (target.kind) {
    case "kick":
      return kickScopedMemberAction(store, spaceId, target.accountId);
    case "ban":
      return banScopedMemberAction(store, spaceId, target.accountId);
    case "leave":
      return leaveScopedSpaceAction(store, spaceId);
    case "appointAdmin":
      return appointScopedAdminAction(store, spaceId, target.accountId);
    case "removeAdmin":
      return removeScopedAdminAction(store, spaceId, target.accountId);
  }
}
