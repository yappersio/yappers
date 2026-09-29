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
} as const;
