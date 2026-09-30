// The invite dialog (test round 1, wave 3, T41 and T29f): the picker that sends each friend their
// own invite as a message, the view that follows each person's invite, the summary it returns
// with, the Space's invite code to share yourself, and the code made for one person. The words for
// a delivery say only what the app can prove: a message is "queued" once this device holds it and
// "delivered" once a device of theirs confirmed it.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import { platformVaultErrorMessage } from "./feedback";
import { shortCodeErrorMessage } from "./shortCodes";

/** One friend the picker left out when Invite was pressed, and why. */
interface LeftOut {
  name: string;
  reason: "member" | "blocked" | "not_friend";
}

export const inviteFlowMessages = {
  title: "Invite people",
  sendingTitle: "Sending invites",
  description: (spaceName: string) => `Bring people into ${spaceName}.`,
  sendingDescription: "Each person gets their own invite, as a message.",

  // The picker: friends as chips, with Cancel and Invite in the same box.
  picker: {
    label: "Friends to invite",
    search: "Search friends",
    showFriends: "Show friends",
    chipsLabel: "Friends picked",
    removePerson: (name: string) => `Remove ${name}`,
    noMatch: (query: string) => `No friend matches “${query}”.`,
    optionCount: (count: number) => (count === 1 ? "1 friend" : `${count} friends`),
    hint: "Everyone you pick gets their own invite, as a message.",
    pickedCount: (count: number) => (count === 1 ? "1 person picked" : `${count} people picked`),
    cancel: "Cancel",
    invite: (count: number) =>
      count <= 0 ? "Invite" : count === 1 ? "Invite 1 person" : `Invite ${count} people`,
    checking: "Checking who is already in this Space…",
    checkFailed: "Couldn't check who is already in this Space.",
    checkRetry: "Try again",
    noFriends: "You have no friends to invite yet. Share the code below, or add friends in People.",
    everyoneIn: "All your friends are already in this Space.",
    leftOut: (people: readonly LeftOut[]): string => {
      if (people.length === 1) {
        const { name, reason } = people[0];
        switch (reason) {
          case "member":
            return `${name} is already in this Space, so no invite was sent.`;
          case "blocked":
            return `You blocked ${name}, so no invite was sent.`;
          case "not_friend":
            return `${name} is no longer your friend, so no invite was sent.`;
        }
      }
      return `${people.length} people were left out: they joined this Space or are no longer available.`;
    },
  },

  // The morphed view: one row per person.
  sending: {
    listLabel: "Invite progress",
    statusLabel: (kind: "sending" | "queued" | "delivered" | "failed"): string => {
      switch (kind) {
        case "sending":
          return "Sending";
        case "queued":
          return "Queued";
        case "delivered":
          return "Delivered";
        case "failed":
          return "Not sent";
      }
    },
    statusDetail: (kind: "sending" | "queued" | "delivered"): string => {
      switch (kind) {
        case "sending":
          return "Sending the invite…";
        case "queued":
          return "It arrives when they come online.";
        case "delivered":
          return "They have the invite.";
      }
    },
    retry: "Retry",
    retryLabel: (name: string) => `Retry the invite for ${name}`,
    retryAll: "Retry failed",
    back: "Back",
    progress: (done: number, total: number) => `${done} of ${total} done`,
    failure: (code: string): string => {
      switch (code) {
        case "invite_already_member":
          return "They joined this Space in the meantime.";
        case "invite_blocked":
          return "You blocked them, so no invite was sent.";
        case "invite_not_friend":
          return "They are no longer your friend.";
        case "scoped_not_found":
          return "This Space is gone.";
        case "scoped_not_member":
          return "You are no longer in this Space.";
        case "scoped_rejected":
          return "You can't invite people to this Space any more.";
        case "scoped_invalid_input":
          return "That invite isn't valid.";
        case "scoped_network_unavailable":
          return "The network isn't ready. Try again in a moment.";
        case "packet_payload_too_large":
          return "The invite is too long to send.";
        case "packet_network_unavailable":
        case "packet_delivery_failed":
          return "The message couldn't be queued on this device.";
        case "delivery_failed":
          return "The message couldn't be delivered.";
        case "delivery_expired":
          return "The message expired before it was delivered.";
        case "delivery_unavailable":
          return "They couldn't be reached.";
        case "delivery_ignored":
        case "delivery_blocked":
          return "They can't receive it.";
        default:
          return (
            platformVaultErrorMessage(code) ??
            shortCodeErrorMessage(code) ??
            "The invite couldn't be sent."
          );
      }
    },
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${sent} of ${summary.total} invites sent, ${summary.failed} failed. Press Invite to try those again.`;
    }
    if (summary.queued === 0) {
      return summary.total === 1 ? "Invite delivered." : `${summary.total} invites delivered.`;
    }
    if (summary.delivered === 0) {
      return summary.total === 1
        ? "Invite sent. It arrives when they come online."
        : `${summary.total} invites sent. Each arrives when its person comes online.`;
    }
    return `${summary.total} invites sent: ${summary.delivered} delivered, ${summary.queued} arriving when people come online.`;
  },
  dismissSummary: "Dismiss",
  toastTitle: (failed: number): string => (failed > 0 ? "Some invites didn't go out" : "Invites sent"),

  // Sharing it yourself: the Space's invite code.
  share: {
    heading: "Share it yourself",
    preparing: "Making an invite code…",
    retry: "Try again",
    works: (remaining: Remaining, until: string): string => {
      switch (remaining.unit) {
        case "expired":
          return "This code has expired.";
        case "minutes":
          return `Works for ${remaining.count} more ${remaining.count === 1 ? "minute" : "minutes"} (until ${until}).`;
        case "hours":
          return `Works for ${remaining.count} more ${remaining.count === 1 ? "hour" : "hours"} (until ${until}).`;
        case "days":
          return `Works for ${remaining.count} more ${remaining.count === 1 ? "day" : "days"} (until ${until}).`;
      }
    },
    thisSpace: "this Space",
    usesAnyone: "Anyone can use it, as many times as they like.",
    copyText: "Copy invite text",
    copied: "Copied",
    copyFailed: "Couldn't copy to the clipboard.",
    copiedWithoutLink: "Copied without the full link, which couldn't be made just now.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Join ${spaceName} on Hub!`,
        `Open Hub, choose “${joinLabel}” and type this code: ${code}`,
        ...(link === null ? [] : ["Prefer a link? Paste this in the same place:", link]),
      ].join("\n"),
    showLink: "Show full link",
    hideLink: "Hide full link",
    linkLabel: "Full link",
    linkPreparing: "Making the link…",
    qr: (code: string) => `QR for ${code}`,
    revoke: "Revoke code",
    revokeTitle: "Revoke this invite code?",
    revokeDetail: "It stops working within a few minutes. You can make a new one.",
    revokeConfirm: "Revoke code",
    revoked: "Code revoked.",
    newCode: "New code",
    expiredNotice: "This code has expired.",
  },

  // A code made for one person's invite.
  person: {
    heading: "A code for one person",
    hint: "Only the friend you pick can use it, once. Send it any way you like.",
    fieldLabel: "Friend",
    placeholder: "Choose a friend",
    showFriends: "Show friends",
    make: "Make a code",
    making: "Making the code…",
    pickFirst: "Choose a friend from the list.",
    none: "No codes for one person yet.",
    listLabel: "Codes for one person",
    forPerson: (name: string) => `For ${name}`,
    forSomeone: "For one person",
    only: (name: string) => `Only ${name} can use it, once.`,
    onlySomeone: "One person can use it, once.",
    joined: (name: string) => `${name} has joined.`,
    joinedSomeone: "The person it was made for has joined.",
    copy: "Copy",
    copyLabel: (name: string) => `Copy the code for ${name}`,
    copyLabelSomeone: "Copy the code for one person",
    invitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Join ${spaceName} on Hub! This code is made just for you.`,
        `Open Hub, choose “${joinLabel}” and type it: ${code}`,
      ].join("\n"),
    revoke: "Revoke",
    revokeLabel: (name: string) => `Revoke the code for ${name}`,
    revokeLabelSomeone: "Revoke the code for one person",
    revokeTitle: (name: string) => `Revoke the code for ${name}?`,
    revokeTitleSomeone: "Revoke this code?",
    revokeDetail: "The code and the invite behind it stop working. You can make a new one.",
    revokeConfirm: "Revoke code",
  },
} as const;
