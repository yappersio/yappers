import {
  commandErrorCode,
  type AppSnapshot,
  type ContactSnapshot,
} from "../../bridge/backend";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { withCallLines } from "../calls/callImpact";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";

export interface ConversationProfileProjection {
  accountId: string;
  displayName: string | null;
  about: string | null;
  status: string | null;
  relationship: ContactSnapshot["state"];
}

export function projectConversationProfile(
  contact: ContactSnapshot,
): ConversationProfileProjection {
  return {
    accountId: contact.accountId,
    displayName: contact.profile?.displayName ?? null,
    about: contact.profile?.about ?? null,
    status: contact.profile?.status ?? null,
    relationship: contact.state,
  };
}

/**
 * The block confirmation of a conversation (pure): names the person, says what a block does --
 * and, in `callLines`, the call or the stream it ends -- and blocks through `block` while the
 * dialog stays open, then ends those calls (`endCalls`). The snapshot the block answers must show
 * the person blocked, else the dialog says the block was not confirmed. It closes on its own once
 * the person cannot be blocked from here any more (`isCurrent`).
 */
export function conversationBlockRequest(input: {
  text: MessageCatalog["messages"];
  name: string;
  accountId: string;
  peerAccountId: string;
  callLines: readonly string[];
  isCurrent(): boolean;
  block(): Promise<AppSnapshot>;
  endCalls(): Promise<void>;
}): ConfirmRequest<AppSnapshot> {
  const { text } = input;
  return {
    title: text.blockTitle(input.name),
    description: withCallLines(text.blockDetail, input.callLines),
    details: accountIdentityDetails(input.peerAccountId),
    confirmLabel: text.blockPerson,
    tone: "danger",
    target: { key: `block:${input.peerAccountId}`, isCurrent: input.isCurrent },
    action: async () => {
      try {
        const snapshot = await input.block();
        if (!blockSnapshotMatchesTarget(snapshot, input.accountId, input.peerAccountId)) {
          return { ok: false, message: text.controlFailed("message_control_target_mismatch") };
        }
        await input.endCalls();
        return { ok: true, value: snapshot };
      } catch (error) {
        return { ok: false, message: text.controlFailed(commandErrorCode(error)) };
      }
    },
  };
}

export function blockSnapshotMatchesTarget(
  snapshot: AppSnapshot,
  accountId: string,
  peerAccountId: string,
): boolean {
  if (
    snapshot.account.state !== "ready" ||
    snapshot.account.accountId !== accountId
  ) {
    return false;
  }
  return snapshot.account.contacts.some(
    (contact) =>
      contact.accountId === peerAccountId && contact.state === "blocked",
  );
}
