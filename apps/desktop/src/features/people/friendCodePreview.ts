// Add person's look-up step (R-FRIEND-1): a friend code, short or permanent, is looked up first
// (`resolve_short_code`) and its owner shown -- the name they signed with the code, their avatar
// and their account -- and a request goes out only once the person confirms, naming the account
// the preview showed, so a code that by then leads elsewhere is refused (`code_target_changed`).
// A long friend invite carries its owner's signed card and goes out as before. Pure.

import type { ResolvedShortCode } from "../../bridge/shortCodesBridge";
import { parseOpenIntent } from "../../app/open-intents/parseOpenIntent";
import { PERMANENT_CODE_PREFIX, type InviteInput } from "../shortCodes/shortCode";

/** Who a looked-up friend code stands for, as the preview shows them. */
export interface FriendCodePreview {
  /** The code as looked up: the short code in its displayed form, or the permanent code. */
  code: string;
  accountId: string;
  displayName: string | null;
}

export type FriendCodeLookup =
  | { kind: "preview"; preview: FriendCodePreview }
  | { kind: "refused"; errorCode: string };

/** The code Add person looks up before it sends anything; null for a long invite. */
export function friendCodeToLookUp(input: InviteInput): string | null {
  if (input.kind === "code") return input.code;
  if (input.kind === "long" && input.text.startsWith(PERMANENT_CODE_PREFIX)) return input.text;
  return null;
}

/** A pasted app invite link uses the same validated payload as a native open intent. */
export function friendRequestInviteText(text: string): string {
  const parsed = parseOpenIntent(text);
  return parsed.ok && parsed.intent.kind === "add-friend" ? parsed.intent.invite : text;
}

/**
 * What the look-up of `code` shows: its owner for a friend code, else `code_wrong_kind` (a Space
 * code), as the field's own failure; and `own_friend_code` for the person's own code.
 */
export function friendCodeLookup(
  code: string,
  resolved: ResolvedShortCode,
  ownAccountId: string,
): FriendCodeLookup {
  if (resolved.kind !== "friend") return { kind: "refused", errorCode: "code_wrong_kind" };
  if (resolved.accountId === ownAccountId) return { kind: "refused", errorCode: "own_friend_code" };
  return {
    kind: "preview",
    preview: { code, accountId: resolved.accountId, displayName: resolved.displayName },
  };
}

/** Whether `preview` was made of what the field now holds, so Send request may use it. */
export function previewStillShown(preview: FriendCodePreview | null, input: InviteInput): boolean {
  return preview !== null && friendCodeToLookUp(input) === preview.code;
}

/** The account's short fingerprint the preview shows beside the name: its first 8 hex digits. */
export function accountFingerprint(accountId: string): string {
  return `${accountId.slice(0, 4)} ${accountId.slice(4, 8)}`.toUpperCase();
}
