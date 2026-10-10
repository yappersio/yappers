import type { ContactSnapshot } from "../../../bridge/backend";
import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

export const peopleMessages = {
  title: "People",
  addFriend: "Add person",
  friendInvite: "Friend invite",
  prepareFriendInvite: "Retry friend invite",
  friendInviteUnavailable: "The friend invite couldn't be prepared.",
  friendInvitePreparing: "Preparing friend invite…",
  showFriendInviteQr: "Show friend invite QR",
  friendInviteQr: "Friend invite QR",
  friendInviteQrDetail:
    "Share this QR only with the person you want to connect with.",
  search: "Search people",
  searchResults: "People search results",
  searchResultCount: (count: number) =>
    `${count} ${count === 1 ? "result" : "results"}`,
  actions: "Actions",
  addUsingFriendInvite: "Add with this invite",
  pending: "Pending",
  accepted: "Friends",
  incomingRequestCount: (count: number) => `${count} incoming ${count === 1 ? "request" : "requests"}`,
  ignored: "Ignored",
  blocked: "Blocked",
  accept: "Accept",
  ignore: "Ignore",
  block: "Block",
  blockEllipsis: "Block…",
  message: "Message",
  messagePerson: (name: string) => `Message ${name}`,
  acceptPerson: (name: string) => `Accept ${name}`,
  blockPerson: (name: string) => `Block ${name}`,
  moreActions: (name: string) => `More actions for ${name}`,
  blockContactTitle: "Block person",
  blockContactDetail: (name: string) =>
    `Block ${name}? Future contact requests and messages from this person will be rejected.`,
  blockContactBoundary:
    "This does not erase retained local message history.",
  unblock: "Unblock",
  blockMemberTitle: (name: string) => `Block ${name}?`,
  blockMemberDetail:
    "Their messages collapse, you won't hear them in voice, and their requests are refused. A friendship ends. They aren't told. You can unblock them in People.",
  blockMemberAlready: "This person is already blocked.",
  unblockPerson: (name: string) => `Unblock ${name}`,
  unblockTitle: (name: string) => `Unblock ${name}?`,
  unblockDetail: "You won't be friends again; you can send a new request.",
  unblockNotBlocked: "This person isn't blocked anymore.",
  removeFriend: "Remove friend",
  removeFriendTitle: (name: string) => `Remove ${name}?`,
  removeFriendDetail:
    "You will no longer be friends on either side. Either of you can send a new request later.",
  removeFriendNotFriend: "This person isn't your friend anymore.",
  dismissOutcome: "Dismiss",
  relationshipError: (code: string) =>
    platformVaultErrorMessage(code) ?? "This action could not be completed.",
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "No friends yet",
  emptyAcceptedDetail: "Share your friend code, or add someone with theirs.",
  emptyPendingTitle: "No requests",
  emptyPendingDetail: "Friend requests you send or get wait here.",
  emptyIgnoredTitle: "Nobody ignored",
  emptyIgnoredDetail: "Requests you ignore wait here, out of the way.",
  emptyBlockedTitle: "Nobody blocked",
  emptyBlockedDetail: "People you block can't message you or send requests.",
  noSearchResults: "No matching people in this group.",
  profileRequiredForRequest:
    "Set an account profile before sending a friend request.",
  requestPending: "Submitting durable friend request",
  requestPendingDetail:
    "The attempt may queue even when the network service is not ready.",
  requestFailed: "Friend request attempt failed",
  requestOutcomeTitle: (
    kind:
      | "direct_verified"
      | "mailbox_submitted"
      | "deferred"
      | "retry_later"
      | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "Request receipt verified";
      case "mailbox_submitted":
        return "Request submitted to mailbox";
      case "deferred":
        return "Request queued for retry";
      case "retry_later":
        return "They can't take requests right now";
      case "degraded":
        return "Request outcome needs attention";
    }
  },
  requestOutcomeDetail: (
    kind:
      | "direct_verified"
      | "mailbox_submitted"
      | "deferred"
      | "retry_later"
      | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "The recipient verified receipt of this request.";
      case "mailbox_submitted":
        return "Submitted and queued for retrieval. Recipient delivery is not verified.";
      case "deferred":
        return "Local retry responsibility remains active.";
      case "retry_later":
        return "Their request list is full. Yappers sends yours again later.";
      case "degraded":
        return "The attempt returned with degraded or incomplete state.";
    }
  },
  durableOutboxPending: "The durable outbox still has pending work.",
  requestIssue: (
    issue:
      | "receipt_unverified"
      | "delivery_state_degraded"
      | "network_refresh_failed"
      | "friend_invite_preparation_failed",
  ): string => {
    switch (issue) {
      case "receipt_unverified":
        return "A direct receipt was not verified.";
      case "delivery_state_degraded":
        return "Delivery state is degraded.";
      case "network_refresh_failed":
        return "Network state refresh failed.";
      case "friend_invite_preparation_failed":
        return "Local friend invite preparation failed.";
    }
  },
  sendRequest: "Send request",
  sendingRequest: "Sending…",
  requestSources: {
    groupTitle: "Friend requests",
    groupDescription: "Who can send you a friend request.",
    withCode: "People who have my code",
    withCodeDescription: "Anyone you gave your code, link or QR code.",
    fromSpaces: "Members of Spaces we share",
    fromSpacesDescription: "Anyone in one of your Spaces.",
    loadFailed: "This setting could not be read.",
    saveFailed: "That change was not saved.",
  },
  aboutLabel: "About",
  accountIdLabel: "Account ID",
  contextEmpty: "Select a person to see their profile here.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "pending":
        return "Pending";
      case "accepted":
        return "Friend";
      case "ignored":
        return "Ignored";
      case "blocked":
        return "Blocked";
    }
  },
  error: (code: string): string => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    const shortCodeError = shortCodeErrorMessage(code);
    if (shortCodeError !== null) return shortCodeError;
    switch (code) {
      case "invalid_friend_invite":
        return "Friend invite is invalid.";
      case "friend_network_unavailable":
        return "Connection is not ready.";
      case "friend_request_retry_later":
        return "Their request list is full. Yappers sends yours again later.";
      case "friend_limit_reached":
        return "Friend limit reached (3,000). Remove a friend to add another.";
      case "friend_invite_service_unreachable":
        return "Your personal mailbox could not be reached. Keep Yappers open and try again.";
      case "friend_invite_registration_rejected":
        return "Your personal mailbox rejected registration. Try again after it recovers.";
      case "friend_invite_preparation_failed":
        return "Friend invite could not be prepared.";
      case "clipboard_write_failed":
        return "Friend invite could not be copied.";
      case "profile_required_for_friend_request":
        return "Set an account profile before sending a request.";
      case "friend_request_on_probation":
        return "New members can send friend requests here a little later.";
      case "friend_request_setting_unavailable":
        return "That change was not saved.";
      case "display_name_too_long":
        return "Display name is too long.";
      case "invalid_display_name":
        return "Display name cannot be empty.";
      case "profile_text_too_long":
        return "Profile text is too long.";
      case "profile_update_failed":
        return "Profile could not be saved.";
      case "profile_refresh_pending":
        return "Profile was saved. The view is refreshing.";
      case "invalid_profile_status":
        return "Status has an invalid character.";
      case "profile_status_too_long":
        return "Status is too long.";
      case "profile_status_uncommitted":
        return "Choose or clear the custom status before saving.";
      default:
        return "Action could not be completed.";
    }
  },
} as const;
