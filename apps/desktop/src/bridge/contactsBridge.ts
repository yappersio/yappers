import { invoke } from "@tauri-apps/api/core";
import type { AppSnapshot } from "./backend";

export interface ContactSnapshot {
  accountId: string;
  state: "pending" | "ignored" | "accepted" | "blocked";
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
  revision: number | null;
}

export interface FriendControlResponse {
  snapshot: AppSnapshot;
  requestId: string;
  deliveryId: string | null;
  packetId: string | null;
  deliveryPath: "direct_receipt" | "mailbox_submitted" | "deferred" | "retry_later";
  receiptVerified: boolean;
  outboxPending: boolean;
  localFriendInvitePrepared: boolean;
  deliveryStateDegraded: boolean;
  networkRefreshFailed: boolean;
}

export function prepareFriendInvite(): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("prepare_friend_invite");
}

export function requestFriend(
  friendInvite: string,
  displayName: string,
): Promise<FriendControlResponse> {
  return invoke<FriendControlResponse>("request_friend", {
    friendInvite,
    displayName,
  });
}

export function acceptContact(
  requestId: string,
): Promise<FriendControlResponse> {
  return invoke<FriendControlResponse>("accept_contact", { requestId });
}

export function ignoreContact(
  peerAccountId: string,
  requestId: string,
): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("ignore_contact", { peerAccountId, requestId });
}

export function blockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("block_contact", { peerAccountId });
}

/**
 * Lifts the local account's block of a contact (plan slice S40b). No friendship comes back: the
 * contact is gone, and either side may send a new request. Refused with `contact_not_blocked` when
 * the contact is not blocked.
 */
export function unblockContact(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("unblock_contact", { peerAccountId });
}

/**
 * Ends the friendship with an accepted contact on both sides (THEME2, owner 2026-09-28). Nothing
 * is blocked: either side may send a new request later. Refused with `contact_not_friend` when the
 * contact is not an accepted friend; otherwise with block's error codes.
 */
export function removeFriend(peerAccountId: string): Promise<AppSnapshot> {
  return invoke<AppSnapshot>("remove_friend", { peerAccountId });
}
