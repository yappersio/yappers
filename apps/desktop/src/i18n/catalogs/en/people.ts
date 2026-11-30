import { commandErrorMessage } from "../../commandErrors";
import type { ContactSnapshot } from "../../../bridge/backend";



export const peopleMessages = {
  restoreWaiting: "Waiting for the restored contact to be verified.",
  unnamedFriend: (tag: string) => `Friend ${tag}`,
  unnamedPerson: (tag: string) => `Person ${tag}`,
  botBadge: "BOT",
  botBadgeLabel: "Bot",
  botBadgeHelp: "An automated account. It reads and sends messages here like a member.",
  aiBadge: "AI",
  aiBadgeLabel: "Operated by an AI",
  aiBadgeHelp: "An AI model operates this bot. What the bot can read here may be sent to the company that runs the model. A Space owner or Admin allowed it and can stop it.",
  title: "People",
  addFriend: "Add person",
  friendInvite: "Friend invite",
  prepareFriendInvite: "Retry friend invite",
  friendInviteUnavailable: "The friend invite couldn't be prepared.",
  friendInvitePreparing: "Preparing friend invite…",
  showFriendInviteQr: "Show QR code",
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
    `Block ${name}? Their requests and messages will be refused. In a shared Space they may still see your messages and hear you through other members.`,
  blockContactBoundary:
    "Your message history here stays.",
  unblock: "Unblock",
  blockMemberTitle: (name: string) => `Block ${name}?`,
  blockMemberDetail:
    "Their messages collapse, you won't hear them, and any friendship ends. They aren't told. In a shared Space they may still see your messages and hear you through other members.",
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
  relationshipError: (code: string) =>
    commandErrorMessage("en", code, "people.relationshipError"),
  /** The collections' designed empty states (THEME2): a short title, one true line. */
  emptyAcceptedTitle: "No friends yet",
  emptyAcceptedDetail: "Share your friend code, or add someone with theirs.",
  /** Between your own code and the field for a friend's, on the empty friends list. */
  emptyAcceptedOr: "OR",
  emptyPendingTitle: "No requests",
  emptyPendingDetail: "Friend requests you send or get wait here.",
  emptyIgnoredTitle: "Nobody ignored",
  emptyIgnoredDetail: "Requests you ignore wait here, out of the way.",
  emptyBlockedTitle: "Nobody blocked",
  emptyBlockedDetail: "People you block can't message you or send requests.",
  noSearchResults: "No matching people in this group.",
  profileRequiredForRequest:
    "Set an account profile before sending a friend request.",
  requestNotice: {
    queued: {
      title: "Request not sent yet",
      detail: "It goes out once you're online. Keep Yappers open.",
    },
    retry_later: {
      title: "They can't take requests now",
      detail: "Yappers sends yours again later.",
    },
  },
  sendRequest: "Send request",
  requestSent: "Request sent",
  askForFriendCode: "Ask them for their friend code",
  sendingRequest: "Sending…",
  preparingRequest: "Preparing request…",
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
  zoomPhoto: "Enlarge profile photo",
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
    bannedBefore: "Banned here before",
    removedBefore: "Removed from here before",
    noteLabel: "Their note",
    notFriendLabel: (name: string) => `Different account — same name as your friend ${name}`,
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
