// A Space member's person actions for every reader (decision, 2026-09-28,
// Discord-like): Message a friend, Add friend when there is no friendship
// and no request pending, and Block, or Unblock once blocked. They sit in
// every other member's row menu (More and the context menu), before the
// owner's and moderators' actions, which stay gated as they were.
//
// Block and Unblock go through the contact commands by account id
// (`blockContact`, `unblockContact`, plan slice S40c), each behind its
// confirmation: any member can be blocked, a friendship ends with it, and
// the other side is never told; no count refuses a block (P-NO-CAPS D2).
// Unblocking someone who was no contact removes the entry again. Add friend sends the request at once (plan slice FF1,
// `request_friend_from_space`): the backend reaches the member through the
// friend code on its member card, and the receiver sees an ordinary
// request. While it is on its way the item says so and cannot be chosen
// again; a refusal (no friend code on the card, the network) shows in the
// members panel until dismissed, and a sent request is announced. A request
// that waits on this device or on the member says so with the People dialog's
// own queued/retry-later notice (`friendRequestNotice`).
//
// A member the reader is in a call with -- a DM call, or a stream they watch --
// is named in the question, and the call ends with the block (or with the
// friendship; `callImpact.ts`).

import { useCallback, useState } from "react";
import { useNavigate } from "react-router";

import { executeMessagesContactIntent } from "../../app/targets/messagesContactHandoff";
import { blockContact, commandErrorCode, type AppSnapshot, type ContactSnapshot } from "../../bridge/backend";
import { requestFriendFromSpace } from "../../bridge/shortCodesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import type { MessageCatalog } from "../../i18n/types";
import type { ConfirmActionResult, ConfirmRequest } from "../../shared/ui/overlay/confirmQueue";
import { toast } from "../../shared/ui/overlay/toast";
import { useConfirm } from "../../shared/ui/overlay/useConfirm";
import { announceMessage } from "../../shared/ui/primitive/liveAnnouncer";
import { endPersonCallsAfter, personCallLinesNow, withCallLines } from "../calls/callImpact";
import { accountIdentityDetails } from "../../shared/ui/identity/AccountIdentity";
import { deriveFriendRequestOutcome, FRIEND_REQUEST_NOTICE_MS, friendRequestNotice } from "../people/friendRequestSession";
import { isContactFriend, removeFriendRequest, runRemoveFriend } from "../people/removeFriend";
import { isContactBlocked, runUnblockContact, unblockContactRequest } from "../people/unblockContact";

export type MemberRelationAction = "message" | "addFriend" | "removeFriend" | "block" | "unblock";

/** The reader's standing with an account: its contact state, or null when it is no contact. */
export type MemberRelation = ContactSnapshot["state"] | null;

/**
 * What another member's menu offers the reader for that person (pure), in
 * menu order: Message and Remove friend for a friend; Add friend when there
 * is no friendship and no request pending (none, or one the reader ignored);
 * then Block, or Unblock for someone blocked (who gets nothing else).
 */
