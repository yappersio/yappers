import { parseAppSnapshot } from "./snapshotDto";
import {
  assertBoolean, assertClosedValue, assertOptionalScopedId, assertShortId, exactKeys, record,
} from "./scopedValidation";
import { invoke } from "@tauri-apps/api/core";
import type { AppSnapshot } from "./backend";

export interface ContactSnapshot {
  accountId: string;
  state: "pending" | "ignored" | "accepted" | "blocked" | "restoring";
  requestId: string | null;
  profile: ContactProfileSnapshot | null;
  canAccept: boolean;
  canIgnore: boolean;
  canBlock: boolean;
}

export interface ContactProfileSnapshot {
  displayName: string;
  about: string | null;
  status: string | null;
  hasAvatar: boolean;
  /** R4-C-02: the card photo's hash (hex); `null` without one and for a request's preview. */
  photoHash: string | null;
  /** C25: the built-in backdrop key the contact's signed card names as its banner. */
  banner: string | null;
  /** The contact's signed card declares the account automated (a bot): a BOT badge by its name. */
  automated: boolean;
  /** The contact's signed card declares the bot AI-operated: an AI badge by the BOT badge. */
  aiOperated?: boolean;
  revision: number | null;
  /** Whether the signed card says this friend accepts pokes; absent means off. */
  acceptsPokes?: boolean;
}

export interface FriendControlResponse {
  snapshot: AppSnapshot;
  requestId: string;
  deliveryId: string | null;
  packetId: string | null;
  deliveryPath:
    | "direct_receipt" | "direct_delivered" | "mailbox_submitted" | "deferred" | "direct_only"
    | "retry_later";
  receiptVerified: boolean;
  outboxPending: boolean;
  localFriendInvitePrepared: boolean;
  deliveryStateDegraded: boolean;
  networkRefreshFailed: boolean;
}

export function prepareFriendInvite(): Promise<AppSnapshot> {
  return invoke<unknown>("prepare_friend_invite").then(parseAppSnapshot);
}

export function requestFriend(
  friendInvite: string,
  displayName: string,
): Promise<FriendControlResponse> {
  return invoke<unknown>("request_friend", { friendInvite, displayName })
    .then(parseFriendControlResponse);
}

export function acceptContact(
  requestId: string,
): Promise<FriendControlResponse> {
  return invoke<unknown>("accept_contact", { requestId }).then(parseFriendControlResponse);
}

export function ignoreContact(
  peerAccountId: string,
  requestId: string,
): Promise<AppSnapshot> {
  return invoke<unknown>("ignore_contact", { peerAccountId, requestId }).then(parseAppSnapshot);
}

export function blockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<unknown>("block_contact", { peerAccountId }).then(parseAppSnapshot);
}

/**
 * Lifts the local account's block of a contact (plan slice S40b). No friendship comes back: the
 * contact is gone, and either side may send a new request. Refused with `contact_not_blocked` when
 * the contact is not blocked.
 */
export function unblockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<unknown>("unblock_contact", { peerAccountId }).then(parseAppSnapshot);
}

/**
 * Ends the friendship with an accepted contact on both sides (THEME2, decision 2026-09-28). Nothing
 * is blocked: either side may send a new request later. Refused with `contact_not_friend` when the
 * contact is not an accepted friend; otherwise with block's error codes.
 */
export function removeFriend(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<unknown>("remove_friend", { peerAccountId }).then(parseAppSnapshot);
}

export function parseFriendControlResponse(value: unknown): FriendControlResponse {
  const response = record(value, "Friend control response");
  exactKeys(response, ["snapshot", "requestId", "deliveryId", "packetId", "deliveryPath",
    "receiptVerified", "outboxPending", "localFriendInvitePrepared", "deliveryStateDegraded",
    "networkRefreshFailed"], "Friend control response");
  const snapshot = parseAppSnapshot(response.snapshot);
  // A request carries no delivery or packet id; only a decision (accept, ignore) has them.
  assertShortId(response.requestId, "requestId");
  if (response.deliveryId !== null) assertShortId(response.deliveryId, "deliveryId");
  assertOptionalScopedId(response.packetId, "Friend packet");
  assertClosedValue(response.deliveryPath,
    ["direct_receipt", "direct_delivered", "mailbox_submitted", "deferred", "direct_only", "retry_later"],
    "Friend delivery path");
  for (const key of ["receiptVerified", "outboxPending", "localFriendInvitePrepared",
    "deliveryStateDegraded", "networkRefreshFailed"]) assertBoolean(response[key], key);
  return { ...response, snapshot } as unknown as FriendControlResponse;
}
