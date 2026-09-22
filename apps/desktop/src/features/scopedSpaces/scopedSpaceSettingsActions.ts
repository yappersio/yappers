// Mutation orchestration for join policy, the approval join link and
// pending join requests (ADR 0055 plan slice S7b2c, brief item 3). Approve/
// deny both refetch this Space's cached join-requests entry afterward, the
// same "call the bridge, then re-run the already-tested fetch" rule every
// other scoped action in this feature follows -- `scopedSpaceInvalidation.ts`
// already refetches that same entry on the `spaceJoinRequests` invalidation
// scope, so a still-open requests panel gets the settled state twice
// (immediately here, and again once the scope's own event arrives) rather
// than depending on event timing alone. Reading the current policy and
// creating a join link have nothing cached to write into -- see
// `ScopedSpaceSettingsPanel.tsx`'s own doc for why those stay local
// component-fetched state instead of a new query-store entry kind.

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedSetJoinPolicy,
  type ScopedJoinPolicy,
} from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedJoinRequests } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function setScopedJoinPolicyAction(
  spaceId: string,
  policy: ScopedJoinPolicy,
): Promise<ScopedActionResult> {
  try {
    await scopedSetJoinPolicy(spaceId, policy);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function createScopedJoinLinkAction(
  spaceId: string,
): Promise<{ ok: true; linkText: string } | { ok: false; errorCode: string }> {
  try {
    const response = await scopedCreateJoinLink(spaceId);
    return { ok: true, linkText: response.linkText };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function approveScopedJoinRequestAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  requesterAccountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedApproveJoinRequest(spaceId, requesterAccountId);
    await fetchScopedJoinRequests(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function denyScopedJoinRequestAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  requesterAccountId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedDenyJoinRequest(spaceId, requesterAccountId);
    await fetchScopedJoinRequests(store, spaceId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
