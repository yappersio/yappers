// Unblock (plan slice S40b, design-system 10.11): lifting the local
// account's block of a contact from People > Blocked, the person's context
// and More menus, and the person card. No friendship comes back: the contact
// is gone and either side may send a new request, which the confirmation
// says before anything runs. The confirmation runs the command while it
// stays open, hands the returned snapshot on (the lists refresh from it),
// and shows a refusal in its feedback line.

import { commandErrorCode, unblockContact, type AppSnapshot } from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";

type PeopleText = MessageCatalog["people"];

/** The words an unblock refusal shows in the confirmation's feedback line (People's own error copy). */
export function unblockErrorMessage(code: string, text: PeopleText): string {
  return code === "contact_not_blocked" ? text.unblockNotBlocked : text.error(code);
}

/** Lifts the block and hands the fresh snapshot to `onSnapshot`; a refusal becomes its message. */
export async function runUnblockContact(
  peerAccountId: string,
  onSnapshot: (snapshot: AppSnapshot) => void,
  text: PeopleText,
): Promise<ConfirmActionResult<void>> {
  try {
    onSnapshot(await unblockContact(peerAccountId));
    return { ok: true };
  } catch (error) {
    return { ok: false, message: unblockErrorMessage(commandErrorCode(error), text) };
  }
}

/** Whether the canonical snapshot still holds `peerAccountId` as a blocked contact. */
export function isContactBlocked(peerAccountId: string): boolean {
  const state = canonicalStore.getState().loadState;
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready") return false;
  return state.snapshot.account.contacts.some(
    (contact) => contact.accountId === peerAccountId && contact.state === "blocked",
  );
}

/**
 * The unblock confirmation (pure): "Unblock X?", what follows (no
 * friendship; a new request is possible), neutral, running `run` while it
 * stays open. It closes on its own when the person stops being blocked
 * meanwhile (`isCurrent`).
 */
export function unblockContactRequest(
  peerAccountId: string,
  name: string,
  text: PeopleText,
  run: () => Promise<ConfirmActionResult<void>>,
  isCurrent: () => boolean,
): ConfirmRequest {
  return {
    title: text.unblockTitle(name),
    description: text.unblockDetail,
    details: accountIdentityDetails(peerAccountId),
    confirmLabel: text.unblock,
    tone: "neutral",
    action: () => run(),
    target: { key: `unblock:${peerAccountId}`, isCurrent, invalidatedMessage: text.unblockNotBlocked },
  };
}
