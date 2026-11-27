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
  iconHint: "PNG or JPEG, up to 512 KB. Everyone in the Space sees it.",
  iconChoose: "Choose image",
  iconChange: "Change image",
  iconRemove: "Remove image",
  iconSaveFailed: (reason: string) =>
    `The icon wasn't saved. ${reason} Try again, or set it in the Space's settings.`,

  // A new Space's first channels, when they could not be made.
  defaultChannelsFailedTitle: "First channels are missing",
  defaultChannelsFailed: (reason: string) => `${reason} Add channels from the channel list.`,

  // Create channel: the category and the private switch.
  categoryLabel: "Category",
  categoryNone: "No category",
  categoryNotSyncedNote: "This channel won't take the category's permissions until a manager applies them.",
  channelNotSyncedToast: "The channel was created but didn't take the category's permissions; a manager can apply them.",
  categorySaveFailed: (reason: string) =>
    `Created, but not moved to this category. ${reason} Move it from the list.`,
  privateDescription:
    "Only members and roles you pick can read and write. Owner and Admins always can.",

  // Create channel: the optional Channel settings section and the settings it saves after creation.
  channelSettingsTitle: "Channel settings",
  channelSettingsHint: "Optional. You can change these later.",
  optional: "Optional",
  topicSaveFailed: (reason: string) =>
    `The channel was created, but its topic wasn't saved. ${reason} Set it in channel settings.`,
  slowModeSaveFailed: (reason: string) =>
    `The channel was created, but its slow mode wasn't saved. ${reason} Set it in channel settings.`,

  // Create channel: the type cards, the announcement's writers and the channel icon.
  channelKindLabel: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Text channel";
      case "voice":
        return "Voice channel";
      case "announcement":
        return "Announcement channel";
      case "app":
        return "App room";
      case "forum":
        return "Forum";
    }
  },
  channelKindDescription: (kind: "text" | "voice" | "announcement" | "app" | "forum"): string => {
    switch (kind) {
      case "text":
        return "Messages and files";
      case "voice":
        return "Talk live";
      case "announcement":
        return "Everyone reads, chosen people write";
      case "app":
        return "One Yapp for everyone here";
      case "forum":
        return "Posts people can discuss";
    }
  },
  writersLegend: "Who can write",
  writersDescription:
    "Everyone reads. You, the owner and Admins can always write; add more below.",
  channelIconLabel: "Icon",
  channelIconNone: "No icon",
  channelIconChoose: "Choose icon",
  channelIconChange: "Change icon",
  channelIconRemove: "Remove icon",
  channelIconMissing: "This icon is gone. Pick another or remove it.",
  channelIconSaving: "Saving the icon…",
  channelIconSaveFailed: (reason: string) => `The icon wasn't saved. ${reason}`,
} as const;