export function memberRelationActions(relation: MemberRelation): MemberRelationAction[] {
  switch (relation) {
    case "accepted":
      return ["message", "removeFriend", "block"];
    case "restoring":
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

/**
 * The block confirmation (pure): names the person, says what a block does -- and, in `callLines`,
 * the reader's call with them that it ends -- danger, runs `run`.
 */
export function blockMemberRequest(
  accountId: string,
  name: string,
  text: PeopleText,
  run: () => Promise<ConfirmActionResult<void>>,
  callLines: readonly string[] = [],
): ConfirmRequest {
  return {
    title: text.blockMemberTitle(name),
    description: withCallLines(text.blockMemberDetail, callLines),
    details: accountIdentityDetails(accountId),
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

/**
 * Blocks `accountId` and hands the fresh snapshot on, then ends the calls the reader has with them;
 * a refusal becomes its message.
 */
export async function runBlockMember(
  accountId: string,
  onSnapshot: (snapshot: AppSnapshot) => void,
  text: PeopleText,
): Promise<ConfirmActionResult<void>> {
  try {
    onSnapshot(await blockContact(accountId));
  } catch (error) {
    return { ok: false, message: text.error(commandErrorCode(error)) };
  }
  await endPersonCallsAfter(accountId, true);
  return { ok: true };
}

/** What a member friend request left behind: a refusal, or the delivery path's own notice. */
export interface MemberFriendRequestResult {
  errorCode: string | null;
  /** "queued" or "retry_later", exactly as the People dialog says it; null when it went out. */
  notice: "queued" | "retry_later" | null;
}

/**
 * Sends a friend request to a Space member through the friend code on its
 * card, as `displayName` (the reader's profile name; none refuses it as
 * `profile_required_for_friend_request`), and hands the fresh snapshot on.
 * Resolves to the refusal's error code, else null, with the delivery path's
 * own notice when the request waits on this device or on the friend
 * (`friendRequestNotice`, as People's own request says it).
 */
export async function runMemberFriendRequest(
  spaceId: string,
  accountId: string,
  displayName: string | null,
  onSnapshot: (snapshot: AppSnapshot) => void,
): Promise<MemberFriendRequestResult> {
  if (displayName === null || displayName.trim() === "") {
    return { errorCode: "profile_required_for_friend_request", notice: null };
  }
  try {
    const response = await requestFriendFromSpace(spaceId, accountId, displayName);
    onSnapshot(response.snapshot);
    return {
      errorCode: null,
      notice: friendRequestNotice(deriveFriendRequestOutcome(response)),
    };
  } catch (error) {
    return { errorCode: commandErrorCode(error), notice: null };
  }
}

/** A friend request from the member list that the backend refused. */
export interface MemberFriendRequestFailure {
  accountId: string;
  name: string;
  errorCode: string;
}

const NO_REQUESTS: ReadonlySet<string> = new Set();

/**
 * Every reader's person actions on the members of `spaceId`, for the
 * reader `localAccountId` named `localName`: `onRelation` runs one; Add
 * friend's requests on their way (`sending`) and its last refusal
 * (`failure`, until `dismissFailure` or the next request).
 */
export function useMemberRelation(
  localAccountId: string,
  spaceId: string,
  localName: string | null,
  onSnapshot: (snapshot: AppSnapshot) => void,
): {
  onRelation(action: MemberRelationAction, accountId: string, name: string): void;
  sending: ReadonlySet<string>;
  failure: MemberFriendRequestFailure | null;
  dismissFailure(): void;
} {
  const { messages } = useI18n();
  const confirm = useConfirm();
  const navigate = useNavigate();
  const text = messages.people;
  const sentText = messages.shortCodes.memberRequestSent;
  const [sending, setSending] = useState<ReadonlySet<string>>(NO_REQUESTS);
  const [failure, setFailure] = useState<MemberFriendRequestFailure | null>(null);
  const addFriend = useCallback(
    (accountId: string, name: string) => {
      setFailure(null);
      setSending((current) => new Set(current).add(accountId));
      void runMemberFriendRequest(spaceId, accountId, localName, onSnapshot).then((result) => {
        setSending((current) => {
          const next = new Set(current);
          next.delete(accountId);
          return next;
        });
        if (result.errorCode !== null) {
          setFailure({ accountId, name, errorCode: result.errorCode });
        } else if (result.notice !== null) {
          const copy = messages.people.requestNotice[result.notice];
          toast.show({
            tone: "warning", title: copy.title, description: copy.detail,
            duration: FRIEND_REQUEST_NOTICE_MS, owner: "friend-request",
          });
        } else {
          announceMessage(sentText(name));
        }
      });
    },
    [localName, messages.people.requestNotice, onSnapshot, sentText, spaceId],
  );
  const onRelation = useCallback(
    (action: MemberRelationAction, accountId: string, name: string) => {
      switch (action) {
        case "message":
          executeMessagesContactIntent(localAccountId, accountId, navigate);
          return;
        case "addFriend":
          if (!sending.has(accountId)) addFriend(accountId, name);
          return;
        case "removeFriend":
          void confirm(
            removeFriendRequest(
              accountId,
              name,
              text,
              () => runRemoveFriend(accountId, onSnapshot, text),
              () => isContactFriend(accountId),
              personCallLinesNow(messages.calls, name, accountId, false),
            ),
          );
          return;
        case "block":
          void confirm(
            blockMemberRequest(
              accountId,
              name,
              text,
              () => runBlockMember(accountId, onSnapshot, text),
              personCallLinesNow(messages.calls, name, accountId, true),
            ),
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
    [addFriend, confirm, localAccountId, messages.calls, navigate, onSnapshot, sending, text],
  );
  const dismissFailure = useCallback(() => setFailure(null), []);
  return { onRelation, sending, failure, dismissFailure };
}
