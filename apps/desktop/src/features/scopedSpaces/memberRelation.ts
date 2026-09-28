// A Space member's person actions for every reader (owner, 2026-09-28,
// Discord-like): Message a friend, Add friend when there is no friendship
// and no request pending, and Block, or Unblock once blocked. They sit in
// every other member's row menu (More and the context menu), before the
// owner's and moderators' actions, which stay gated as they were.
//
// Block and Unblock go through the contact commands by account id
// (`blockContact`, `unblockContact`, plan slice S40c), each behind its
// confirmation: any member can be blocked, a friendship ends with it, and
// the other side is never told; a full contact list refuses a new block
// (`contact_capacity`). Unblocking someone who was no contact removes the
// entry again. Add
// friend opens Add person: a friend request needs the person's friend
// invite, which a Space member does not share.

import { useCallback } from "react";
import { useNavigate } from "react-router";

import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import { blockContact, commandErrorCode, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { useUtilityStore } from "../../state/utility/utilityStore";
import { isContactBlocked, runUnblockContact, unblockContactRequest } from "../people/unblockContact";

export type MemberRelationAction = "message" | "addFriend" | "block" | "unblock";

/** The reader's standing with an account: its contact state, or null when it is no contact. */
export type MemberRelation = ContactSnapshot["state"] | null;

/**
 * What another member's menu offers the reader for that person (pure), in
 * menu order: Message for a friend; Add friend when there is no friendship
 * and no request pending (none, or one the reader ignored); then Block, or
 * Unblock for someone blocked (who gets nothing else).
 */
export function memberRelationActions(relation: MemberRelation): MemberRelationAction[] {
  switch (relation) {
    case "accepted":
      return ["message", "block"];
    case "pending":
      return ["block"];
    case "blocked":
      return ["unblock"];
    case "ignored":
    case null:
      return ["addFriend", "block"];
  }
}

type PeopleText = MessageCatalog["people"];

/** The block confirmation (pure): names the person, says what a block does, danger, runs `run`. */
export function blockMemberRequest(
  accountId: string,
  name: string,
  text: PeopleText,
  run: () => Promise<ConfirmActionResult<void>>,
): ConfirmRequest {
  return {
    title: text.blockMemberTitle(name),
    description: text.blockMemberDetail,
    confirmLabel: text.block,
    tone: "danger",
    action: () => run(),
    target: {
      key: `block:${accountId}`,
      isCurrent: () => !isContactBlocked(accountId),
      invalidatedMessage: text.blockMemberAlready,
    },
  };
}

/** Blocks `accountId` and hands the fresh snapshot on; a refusal becomes its message. */
export async function runBlockMember(
  accountId: string,
  onSnapshot: (snapshot: AppSnapshot) => void,
  text: PeopleText,
): Promise<ConfirmActionResult<void>> {
  try {
    onSnapshot(await blockContact(accountId));
    return { ok: true };
  } catch (error) {
    return { ok: false, message: text.error(commandErrorCode(error)) };
  }
}

/** Runs one of a member's person actions for the reader `localAccountId`. */
export function useMemberRelation(
  localAccountId: string,
  onSnapshot: (snapshot: AppSnapshot) => void,
): (action: MemberRelationAction, accountId: string, name: string) => void {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const navigate = useNavigate();
  const openModal = useUtilityStore((state) => state.openModal);
  const text = messages.people;
  return useCallback(
    (action: MemberRelationAction, accountId: string, name: string) => {
      switch (action) {
        case "message":
          executeMessagesContactIntent(localAccountId, accountId, navigate);
          return;
        case "addFriend":
          void openModal({
            kind: "friend-request",
            target: { accountId: localAccountId },
            origin: "add-person-trigger",
          });
          return;
        case "block":
          void confirm(
            blockMemberRequest(accountId, name, text, () => runBlockMember(accountId, onSnapshot, text)),
          );
          return;
        case "unblock":
          void confirm(
            unblockContactRequest(
              accountId,
              name,
              text,
              () => runUnblockContact(accountId, onSnapshot, text),
              () => isContactBlocked(accountId),
            ),
          );
      }
    },
    [confirm, localAccountId, navigate, onSnapshot, openModal, text],
  );
}
