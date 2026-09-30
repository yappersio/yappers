// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { ScopedJoinPolicy } from "../../../bridge/scopedJoinBridge";

export const createFormsMessages = {
  nameTooLong: "That name is too long.",
  tryAgain: "Try again",
  skip: "Skip",

  // Create Space: who can join, chosen at creation.
  admissionLegend: "Who can join",
  admissionLabel: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Invite only";
      case "approval":
        return "Approval";
      case "open":
        return "Open";
    }
  },
  admissionDescription: (policy: ScopedJoinPolicy): string => {
    switch (policy) {
      case "invite_only":
        return "Only people with an invite can join.";
      case "approval":
        return "Members approve join requests.";
      case "open":
        return "Anyone with the link can join.";
    }
  },
  admissionSaveFailed: (reason: string) =>
    `This choice wasn't saved. ${reason} Try again, or change it in the Space's settings.`,

  // Create Space: the optional icon.
  iconLabel: "Space icon",
  iconHint: "PNG or JPEG, up to 512 KiB. Everyone in the Space sees it.",
  iconChoose: "Choose image",
  iconChange: "Change image",
  iconRemove: "Remove image",
  iconSaveFailed: (reason: string) =>
    `The icon wasn't saved. ${reason} Try again, or set it in the Space's settings.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "The Space is ready, but its first channels are missing",
  defaultChannelsFailed: (reason: string) => `${reason} Add channels from the channel list.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Category",
  categoryNone: "No category",
  categorySaveFailed: (reason: string) =>
    `The channel was created, but it wasn't moved to this category. ${reason} Try again, or move it from the channel list.`,
  privateDescription:
    "Only the members and roles you pick read and write it. The owner and Admins always can.",

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement"): string => {
    switch (kind) {
      case "text":
        return "Text channel";
      case "voice":
        return "Voice channel";
      case "announcement":
        return "Announcement channel";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement"): string => {
    switch (kind) {
      case "text":
        return "Messages and files";
      case "voice":
        return "Talk live";
      case "announcement":
        return "Everyone reads, chosen people write";
    }
  },
  writersLegend: "Who can write",
  writersDescription:
    "Everyone in the Space can read it. You, the owner and Admins can always write; add roles or members below.",
  channelIconLabel: "Icon",
  channelIconDescription: "Shown before the channel's name. Optional.",
  channelIconNone: "No icon",
  channelIconChoose: "Choose icon",
  channelIconChange: "Change icon",
  channelIconRemove: "Remove icon",
  channelIconMissing: "This icon isn't in the icon library any more. Pick another one or remove it.",
  channelIconSaving: "Saving the icon…",
  channelIconSaveFailed: (reason: string) => `The icon wasn't saved. ${reason}`,
} as const;
