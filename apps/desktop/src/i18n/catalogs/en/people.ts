import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "Waiting for the restored contact to be verified.",
  title: "People",
  addFriend: "Add person",
  friendInvite: "Friend invite",
  prepareFriendInvite: "Retry friend invite",
  friendInviteUnavailable: "The friend invite couldn't be prepared.",
  friendInvitePreparing: "Preparing friend invite…",
  showFriendInviteQr: "Show QR code",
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
    `Block ${name}? Their requests and messages will be refused.`,
  blockContactBoundary:
    "Your message history here stays.",
  unblock: "Unblock",
  blockMemberTitle: (name: string) => `Block ${name}?`,
  blockMemberDetail:
    "Their messages collapse, you won't hear them, and any friendship ends. They aren't told.",
  blockMemberAlready: "This person is already blocked.",
  unblockPerson: (name: string) => `Unblock ${name}`,
  unblockTitle: (name: string) => `Unblock ${name}?`,
  unblockDetail: "You won't be friends again; you can send a new request.",
  unblockNotBlocked: "This person isn't blocked anymore.",
  removeIgnored: "Remove",
  removeIgnoredPerson: (name: string) => `Remove request from ${name}`,
  removeIgnoredTitle: "Remove this request?",
  removeIgnoredDetail: (name: string) => `${name} can send a new request later.`,
  removeIgnoredGone: "This request is no longer ignored.",
  removeFriend: "Remove friend",
  removeFriendTitle: (name: string) => `Remove ${name}?`,
  removeFriendDetail:
    "You'll no longer be friends. Either of you can send a new request.",
  removeFriendNotFriend: "This person isn't your friend anymore.",
  dismissOutcome: "Dismiss",
  relationshipError: (code: string) =>
    commandErrorMessage("en", code, "people.relationshipError"),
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
  requestPending: "Sending request…",
  requestPendingDetail:
    "It may wait on this device until the network is ready.",
  requestFailed: "Couldn't send the request",
  requestOutcomeTitle: (
    kind:
      | "direct_verified"
      | "mailbox_submitted"
      | "deferred" | "direct_only"
      | "retry_later"
      | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "Request delivered";
      case "mailbox_submitted":
        return "Request in their mailbox";
      case "direct_only":
        return "Waiting for your friend";
      case "deferred":
        return "Request queued";
      case "retry_later":
        return "They can't take requests right now";
      case "degraded":
        return "Request needs attention";
    }
  },
  requestOutcomeDetail: (
    kind:
      | "direct_verified"
      | "mailbox_submitted"
      | "deferred" | "direct_only"
      | "retry_later"
      | "degraded",
  ): string => {
    switch (kind) {
      case "direct_verified":
        return "They received your request.";
      case "mailbox_submitted":
        return "Waiting in their mailbox; not confirmed yet.";
      case "direct_only":
        return "Your friend needs to be online. Keep Yappers open; we will retry.";
      case "deferred":
        return "This device will try again. Keep Yappers running.";
      case "retry_later":
        return "Their request list is full. Yappers sends yours again later.";
      case "degraded":
        return "Some request details couldn't be checked. See below.";
    }
  },
  durableOutboxPending: "A request is still waiting on this device.",
  requestIssue: (
    issue:
      | "receipt_unverified"
      | "delivery_state_degraded"
      | "network_refresh_failed"
      | "friend_invite_preparation_failed",
  ): string => {
    switch (issue) {
      case "receipt_unverified":
        return "Delivery wasn't confirmed.";
      case "delivery_state_degraded":
        return "Delivery state couldn't be read.";
      case "network_refresh_failed":
        return "Couldn't refresh the network state.";
      case "friend_invite_preparation_failed":
        return "Couldn't prepare the friend invite.";
    }
  },
  sendRequest: "Send request",
  sendingRequest: "Sending…",
  requestSources: {
    groupTitle: "Friend requests",
    withCode: "People who have my code",
    withCodeDescription: "Anyone you gave your code, link or QR code.",
    fromSpaces: "Members of Spaces we share",
    fromSpacesDescription: "Anyone in one of your Spaces.",
    loadFailed: "This setting could not be read.",
    saveFailed: "That change was not saved.",
  },
  aboutLabel: "About",
  identity: {
    fieldLabel: "Account",
    copyCode: (code: string) => `Account code ${code}, copy the full code`,
    fullCode: "Full code",
    copied: "Full account code copied",
    copyFailed: "Couldn't copy the account code",
    hintsLabel: "What you know",
    friend: "Your friend",
    blocked: "You blocked them",
    ownLink: "Your invite link",
    memberLink: "Invite link from",
    unnamedLink: "A member's invite link",
    sharedSpaces: (count: number) => (count === 1 ? "Shared Space" : "Shared Spaces"),
    banned: "Banned here",
    bannedBefore: "Banned here before",
    removedBefore: "Removed from here before",
    noteLabel: "Their note",
    notFriendBefore: "Not your friend",
    notFriendAfter: "— same name, different account",
    notFriendLabel: (name: string) => `Not your friend ${name} — same name, different account`,
    sameNameMember: "Same name as a member here",
  },
  contextEmpty: "Select a person to see their profile here.",
  contactState: (state: ContactSnapshot["state"]): string => {
    switch (state) {
      case "restoring":
        return "Awaiting verification";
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
  error: (code: string): string => commandErrorMessage("en", code, "people.error"),
} as const;
