import { platformVaultErrorMessage } from "./feedback";

export const messagesMessages = {
  mobileUnreadAtLeast: (count: number) => `At least ${count} unread messages`,
  mobileNameUnavailable: "Name unavailable",
  mobilePin: "Pin",
  mobileUnpin: "Unpin",
  // Navigation (design-system 10.9: "Direct messages" and "Canvases").
  navLabel: "Messages",
  directMessages: "Direct messages",
  searchPeople: "Search people",
  noMatchingPeople: "No one by that name.",
  noAcceptedPeopleNav: "Friends you accept appear here.",
  goToPeople: "Go to People",
  canvasesTitle: "Canvases",
  canvasCount: (count: number, limit: number) => `${count}/${limit}`,
  canvasLimitNote: (limit: number) =>
    `You can keep up to ${limit} Canvases on this device.`,
  createCanvas: "New Canvas",
  createCanvasTitle: "New Canvas",
  createCanvasDetail:
    "A Canvas shows several conversations side by side. Its layout stays on this device.",
  create: "Create",
  canvasName: "Canvas name",
  canvasNamePlaceholder: "Weekend plans",
  canvasNameInvalid: "Enter a short name without control characters.",
  canvasCreateFailed: "The Canvas could not be created on this device.",
  renameCanvas: "Rename Canvas",
  renameCanvasTitle: "Rename Canvas",
  canvasRenameFailed: "The new name could not be saved on this device.",
  canvasModalUnavailable:
    "This Canvas is no longer available. Close this dialog and try again.",
  canvasLimitReached: (limit: number) =>
    `This device already keeps ${limit} Canvases. Delete one to make another.`,
  saveCanvasName: "Save name",
  canvasViewActions: (name: string) => `Actions for ${name}`,
  moveCanvasBackward: "Move up",
  moveCanvasForward: "Move down",
  deleteCanvasEllipsis: "Delete Canvas…",

  // Canvas stage and panels.
  canvasSubtitle: "Canvas · layout on this device",
  canvasBlankTitle: "This Canvas is empty",
  canvasBlankDetail: "Add a conversation to start laying it out.",
  canvasBlankNoPeople:
    "Conversations with friends you accept can be added here.",
  canvasActions: "Panel tools",
  canvasWorkspace: (name: string) => `${name} Canvas`,
  compactPanelSwitcher: "Conversation shown",
  conversationPanel: "Person to add",
  choosePanelPerson: "Add a person…",
  placePerson: "Place the person",
  addPanel: "Add conversation",
  replaceFocusedPanel: "Replace panel",
  splitPanelLeft: "Add to the left",
  splitPanelRight: "Add to the right",
  splitPanelAbove: "Add above",
  splitPanelBelow: "Add below",
  splitPanelWith: (edge: "left" | "right" | "above" | "below", name: string) => {
    switch (edge) {
      case "left":
        return `Add ${name} to the left`;
      case "right":
        return `Add ${name} to the right`;
      case "above":
        return `Add ${name} above`;
      case "below":
        return `Add ${name} below`;
    }
  },
  focusPanel: (name: string) => `Focus ${name}'s panel`,
  panelActions: (name: string) => `Actions for ${name}'s panel`,
  movePanelLeft: "Move left",
  movePanelRight: "Move right",
  movePanelAbove: "Move up",
  movePanelBelow: "Move down",
  swapWithFocused: "Swap panels",
  equalizePanels: "Make panels equal",
  closePanel: "Close panel",
  canvasConstraintRejected:
    "A conversation would become too small to read. The Canvas was not changed.",
  dragStarted: (name: string) => `Moving ${name}'s panel.`,
  dragInvalid: "No place to drop here.",
  dragTargetSwap: (name: string) => `Drop to swap with ${name}'s panel.`,
  dragTargetReplace: (name: string) => `Drop to replace ${name}'s panel.`,
  dragTargetExisting: (name: string) => `${name} already has a panel. Drop to focus it.`,
  dragTargetEdge: (edge: "left" | "right" | "above" | "below", name: string) =>
    edge === "left" || edge === "right"
      ? `Drop to place it to the ${edge} of ${name}'s panel.`
      : `Drop to place it ${edge} ${name}'s panel.`,
  dragTargetOuterEdge: (edge: "left" | "right" | "above" | "below") =>
    edge === "left" || edge === "right"
      ? `Drop to place it along the ${edge} edge.`
      : `Drop to place it along the ${edge === "above" ? "top" : "bottom"} edge.`,
  dragCommitted: "Panel moved.",
  dragCancelled: "Move cancelled. The layout is as it was.",
  resizeBetween: (before: string, after: string) => `Resize between ${before} and ${after}`,
  resizePanelValue: (value: string) => `Divider at ${value}`,
  resizeStarted: "Resizing panels.",
  resizeCancelled: "Resize cancelled. The sizes are as they were.",
  resizeCommitted: "Panel sizes saved.",
  canvasCommitFailed:
    "The layout could not be saved. It is back to how it was.",

  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Appearance",
  appearanceClose: "Close appearance",
  appearanceDefaultsTarget: "Messages defaults",
  appearanceClassicTarget: "Direct messages view",
  appearanceCanvasTarget: (name: string) => `${name} Canvas`,
  appearancePanelTarget: "This panel",
  appearanceGroupSurface: "Surface",
  appearanceGroupMessages: "Messages",
  appearanceGroupBackground: "Background",
  appearanceBackground: "Background",
  appearanceBackgroundNone: "None",
  appearanceBackgroundCanvas: "Window",
  appearanceBackgroundMuted: "Muted",
  appearanceBackgroundAccent: "Accent",
  appearanceManagedImage: "Your image",
  appearanceFrameStrength: "Frame strength",
  appearanceFrameTint: "Frame tint",
  appearanceFrameNeutral: "Neutral",
  appearanceFrameAccent: "Accent",
  appearancePanelRadius: "Panel radius",
  appearanceIncomingBubble: "Their messages",
  appearanceOutgoingBubble: "Your messages",
  appearanceBubbleRadius: "Bubble radius",
  appearanceNeutral: "Plain",
  appearanceSoft: "Soft bubble",
  appearanceAccent: "Accent bubble",
  appearanceUndo: "Undo",
  appearanceResetPanel: "Use the Canvas style",
  appearanceApplyCanvas: "Apply to the whole Canvas",
  appearanceOpenCanvas: "Canvas appearance",
  appearanceOpenClassic: "Appearance",
  appearanceOpenPanel: (name: string) => `Appearance of ${name}'s panel`,
  appearanceImportBackground: "Choose an image",
  appearanceChooseBackground: "JPEG, PNG or WebP. It stays on this device.",
  appearanceImportingBackground: "Preparing image…",
  appearanceImportError: (
    error:
      | "unsupported-type"
      | "source-too-large"
      | "decode-failed"
      | "decode-timeout"
      | "dimensions-too-large"
      | "output-too-large"
      | "storage-failed",
  ) => {
    switch (error) {
      case "unsupported-type":
        return "Choose a JPEG, PNG or WebP image.";
      case "source-too-large":
        return "That image is too large.";
      case "decode-timeout":
        return "That image took too long to open.";
      case "dimensions-too-large":
        return "That image is too many pixels wide or tall.";
      case "output-too-large":
        return "That image is still too large after optimizing.";
      case "storage-failed":
        return "The image could not be stored on this device.";
      case "decode-failed":
        return "That image could not be opened.";
    }
  },
  appearanceImageFit: "Image fit",
  appearanceImageCover: "Fill",
  appearanceImageContain: "Fit",
  appearanceImagePositionX: "Horizontal position",
  appearanceImagePositionY: "Vertical position",
  appearanceImageDim: "Dim",
  appearanceImageBlur: "Blur",
  appearanceImageTint: "Tint",
  appearanceImageTintNone: "None",
  appearanceImageTintDark: "Dark",
  appearanceImageTintLight: "Light",
  appearanceBackgroundUnavailable:
    "This background image is missing or unreadable.",
  appearanceRemoveBackground: "Remove background",
  pixels: (value: string) => `${value} px`,

  // Dialogs.
  deleteCanvasTitle: "Delete this Canvas?",
  deleteCanvasDetail: (name: string) =>
    `${name} and its layout on this device will be removed.`,
  deleteCanvasBoundary: "Your conversations and their history stay.",
  confirmDeleteCanvas: "Delete Canvas",
  retryDeleteCanvas: "Try deleting again",
  deleteCanvasFailed: (
    code: "ui_layout_write_failed" | "ui_layout_delete_unavailable",
  ) =>
    code === "ui_layout_write_failed"
      ? "The Canvas could not be deleted from this device's layout."
      : "Deleting is no longer available. Close this dialog and try again.",

  // The classic view.
  choosePerson: "Pick someone to talk to",
  openConversationShort: "Open conversation",
  noAcceptedPeopleTitle: "No friends yet",
  noAcceptedPeople:
    "Once you and someone accept each other as friends, you can message them here.",
  conversationWith: (name: string) => `Conversation with ${name}`,
  conversationActions: (name: string) => `Conversation with ${name}: more actions`,
  openProfile: (name: string) => `${name}'s profile`,
  conversationStart:
    "This is the start of your conversation on this device.",
  conversationStartEmpty:
    "Say hello.",

  // Timeline.
  timelineLabel: (name: string) => `Messages with ${name}`,
  loadingHistory: "Loading conversation…",
  loadingOlder: "Loading older messages…",
  retryOlder: "Try again",
  olderFailed: (code: string) =>
    platformVaultErrorMessage(code) ?? "Older messages could not be loaded.",
  historyFailedTitle: "This conversation didn't load",
  historyFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "The history on this device could not be read.",
  historyRefreshFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "The messages already here are still available.",
  retryHistory: "Try again",
  historySyncing: (percent: string) => `Syncing history from your other devices… ${percent}`,
  today: "Today",
  yesterday: "Yesterday",
  newMessagesDivider: "New messages",
  needsNewerVersion: "This message needs a newer version of Yappers",
  jumpToNew: (count: number) =>
    count === 0
      ? "Jump to the newest"
      : count === 1
        ? "1 new message"
        : `${count} new messages`,
  newMessagesFrom: (name: string, count: number) =>
    count === 1 ? `1 new message from ${name}` : `${count} new messages from ${name}`,
  authorYou: "You",
  messageActions: "Message actions",
  copyText: "Copy text",
  copied: "Copied",
  copyFailed: "Couldn't copy to the clipboard.",
  // Edit and delete of the reader's own DMs (P-MULTI-DEVICE-DM, D4).
  editMessage: "Edit message",
  deleteMessage: "Delete message",
  editedMarker: "(edited)",
  saveEdit: "Save",
  cancelEdit: "Cancel",
  editFailed: "Couldn't save the edit",
  deleteMessageTitle: "Delete this message?",
  deleteMessageDetail:
    "It's removed for everyone as their devices receive the deletion. A modified app could keep a copy.",
  changeError: (code: string) => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "direct_message_change_unavailable":
        return "Only your own messages can be changed.";
      case "direct_message_edit_empty":
        return "A message can't be empty.";
      case "packet_payload_too_large":
        return "Message is too large.";
      default:
        return "Try again in a moment.";
    }
  },

  reactionFailed: "Couldn't change the reaction",
  reactionQueued: "Reaction queued",
  reactionError: (code: string) => {
    const vault = platformVaultErrorMessage(code);
    if (vault !== null) return vault;
    if (code === "direct_message_reaction_at_capacity") return "You can use up to 20 different emoji on one message. Remove one to add another.";
    if (code === "direct_message_reaction_unavailable") return "This message is no longer available on this device.";
    return "Try again in a moment.";
  },

  // Composer.
  composerPlaceholder: (name: string) => `Message ${name}`,
  mobileComposerPlaceholder: "Message…",
  composerLabel: (name: string) => `Message to ${name}`,
  enterToSend: "Enter to send",
  // The encryption statement, where the looks draw it: the content is end-to-end encrypted; a
  // direct message may wait in a mailbox, so the wording never says "peer to peer".
  e2eeStatement: "End-to-end encrypted",
  e2eeAbbreviation: "E2EE",
  composerE2eeTooltip: "Messages are end-to-end encrypted and stored on your devices first",
  composerE2eeBandDetail: "stored on your devices first",
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "This message is over 16,384 bytes. Shorten it to send.",
  send: "Send",
  sending: "Sending…",
  sent: "Sent",
  retrySend: "Send again",
  discardMessage: "Discard",
  sendFailed: (code: string) => {
    const platformVaultError = platformVaultErrorMessage(code);
    if (platformVaultError !== null) return platformVaultError;
    switch (code) {
      case "packet_payload_too_large":
        return "Message is too large.";
      case "packet_network_unavailable":
        return "Message could not be queued on this device.";
      case "pending_sends_full":
        return "Too many messages are waiting to send. Send or discard some first.";
      case "packet_delivery_failed":
        return "Your message could not be sent; your draft is still here.";
      default:
        return "Your message could not be sent; your draft is still here.";
    }
  },

  // Delivery (design-system 6.48: never "read"; DM-7: one label per real state).
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "queuedHere"
      | "inMailbox"
      | "sent"
      | "delivered"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Waiting to send";
      case "sending":
        return "Sending";
      case "notSent":
        return "Not sent";
      case "queuedHere":
        return "Queued on this device";
      case "inMailbox":
        return "In their mailbox";
      case "sent":
        return "Sent";
      case "delivered":
        return "Delivered";
      case "notDelivered":
        return "Not delivered";
      case "unknown":
        return "Delivery unknown";
    }
  },
  deliveryTickDescription: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "queuedHere"
      | "inMailbox"
      | "sent"
      | "delivered"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Goes out after the messages before it.";
      case "sending":
        return "Being saved on this device.";
      case "notSent":
        return "It was not saved. Try again or discard it.";
      case "queuedHere":
        return "Saved on this device. No device of theirs has confirmed it yet.";
      case "inMailbox":
        return "Their mailbox holds it until one of their devices picks it up.";
      case "sent":
        return "Sent from your account. This device keeps no receipt for it.";
      case "delivered":
        return "A device of theirs confirmed it arrived.";
      case "notDelivered":
        return "Delivery stopped. The message stays on this device.";
      case "unknown":
        return "The delivery state could not be fully refreshed.";
    }
  },
  deliveryRefreshFailed: (time: string) => `Delivery ticks couldn't refresh · tried ${time}`,
  deliveryRefreshRetrying: "Refreshing delivery ticks…",
  retryDeliveryFacts: "Try again",
  retryDelivery: "Retry delivery",
  retryRequested: "Retry requested.",
  retryFailedTitle: "Retry didn't start",
  cancelDelivery: "Cancel delivery",
  cancelDeliveryTitle: "Cancel this delivery?",
  cancelDeliveryDetail: (name: string) =>
    `It stops trying to reach ${name} and withdraws any mailbox copy. The message stays in your history on this device.`,
  keepDelivery: "Keep trying",
  cancelRequested: "Delivery cancelled.",
  cancelMailboxKeptTitle: "Delivery stopped, mailbox copy kept",
  cancelMailboxKeptDetail:
    "It stopped trying, but the mailbox copy could not be withdrawn. They may still receive it.",
  cancelNothingTitle: "Nothing to cancel",
  cancelNothingDetail: "This delivery had already finished.",
  cancelNoLongerNeeded: "This delivery already finished, so there is nothing to cancel.",
  cancelFailedTitle: "Cancelling didn't work",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profile",
  profileAdvanced: "Advanced",
  profileUnavailable: "Profile unavailable",
  profileUnavailableDetail:
    "You are no longer friends with this person, so their profile is not shown.",
  profileAbout: "About",
  profileAccountId: "Account ID",
  profileRelationship: "Relationship",
  localControls: "On this device",
  localControlsDetail:
    "History and read state are kept separately on each of your devices.",
  clearThisDeviceEllipsis: "Clear this device's copy…",
  clearThisDeviceTitle: "Clear this device's copy?",
  clearThisDeviceDetail: (name: string) =>
    `Your conversation with ${name} and its read state are removed from this device. This can't be undone.`,
  clearThisDeviceBoundary:
    "Their copy and your other devices keep the conversation.",
  clearConfirmWord: "clear",
  clearConfirmPrompt: (word: string) => `Type "${word}" to confirm`,
  confirmClearThisDevice: "Clear this device's copy",
  blockEllipsis: "Block…",
  blockPerson: "Block",
  blockTitle: (name: string) => `Block ${name}?`,
  blockDetail:
    "They can no longer message you or see your profile changes. You can unblock them later in People.",
  controlFailed: (code: string) =>
    platformVaultErrorMessage(code) ??
    "This action could not be completed.",
} as const;
