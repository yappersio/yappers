// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slices
// S7b2b-c): the Space rail, channel sidebar, channel view, timeline,
// composer and their create dialogs, plus members/invites, join policy and
// requests, the Space avatar, and categories/channel ordering. Kept
// separate from `spaces.ts`, which is the legacy room-protocol Space UI's
// own catalog and stays untouched until its cutover removal.
//
// `errorMessage` covers every `ScopedErrorCode`
// (`bridge/scopedValidation.ts`) plus a closed set of purely local
// client-side validation codes no backend command ever returns
// (`scoped_avatar_*`, synthesized by `ScopedSpaceAvatarEditor.tsx` before it
// ever calls the bridge) -- not typed against that narrower union so both
// families share one switch instead of two error-rendering paths.

export const scopedSpacesMessages = {
  railTitle: "Spaces",
  railLoading: "Loading Spaces…",
  railEmptyTitle: "No Spaces yet",
  railEmptyDescription:
    "Create a Space to start chatting with people you invite.",
  railErrorTitle: "Spaces unavailable",
  ownerBadge: "Owner",
  spaceLink: (name: string) => `Open ${name}`,
  selectSpacePrompt: "Select a Space to see its channels.",
  mainLabel: "Space content",

  createSpace: "Create Space",
  createSpaceDialogTitle: "Create a Space",
  spaceNameLabel: "Space name",
  spaceNameRequired: "Enter a Space name.",

  sidebarLabel: "Channels",
  sidebarLoading: "Loading channels…",
  sidebarErrorTitle: "Channels unavailable",
  sidebarEmpty: "No channels yet.",
  uncategorisedChannels: "Channels",
  channelUnavailable: "No access",
  selectChannelPrompt: "Select a channel to see its messages.",

  createChannel: "Create channel",
  createChannelDialogTitle: "Create a channel",
  channelNameLabel: "Channel name",
  channelNameRequired: "Enter a channel name.",

  create: "Create",
  creating: "Creating…",
  cancel: "Cancel",
  retry: "Retry",

  invalidLinkTitle: "That link isn't valid.",
  invalidLinkDescription:
    "The Space or channel in this link could not be recognized on this device.",
  backToSpaces: "Back to Spaces",

  timelineLoading: "Loading messages…",
  timelineEmpty: "No messages yet. Say hello.",
  timelineErrorTitle: "Messages unavailable",
  timelineLabel: (channelName: string) => `Messages in ${channelName}`,
  loadOlder: "Load older messages",
  loadingOlder: "Loading older messages…",

  editedMarker: "(edited)",
  deletedMessage: "Message deleted",
  keyPendingMessage: "Waiting for the decryption key…",
  contentPendingMessage: "Message content is still downloading…",
  malformedMessage: "This message could not be displayed.",
  emptyMessageContent: "(no content)",
  attachmentsLabel: "Attachments",

  editMessage: "Edit message",
  deleteMessage: "Delete message",
  saveEdit: "Save",
  cancelEdit: "Cancel edit",
  editSaving: "Saving…",
  deleting: "Deleting…",

  composerPlaceholder: (channelName: string) => `Message #${channelName}`,
  send: "Send",
  sending: "Sending…",

  unreadCount: (display: string) => `${display} unread`,

  // Members and invites (S7b2c, brief items 1-2).
  members: "Members",
  memberPanelTitle: "Members",
  memberPanelLoading: "Loading members…",
  memberPanelErrorTitle: "Members unavailable",
  memberPanelEmpty: "No members yet.",
  localAccountBadge: "This device",
  closePanel: "Close panel",

  inviteHeading: "Invite someone",
  inviteAccountIdLabel: "Account id",
  inviteAccountIdPlaceholder: "64-character account id",
  inviteAccountIdInvalid: "Enter a valid account id.",
  inviteCreate: "Create invite link",
  inviteCreating: "Creating invite link…",
  copyLink: "Copy link",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",
  cancelInvite: "Cancel invite",

  joinWithLink: "Join with a link",
  joinWithLinkTitle: "Join a Space with a link",
  joinLinkLabel: "Invite or join link",
  joinLinkRequired: "Paste an invite or join link.",
  joinDisplayNameLabel: "Display name",
  joinDisplayNameHint: "Shown to the owner if this link needs approval. Optional.",
  join: "Join",
  joining: "Joining…",
  joinRequestPending: "Your request is waiting for the owner's approval.",
  close: "Close",

  // Join policy, join link and requests (S7b2c, brief item 3, owner decision 23).
  spaceSettings: "Space settings",
  settingsPanelTitle: "Space settings",
  joinPolicyHeading: "Who can join",
  joinPolicyLoading: "Loading join policy…",
  joinPolicyLabel: (policy: "invite_only" | "approval" | "open"): string => {
    switch (policy) {
      case "invite_only":
        return "Invite only";
      case "approval":
        return "Anyone with a link, with approval";
      case "open":
        return "Anyone with a link";
    }
  },
  joinLinkCreate: "Create join link",
  joinLinkCreating: "Creating join link…",
  joinLinkUnavailable: "Set the policy to allow links before creating one.",

  joinRequestsHeading: "Pending requests",
  joinRequestsLoading: "Loading requests…",
  joinRequestsErrorTitle: "Requests unavailable",
  joinRequestsEmpty: "No pending requests.",
  joinRequestUnnamed: "Someone",
  approveRequest: "Approve",
  denyRequest: "Deny",

  // Space avatar (S7b2c, brief item 4, owner decision 22).
  spaceAvatarLabel: (name: string) => `${name} icon`,
  setAvatar: "Set icon",
  removeAvatar: "Remove icon",
  confirmRemoveAvatar: "Confirm remove",

  // Categories and channel ordering (S7b2c, brief item 5).
  categoriesHeading: "Categories",
  manageCategories: "Manage categories",
  manageCategoriesTitle: "Manage categories",
  newCategoryNameLabel: "New category name",
  categoryNameRequired: "Enter a category name.",
  createCategory: "Create category",
  categoriesEmpty: "No categories yet.",
  categoryChannelCount: (count: number) => (count === 1 ? "1 channel" : `${count} channels`),
  renameCategory: "Rename",
  renameCategoryLabel: (name: string) => `Rename ${name}`,
  archiveCategory: "Archive",
  moveChannelUp: "Move channel up",
  moveChannelDown: "Move channel down",
  moveChannelToCategory: "Move to category",

  errorMessage: (code: string | null): string => {
    switch (code) {
      case "scoped_invalid_input":
        return "That input isn't valid.";
      case "scoped_not_member":
        return "You are not a member of this Space.";
      case "scoped_no_channel_access":
        return "You do not have access to this channel.";
      case "scoped_not_found":
        return "That Space or channel could not be found.";
      case "scoped_rejected":
        return "The Space rejected this action.";
      case "scoped_network_unavailable":
        return "The network is unavailable right now.";
      case "scoped_storage_unavailable":
        return "Local storage is unavailable on this device right now.";
      case "scoped_internal":
        return "Something went wrong on this device.";
      case "scoped_avatar_invalid_type":
        return "Choose a PNG or JPEG image.";
      case "scoped_avatar_empty":
        return "That image file is empty.";
      case "scoped_avatar_too_large":
        return "That image is too large (maximum 512 KiB).";
      default:
        return "Something went wrong.";
    }
  },
} as const;
