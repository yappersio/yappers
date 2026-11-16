// Remove an ignored friend request (test round 2026-11-05 #62): People > Ignored lists the
// requests the person set aside; Remove deletes one from the list after a confirmation. It changes
// nothing else: the sender may send a new request later, which the confirmation says.

import { commandErrorCode, type AppSnapshot } from "../../bridge/backend";
import { removeIgnoredRequest } from "../../bridge/ignoredRequestsBridge";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { canonicalStore } from "../../state/canonical/canonicalStore";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";

type PeopleText = MessageCatalog["people"];

/** Whether the canonical snapshot still holds `peerAccountId` as an ignored request. */
export function isRequestIgnored(peerAccountId: string): boolean {
  const state = canonicalStore.getState().loadState;
  if (state.kind !== "ready" || state.snapshot.account.state !== "ready") return false;
  return state.snapshot.account.contacts.some(
    (contact) => contact.accountId === peerAccountId && contact.state === "ignored",
  );
}

/** The confirmation (pure): deletes the request while it stays open and hands the snapshot on. */
export function removeIgnoredRequestConfirm(
  peerAccountId: string,
  requestId: string | null,
  name: string,
  text: PeopleText,
  onSnapshot: (snapshot: AppSnapshot) => void,
): ConfirmRequest {
  const run = async (): Promise<ConfirmActionResult<void>> => {
    try {
      onSnapshot(await removeIgnoredRequest(peerAccountId, requestId));
      return { ok: true };
    } catch (error) {
      return { ok: false, message: text.error(commandErrorCode(error)) };
    }
  };
  return {
    title: text.removeIgnoredTitle,
    description: text.removeIgnoredDetail(name),
    details: accountIdentityDetails(peerAccountId),
    confirmLabel: text.removeIgnored,
    tone: "danger",
    action: run,
    target: { key: `remove-ignored:${peerAccountId}`, isCurrent: () => isRequestIgnored(peerAccountId), invalidatedMessage: text.removeIgnoredGone },
  };
}
