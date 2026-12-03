// The Create Space and Create channel forms (test round 1, T15 and F): what
// they add to the shared Spaces words in `scopedSpaces` -- the admission
// cards, the Space icon, the category and the private switch, and what they
// say when a step after the creation fails. Titles, name fields and the error
// sentences stay in `scopedSpaces`.

import type { DiscordMissingPart, DiscordSkipKind } from "../../../bridge/discordTemplateBridge";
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
  roomAppSetFailedTitle: "The room was created, but its Yapp wasn't set",
  roomAppSetFailedLine: "Open the room and press Set app to try again.",
  roomAppInstallerOnly:
    "Only people who can install apps can pick a Yapp here. You can create the room now and set its Yapp later.",
  roomAppPickFirst: "Pick a Yapp to create this room.",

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

  // Import from a Discord template: its own dialog, opened from Create Space.
  discordImport: {
    entry: "Import from a Discord template",
    title: "Import from Discord",
    linkLabel: "Template link",
    linkHint: "Paste a discord.new or discord.com/template link. Only the layout comes over: channels, categories and roles.",
    linkInvalid: "That isn't a Discord template link.",
    preview: "Preview",
    back: "Back",
    create: "Create Space",
    fetching: "Getting the template from Discord…",
    building: "Building your Space…",
    nameLabel: "Space name",
    channelsHeading: "Channels",
    rolesHeading: "Roles",
    skippedHeading: "Won't come over",
    noRoles: "No roles besides Everyone.",
    uncategorized: "No category",
    private: "Private",
    readOnly: "Read-only",
    privacyTitle: "Contact Discord?",
    privacyBody: "To read the template, this device asks discord.com for it, so Discord sees your IP address. Nothing about your account is sent.",
    privacyContinue: "Continue",
    privacyCancel: "Cancel",
    doneTitle: "Your Space is ready",
    doneMissing: "A few parts couldn't be made. You can add them in the Space's settings.",
    openSpace: "Open Space",
    skipReason: (kind: DiscordSkipKind): string => {
      switch (kind) {
        case "administrator_on_everyone":
          return "Administrator on @everyone isn't carried: it would give every member every permission.";
        case "unmapped_permissions":
          return "Yappers has no matching permission.";
        case "member_overwrites":
          return "Settings for single members point at people in the Discord server.";
        case "channel_permissions":
          return "Yappers channels don't hold these permission settings.";
        case "role_restriction":
          return "A role can't be hidden or kept read-only in a channel everyone else uses.";
        case "slowmode":
          return "Slowmode per channel doesn't come over.";
        case "voice_user_limit":
          return "Voice channels here have no user limit.";
        case "age_restricted":
          return "The age restriction doesn't come over.";
        case "stage_as_voice":
          return "Stage channels come over as voice channels.";
        case "unsupported_channel":
          return "Yappers has no channel of this type.";
        case "afk_channel":
          return "Yappers has no AFK channel.";
        case "verification_level":
          return "The verification level doesn't come over. Choose who can join in the Space's settings.";
        case "explicit_content_filter":
          return "The content filter doesn't come over. The Space's settings have a word filter.";
        case "role_icon":
          return "Role icons don't come over.";
        case "server_language":
          return "The server language doesn't come over.";
      }
    },
    missingPart: (part: DiscordMissingPart): string => {
      switch (part) {
        case "everyone":
          return "Everyone permissions";
        case "role":
          return "Role";
        case "category":
          return "Category";
        case "category_permissions":
          return "Category permissions";
        case "channel":
          return "Channel";
        case "channel_topic":
          return "Channel topic";
        case "channel_placement":
          return "Channel category";
        case "channel_permissions":
          return "Channel permissions";
      }
    },
  },
} as const;
