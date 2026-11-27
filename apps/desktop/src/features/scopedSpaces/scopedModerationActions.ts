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
// Space's own entries are not refetched here only to fail. A leave ends the
// call the reader holds in that Space first (`callImpact.ts`), so the device
// never keeps a call in a room it left.
//
// ADR 0055 plan slice S36b: the owner's Admin appointment and removal run
// behind the same confirmation, through `scopedRoleActions.ts`.
//
// The moderation pack: a timeout (and its early end) refreshes the Space's moderation standing, whose
// answer lists who is timed out; a mass removal is one batch per 500 accounts and refreshes the member
// list and, for a ban, the standing, the same way one ban does.
//
// P-MODERATION-SCALE: a ban may purge the member's messages in its own batch,
// and a purge runs alone from the member's menu; the channels it changes
// refresh through the backend's own invalidations.

import {
  scopedBanMember,
  scopedKickMember,
  scopedLeaveSpace,
  scopedMassDeny,
  scopedPurgeMember,
  scopedTimeOutMember,
  scopedUnbanMember,
  type ScopedMassDenyResult,
  type ScopedPurgeWindow,
} from "../../bridge/scopedModerationBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { CALL_NOT_ENDED, endSpaceCall } from "../calls/callImpact";

import { SCOPED_TIMEOUT_DEFAULT_MS, massDenyBatches, mergeMassDeny } from "./scopedModerationPackModel";
import { appointScopedAdminAction, removeScopedAdminAction } from "./scopedRoleActions";
import type { ScopedActionResult } from "./scopedSpaceActions";
import {
  fetchScopedSpaceList,
  fetchScopedSpaceMembers,
  fetchScopedSpaceModeration,
} from "./scopedSpaceQueries";
import { scopedMemberPaging } from "./scopedMemberPaging";
import { SCOPED_SPACE_LIST_KEY, scopedMembersKey } from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** A member-row action that runs only once its confirmation is given: another member's kick, ban or timeout, the local account's own leave, or (S36b) the owner making another member an Admin or removing one. An unban restores no membership and needs none, and a timeout's early end takes nothing away, so it runs at once. */
export type ScopedModerationTarget =
  | { kind: "kick"; accountId: string }
  | { kind: "ban"; accountId: string }
  | { kind: "purge"; accountId: string }
  | { kind: "timeout"; accountId: string }
  | { kind: "removeTimeout"; accountId: string }
  | { kind: "leave" }
  | { kind: "appointAdmin"; accountId: string }
  | { kind: "removeAdmin"; accountId: string };

/**
 * Where `accountId` stands in a Space's loaded member list (R5-C-01): its row while listed;
 * `"departed"` only once every page is loaded (`complete`) without it; else `"unknown"`. A member
 * search reaches members the loaded pages do not hold yet, so absence from a partial list proves
 * nothing, and the backend's own membership check decides.
 */
export function rosterStanding(
  members: readonly ScopedSpaceMember[] | null,
  complete: boolean,
  accountId: string,
): ScopedSpaceMember | "departed" | "unknown" {
  const listed = members?.find((member) => member.accountId === accountId);
  if (listed !== undefined) return listed;
  return members !== null && complete ? "departed" : "unknown";
}

/** `rosterStanding` over the query store's member list of `spaceId` and its paging. */
export function scopedRosterStanding(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
): ScopedSpaceMember | "departed" | "unknown" {
  const entry = store.getState().entries[scopedMembersKey(spaceId)];
  const paging = scopedMemberPaging.getState().pages[spaceId];
  return rosterStanding(
    entry?.kind === "members" ? entry.members : null,
    paging !== undefined && paging.next === null,
    accountId,
  );
}

/**
 * Whether the last settled lists still show what a confirmed target is about: the member (kick and
 * the Admin changes) or, for a leave, the Space. A ban needs no member, and anything unsettled says
 * nothing yet, so those hold.
 */
