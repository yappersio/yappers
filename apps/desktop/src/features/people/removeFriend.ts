// Remove friend (THEME2, decision 2026-09-28): ending a friendship from People
// (an accepted contact's More and context menus) and from a Space member's
// menu for a friend. The backend ends it on both sides (`remove_friend`);
// either person may send a new request later, which the confirmation says
// before anything runs. The confirmation runs the command while it stays
// open, hands the returned snapshot on (the lists refresh from it), and
// shows a refusal in its feedback line. A friend the reader is in a call with
// is named in the question, and the call ends with the friendship
// (`callImpact.ts`).

import { uiSound } from "../../app/sounds/uiSounds";
import { commandErrorCode, removeFriend, type AppSnapshot } from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { endPersonCallsAfter, withCallLines } from "../calls/callImpact";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";

type PeopleText = MessageCatalog["people"];

/** The words a refusal shows in the confirmation's feedback line (People's own error copy). */
export function removeFriendErrorMessage(code: string, text: PeopleText): string {
  return code === "contact_not_friend" ? text.removeFriendNotFriend : text.error(code);
}

/**
 * Ends the friendship and hands the fresh snapshot to `onSnapshot`, then ends the call the reader
 * has with the friend; a refusal becomes its message.
 */
export async function runRemoveFriend(
  peerAccountId: string,
  onSnapshot: (snapshot: AppSnapshot) => void,
  text: PeopleText,
): Promise<ConfirmActionResult<void>> {
  try {
    onSnapshot(await removeFriend(peerAccountId));
  } catch (error) {
    return { ok: false, message: removeFriendErrorMessage(commandErrorCode(error), text) };
  }
  uiSound("deleted");
  await endPersonCallsAfter(peerAccountId, false);
  return { ok: true };
}

/** Whether the canonical snapshot still holds `peerAccountId` as an accepted friend. */
export function isContactFriend(peerAccountId: string): boolean {
  const state = canonicalStore.getState().loadState;
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready") return false;
  return state.snapshot.account.contacts.some(
    (contact) => contact.accountId === peerAccountId && contact.state === "accepted",
  );
}

/**
 * The confirmation (pure): "Remove X?", what follows (no friendship on either
 * side; either may send a new request), danger, running `run` while it stays
 * open. It closes on its own when the person stops being a friend meanwhile
 * (`isCurrent`), for example when the other side removed the friendship first.
 * `callLines` add what else it ends: the reader's call with the friend.
 */
export function removeFriendRequest(
  peerAccountId: string,
  name: string,
  text: PeopleText,
  run: () => Promise<ConfirmActionResult<void>>,
  isCurrent: () => boolean,
  callLines: readonly string[] = [],
): ConfirmRequest {
  return {
    title: text.removeFriendTitle(name),
    description: withCallLines(text.removeFriendDetail, callLines),
    details: accountIdentityDetails(peerAccountId),
    confirmLabel: text.removeFriend,
    tone: "danger",
    action: () => run(),
    target: {
      key: `remove-friend:${peerAccountId}`,
      isCurrent,
      invalidatedMessage: text.removeFriendNotFriend,
    },
  };
}
