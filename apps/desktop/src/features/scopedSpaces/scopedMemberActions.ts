// Mutation orchestration for targeted invites and link redemption (ADR 0055
// plan slice S7b2c, brief items 1-2). `scopedCreateInviteLink`/
// `scopedCancelInvite` have nothing to refetch afterward -- an invite link
// is not part of any cached query entry (there is no "list this Space's
// outstanding invites" command; the UI only ever holds the one link the
// owner just created, in local component state) -- so these two are thin
// error-normalizing wrappers, matching `scopedSpaceActions.ts`'s own
// `ScopedActionResult` shape without needing that file's store/refetch
// machinery.

import { scopedCancelInvite, scopedCreateInviteLink } from "../../bridge/scopedInvitesBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { uiSound } from "../../app/sounds/uiSounds";

import { redeemScopedLinkText, type ScopedLinkRedemptionResult } from "./scopedLinkRedemption";
import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceList } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export type ScopedCreateInviteResult =
  | { ok: true; linkText: string; inviteOperationId: string }
  | { ok: false; errorCode: string };

export async function createScopedInviteAction(
  spaceId: string,
  targetAccountId: string,
): Promise<ScopedCreateInviteResult> {
  try {
    const response = await scopedCreateInviteLink(spaceId, targetAccountId);
    uiSound("created");
    return { ok: true, linkText: response.linkText, inviteOperationId: response.inviteOperationId };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function cancelScopedInviteAction(
  spaceId: string,
  inviteOperationId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedCancelInvite(spaceId, inviteOperationId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Redeems a pasted invite or join link; only a "joined" outcome changes this account's own membership, so only that outcome refreshes the Space list (a "requestPending" outcome leaves nothing locally joined yet to show). */
export async function redeemScopedLinkAction(
  store: ScopedSpaceQueryStore,
  linkText: string,
  displayName: string | null,
  note: string | null,
  current: () => boolean = () => true,
  /** For a Space code: the Space its lookup or preview named (R-FRIEND-1). */
  expectedSpaceId: string | null = null,
): Promise<ScopedLinkRedemptionResult> {
  const result = await redeemScopedLinkText(linkText, displayName, note, expectedSpaceId);
  if (result.outcome === "joined" && current()) {
    await fetchScopedSpaceList(store);
  }
  return result;
}