export function moderationTargetListed(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  target: ScopedModerationTarget,
): boolean {
  const { entries } = store.getState();
  switch (target.kind) {
    case "ban":
    case "purge":
      return true;
    case "leave": {
      const list = entries[SCOPED_SPACE_LIST_KEY];
      if (list?.kind !== "spaceList" || list.status !== "ready") return true;
      return list.spaces.some((space) => space.spaceId === spaceId);
    }
    case "kick":
    case "timeout":
    case "removeTimeout":
    case "appointAdmin":
    case "removeAdmin": {
      const members = entries[scopedMembersKey(spaceId)];
      if (members?.kind !== "members" || members.status !== "ready") return true;
      return scopedRosterStanding(store, spaceId, target.accountId) !== "departed";
    }
  }
}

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
  purge: ScopedPurgeWindow | null,
): Promise<ScopedActionResult> {
  try {
    await scopedBanMember(spaceId, accountId, purge);
    await Promise.all([
      fetchScopedSpaceMembers(store, spaceId),
      fetchScopedSpaceModeration(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Deletes the member's messages within `window` for everyone (P-MODERATION-SCALE). */
export async function purgeScopedMemberAction(
  spaceId: string,
  accountId: string,
  window: ScopedPurgeWindow,
): Promise<ScopedActionResult> {
  try {
    await scopedPurgeMember(spaceId, accountId, window);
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

/** Times the member out for `durationMs`, or lifts its timeout early for `null`. */
export async function timeOutScopedMemberAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  accountId: string,
  durationMs: number | null,
): Promise<ScopedActionResult> {
  try {
    await scopedTimeOutMember(spaceId, accountId, durationMs);
    await fetchScopedSpaceModeration(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Removes or bans every account of `accountIds`, in batches the backend takes, and says which it skipped. */
export async function massDenyScopedMembersAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  action: "kick" | "ban",
  accountIds: readonly string[],
): Promise<{ ok: true; result: ScopedMassDenyResult } | { ok: false; errorCode: string }> {
  const results: ScopedMassDenyResult[] = [];
  try {
    for (const batch of massDenyBatches(accountIds)) results.push(await scopedMassDeny(spaceId, action, batch));
  } catch (error) {
    if (results.length === 0) return { ok: false, errorCode: commandErrorCode(error) };
  }
  // A batch that failed after others went through still reports the ones that did.
  await Promise.all([
    fetchScopedSpaceMembers(store, spaceId),
    action === "ban" ? fetchScopedSpaceModeration(store, spaceId) : Promise.resolve(),
  ]);
  return { ok: true, result: mergeMassDeny(results) };
}

/** Leaves the Space; a call held there that will not end stops it (`CALL_NOT_ENDED`). */
export async function leaveScopedSpaceAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  endCall: (spaceId: string) => Promise<boolean> = endSpaceCall,
): Promise<ScopedActionResult> {
  if (!(await endCall(spaceId))) return { ok: false, errorCode: CALL_NOT_ENDED };
  try {
    await scopedLeaveSpace(spaceId);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Runs `target`'s own action once its confirmation is given, a ban or purge with the window chosen there and a timeout with its length. */
export function runScopedModerationAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  target: ScopedModerationTarget,
  purge: ScopedPurgeWindow | null = null,
  timeoutMs: number | null = null,
): Promise<ScopedActionResult> {
  switch (target.kind) {
    case "timeout":
      return timeOutScopedMemberAction(store, spaceId, target.accountId, timeoutMs ?? SCOPED_TIMEOUT_DEFAULT_MS);
    case "removeTimeout":
      return timeOutScopedMemberAction(store, spaceId, target.accountId, null);
    case "kick":
      return kickScopedMemberAction(store, spaceId, target.accountId);
    case "ban":
      return banScopedMemberAction(store, spaceId, target.accountId, purge);
    case "purge":
      return purgeScopedMemberAction(spaceId, target.accountId, purge ?? "hour");
    case "leave":
      return leaveScopedSpaceAction(store, spaceId);
    case "appointAdmin":
      return appointScopedAdminAction(store, spaceId, target.accountId);
    case "removeAdmin":
      return removeScopedAdminAction(store, spaceId, target.accountId);
  }
}
