// Mutation orchestration for join policy, the approval join link and
// pending join requests (ADR 0055 plan slice S7b2c, brief item 3). Approve/
// deny both refetch this Space's cached join-requests entry afterward, the
// same "call the bridge, then re-run the already-tested fetch" rule every
// other scoped action in this feature follows -- `scopedSpaceInvalidation.ts`
// already refetches that same entry on the Space's `space` invalidation
// scope, so a still-open requests panel gets the settled state twice
// (immediately here, and again once the scope's own event arrives) rather
// than depending on event timing alone. Reading the current policy and
// the join links have nothing cached to write into -- see
// `ScopedSpaceSettingsPanel.tsx`'s own doc for why those stay local
// component-fetched state instead of a new query-store entry kind.

import {
  scopedApproveJoinRequest,
  scopedCreateJoinLink,
  scopedDenyJoinRequest,
  scopedJoinGuard,
  scopedJoinLinks,
  scopedJoinLinkText,
  scopedRevokeJoinLink,
  scopedSetJoinPolicy,
  type ScopedJoinGuardResponse,
  type ScopedJoinLinkOptions,
  type ScopedJoinLinkSummary,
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

type ScopedLinkTextResult = { ok: true; linkText: string } | { ok: false; errorCode: string };

export async function createScopedJoinLinkAction(
  spaceId: string,
  options: ScopedJoinLinkOptions,
): Promise<{ ok: true; linkText: string; linkOperationId: string } | { ok: false; errorCode: string }> {
  try {
    const response = await scopedCreateJoinLink(spaceId, options);
    return { ok: true, linkText: response.linkText, linkOperationId: response.linkOperationId };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** The invite dialog's link: no use limit, no approval of its own, a week long. */
export const INVITE_DIALOG_LINK_OPTIONS: ScopedJoinLinkOptions = {
  expiresInMs: 7 * 24 * 60 * 60 * 1000,
  maxUses: null,
  requiresApproval: false,
};

/** A reused invite-dialog link still has at least this long to run. */
const INVITE_DIALOG_LINK_REUSE_MS = 24 * 60 * 60 * 1000;

/**
 * The invite dialog's join link (6e E1): every link is a signed record and a
 * Space keeps at most 64 live, so an own link of the dialog's shape with a
 * day or more left is shown again instead of a new one being made.
 */
export async function inviteDialogJoinLinkAction(
  spaceId: string,
  nowMs: number,
): Promise<ScopedLinkTextResult> {
  try {
    const { links } = await scopedJoinLinks(spaceId);
    const reusable = links.find(
      (link) =>
        link.own &&
        link.admits &&
        link.maxUses === null &&
        !link.requiresApproval &&
        link.expiresAtMs !== null &&
        link.expiresAtMs - nowMs >= INVITE_DIALOG_LINK_REUSE_MS,
    );
    const response =
      reusable === undefined
        ? await scopedCreateJoinLink(spaceId, INVITE_DIALOG_LINK_OPTIONS)
        : await scopedJoinLinkText(spaceId, reusable.linkOperationId);
    return { ok: true, linkText: response.linkText };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function loadScopedJoinLinksAction(
  spaceId: string,
): Promise<{ ok: true; links: ScopedJoinLinkSummary[] } | { ok: false; errorCode: string }> {
  try {
    const { links } = await scopedJoinLinks(spaceId);
    return { ok: true, links };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function loadScopedJoinGuardAction(
  spaceId: string,
): Promise<{ ok: true; guard: ScopedJoinGuardResponse } | { ok: false; errorCode: string }> {
  try {
    return { ok: true, guard: await scopedJoinGuard(spaceId) };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function scopedJoinLinkTextAction(
  spaceId: string,
  linkOperationId: string,
): Promise<ScopedLinkTextResult> {
  try {
    const response = await scopedJoinLinkText(spaceId, linkOperationId);
    return { ok: true, linkText: response.linkText };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function revokeScopedJoinLinkAction(
  spaceId: string,
  linkOperationId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedRevokeJoinLink(spaceId, linkOperationId);
    return { ok: true };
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
