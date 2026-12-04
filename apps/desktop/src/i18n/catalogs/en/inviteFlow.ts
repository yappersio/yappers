import { commandErrorMessage } from "../../commandErrors";
// The invite dialog (test round 1, wave 3, T41; two tabs since T69): the Friends tab that sends
// each friend their own invite as a message, the view that follows each person's invite, the
// summary it returns with, "Invites you sent", and the Link or code tab with the Space's own code.
// The words for a delivery say only what the app can prove: a message is "queued" once this device
// holds it and "delivered" once a device of theirs confirmed it; anything else is unknown.

import type { InviteSummary } from "../../../features/scopedSpaces/inviteFlow";
import type { Remaining } from "../../../features/scopedSpaces/inviteShare";
import type {
  SentInviteDelivery,
  SentInviteState,
} from "../../../features/scopedSpaces/sentInvites";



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

  // The two tabs.
  tabs: {
    label: "Ways to invite",
    friends: "Friends",
    link: "Link or code",
  },

  // The Friends tab: one Invite per friend, which turns into that friend's own outcome.
  picker: {
    label: "Friends to invite",
    search: "Search friends",
    clearSearch: "Clear search",
    noMatch: (query: string) => `No friend matches “${query}”.`,
    optionCount: (count: number) => (count === 1 ? "1 friend" : `${count} friends`),
    hint: "Each friend gets their own invite, as a message.",
    pickedCount: (count: number) => (count === 1 ? "1 person picked" : `${count} people picked`),
    inviteSelected: (count: number) => (count === 1 ? "Invite selected" : `Invite ${count} selected`),
    inviteOne: "Invite",
    inviteOneLabel: (name: string) => `Invite ${name}`,
    sendingOne: (name: string) => `Sending the invite to ${name}…`,
    sentOne: "Sent",
    sentOneLabel: (name: string) => `Invite sent to ${name}`,
    checking: "Checking who is already in this Space…",
    checkFailed: "Couldn't check who is already in this Space.",
    checkRetry: "Try again",
    noFriends: "You have no friends to invite yet. Add friends in People.",
    everyoneIn: "All your friends are already in this Space.",
    otherTab: "Share a link or code",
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
    failure: (code: string): string => commandErrorMessage("en", code, "inviteFlow.failure"),
  },

  // What the picker says when a run ends, and the toast when it ended with the dialog closed.
  summary: (summary: InviteSummary): string => {
    const sent = summary.delivered + summary.queued;
    if (summary.failed > 0) {
      return `${sent} of ${summary.total} invites sent, ${summary.failed} failed. Press Invite to retry.`;
    }
    if (summary.queued === 0) {
      return summary.total === 1 ? "Invite delivered." : `${summary.total} invites delivered.`;
    }
    if (summary.delivered === 0) {
      return summary.total === 1
        ? "Invite sent. It arrives when they come online."
        : `${summary.total} invites sent. They arrive when people come online.`;
    }
    return `${summary.total} invites sent: ${summary.delivered} delivered, ${summary.queued} on the way.`;
  },
  dismissSummary: "Dismiss",
  toastTitle: (failed: number): string => (failed > 0 ? "Some invites didn't go out" : "Invites sent"),

  // The Link or code tab: the Space's own code.
  share: {
    policyLoading: "Checking who this Space lets in…",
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
    worksUntilRevoked: "Works until you revoke it.",
    thisSpace: "this Space",
    uses: (policy: "open" | "approval"): string =>
      policy === "open"
        ? "Anyone with the code joins right away."
        : "Anyone with the code can ask to join.",
    copyText: "Copy invite text",
    copied: "Copied",
    copyFailed: "Couldn't copy to the clipboard.",
    copiedWithoutLink: "Copied, but without the full link.",
    invitation: (spaceName: string, code: string, joinLabel: string, link: string | null): string =>
      [
        `Join ${spaceName} on Yappers!`,
        `Open Yappers, choose “${joinLabel}” and paste this code: ${code}`,
        ...(link === null ? [] : ["Prefer a link? Paste this in the same place:", link]),
      ].join("\n"),
    showLink: "Full link",
    hideLink: "Hide full link",
    linkLabel: "Full link",
    linkPreparing: "Making the link…",
    qr: (code: string) => `QR for ${code}`,
    revoke: "Revoke code",
    revokeTitle: "Revoke this invite code?",
    revokeDetail: "It no longer lets anyone join. You can make a new one.",
    revokeConfirm: "Revoke code",
    revoked: "Code revoked.",
    newCode: "New code",
    expiredNotice: "This code has expired.",
    shortCodeLabel: "Short code",
    lookupCodeLabel: "YAPPERS code",
    shareLinkLabel: "Link",
    lifetimeLabel: "Short code works for",
    lifetime: (lifetime: "day" | "week" | "month" | "never"): string => {
      switch (lifetime) {
        case "day":
          return "1 day";
        case "week":
          return "7 days";
        case "month":
          return "30 days";
        case "never":
          return "Never expires";
      }
    },
    neverWarning: "A code that never expires can be guessed or spread over time.",
    neverTipLabel: "Why a code that never expires is riskier",
    neverTip: "A code that never expires can be guessed or spread over time, which can bring spam join requests. You can rotate it anytime, and turning on join approval keeps strangers out.",
    approvalHint: "Turn on join approval in Space settings to keep strangers out.",
    rotate: "Rotate code",
    rotateTitle: "Rotate the short code?",
    rotateDetail: "You get a new short code, and the old one stops working for new lookups. People who already used it are cut off only by revoking the code (Revoke code). The YAPPERS code and the full link keep working.",
    rotateConfirm: "Rotate code",
    lifetimeTitle: "Change how long the short code works?",
    lifetimeDetail: "This makes a new short code, and the current one stops working. The YAPPERS code and the full link keep working.",
    lifetimeConfirm: "Make new code",
    shortEnded: "The short code has expired. The YAPPERS code and the link still work.",
    newShortCode: "New short code",
  },

  // Invites you sent, under the Friends tab.
  sent: {
    heading: "Invites you sent",
    loading: "Reading the invites you sent…",
    none: "No invites sent for this Space yet.",
    unavailable: "Your invites can't be read right now.",
    partial: "Some invites couldn't be read and may be missing.",
    partialMore: "Showing the invites read so far. Older ones may follow.",
    more: "Look for more",
    someone: "Someone",
    state: (state: SentInviteState): string => {
      switch (state) {
        case "available":
          return "Not used yet.";
        case "used":
          return "Used to join.";
        case "revoked":
          return "Revoked.";
        case "expired":
          return "Expired.";
        case "unusable":
          return "No longer usable.";
        case "held":
          return "Not in effect here.";
        case "unknown":
          return "Not checked yet.";
      }
    },
    delivery: (delivery: SentInviteDelivery): string => {
      switch (delivery) {
        case "sending":
          return "Message being sent…";
        case "queued":
          return "Message queued on this device.";
        case "delivered":
          return "Message delivered.";
        case "failed":
          return "Message not sent.";
        case "unknown":
          return "Delivery unknown.";
      }
    },
    copy: "Copy code",
    copyLabel: (name: string) => `Copy the code for ${name}`,
    copyLabelSomeone: "Copy the code for one person",
    codeInvitation: (spaceName: string, code: string, joinLabel: string): string =>
      [
        `Join ${spaceName} on Yappers! This code is made just for you.`,
        `Open Yappers, choose “${joinLabel}” and type it: ${code}`,
      ].join("\n"),
    revoke: "Revoke",
    revokeLabel: (name: string) => `Revoke the invite for ${name}`,
    revokeLabelSomeone: "Revoke this invite",
    revokeTitle: (name: string) => `Revoke the invite for ${name}?`,
    revokeTitleSomeone: "Revoke this invite?",
    revokeDetail:
      "The invite and its codes stop working.",
    revokeConfirm: "Revoke invite",
  },
} as const;
