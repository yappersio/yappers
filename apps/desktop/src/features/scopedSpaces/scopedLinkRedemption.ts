// Routes pasted link text, or a typed Space code (plan slice FF1,
// `join_space_by_code`), to the right redeem command and normalizes the
// outcomes into one result shape (ADR 0055 plan slice S7b2c, brief item
// 2's "for anyone" join-with-a-link flow). An invite link
// (`scopedRedeemInviteLink`) always joins outright; a join link
// (`scopedRedeemJoinLink`) either joins outright, leaves a pending request
// under an approval policy, or is queued while no member answers (#165) --
// `ScopedRedeemJoinLinkResponse`'s own three outcomes, folded here into the
// same `"joined" | "requestPending" | "queued"` shape an invite redemption
// also produces, so the one dialog that calls this can render both link
// kinds identically.
//
// `SCOPED_INVITE_LINK_PREFIX`/`SCOPED_JOIN_LINK_PREFIX` duplicate
// `scopedInvitesBridge.ts`'s/`scopedJoinBridge.ts`'s own private (unexported)
// constants of the same name: this module cannot import them (the brief
// forbids editing `src/bridge/` to export them), and each already documents
// itself as `hub_app`'s own wire prefix, so re-stating the literal here is
// the same small, cited duplication those two bridge modules already accept
// for each other's prefix in their own top-of-file doc comments.
//
// A Space code joins the way its link would: the link's own policy decides
// between "joined" and "requestPending", so it folds into the same shape.
// Code-like text of the wrong length is refused as `code_malformed` without
// a call (`parseInviteInput`). A code joins only the Space its preview
// showed (R-FRIEND-1): it names that Space, and without one it is refused
// `code_target_changed` without a call. The join dialog itself redeems the
// link its preview resolved, so a code is never resolved twice there.
//
// Unrecognized text never reaches either bridge call -- the brief's "Link
// text is hostile input: validate with the bridge's validators before
// invoking" means picking the right validator, not skipping validation, so
// this classifies by prefix first and only then lets that command's own
// `assertPrefixedLinkText` run its full shape check.

import { scopedRedeemInviteLink } from "../../bridge/scopedInvitesBridge";
import { scopedRedeemJoinLink } from "../../bridge/scopedJoinBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { joinSpaceByCode } from "../../bridge/shortCodesBridge";
import { parseInviteInput } from "../shortCodes/shortCode";

/** `hub_app::SCOPED_INVITE_LINK_PREFIX` -- see this file's own top doc. */
const SCOPED_INVITE_LINK_PREFIX = "yapinvite1:";
/** `hub_app::SCOPED_JOIN_LINK_PREFIX` -- see this file's own top doc. */
const SCOPED_JOIN_LINK_PREFIX = "yapjoin1:";

export type ScopedLinkRedemptionResult =
  | { outcome: "joined"; spaceId: string }
  | { outcome: "requestPending"; spaceId: string }
  | { outcome: "queued"; spaceId: string }
  | { outcome: "error"; errorCode: string };

/**
 * Redeems a Space code or either link kind, chosen by its own prefix;
 * `displayName` and `note` are only meaningful for a join-link or code
 * redemption (an approval request's own name and note, shown to whoever
 * decides it) and are ignored for an invite link, matching
 * `scopedRedeemInviteLink`'s own single-argument signature.
 */
export async function redeemScopedLinkText(
  linkText: string,
  displayName: string | null,
  note: string | null,
  expectedSpaceId: string | null = null,
): Promise<ScopedLinkRedemptionResult> {
  const input = parseInviteInput(linkText);
  if (input.kind === "malformed") return { outcome: "error", errorCode: "code_malformed" };
  // A `yapp.contact/#` link was already stripped to the raw code it carries.
  const text = input.kind === "long" ? input.text : linkText.trim();
  try {
    if (input.kind === "code") {
      if (expectedSpaceId === null) return { outcome: "error", errorCode: "code_target_changed" };
      return await joinSpaceByCode(input.code, displayName, note, expectedSpaceId);
    }
    if (text.startsWith(SCOPED_INVITE_LINK_PREFIX)) {
      const response = await scopedRedeemInviteLink(text);
      return { outcome: "joined", spaceId: response.spaceId };
    }
    if (text.startsWith(SCOPED_JOIN_LINK_PREFIX)) {
      const response = await scopedRedeemJoinLink(text, displayName, note);
      return { outcome: response.outcome, spaceId: response.spaceId };
    }
    return { outcome: "error", errorCode: "scoped_invalid_input" };
  } catch (error) {
    return { outcome: "error", errorCode: commandErrorCode(error) };
  }
}
