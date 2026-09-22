import type { ScopedErrorCode } from "../../../bridge/scopedValidation";

// Catalog for the scoped-protocol (ADR 0055) Space surface (plan slice
// S7b2b): the Space rail, channel sidebar, channel view, timeline, composer
// and their create dialogs. Kept separate from `spaces.ts`, which is the
// legacy room-protocol Space UI's own catalog and stays untouched until its
// cutover removal.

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

  errorMessage: (code: string | null): string => {
    switch (code as ScopedErrorCode | null) {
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
      default:
        return "Something went wrong.";
    }
  },
} as const;
