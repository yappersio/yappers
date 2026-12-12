import { commandErrorMessage } from "../../commandErrors";
export const messagesMessages = {
  mobileNameUnavailable: "Name unavailable",
  // Direct-message navigation.
  navLabel: "Messages",
  directMessages: "Direct messages",
  searchPeople: "Search people",
  goToPeople: "Go to People",
  // Appearance inspector (design-system 10.9).
  appearanceTitle: "Appearance",
  appearanceClose: "Close appearance",
  appearanceDefaultsTarget: "Messages defaults",
  appearanceChatTarget: "This chat",
  appearanceGroupMessages: "Messages",
  appearanceGroupBackground: "Background",
  appearanceBackgroundFill: "Fill",
  appearanceBackgroundNone: "None",
  appearanceBackgroundAccent: "Accent",
  appearanceManagedImage: "Your image",
  appearanceIncomingBubble: "Their messages",
  appearanceOutgoingBubble: "Your messages",
  appearanceBubbleRadius: "Bubble radius",
  appearanceNeutral: "Plain",
  appearanceSoft: "Soft bubble",
  appearanceAccent: "Accent bubble",
  appearanceUndo: "Undo",
  appearanceOpen: "Chat appearance",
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

  // The classic view.
  choosePerson: "Pick someone to talk to",
  openConversationShort: "Open conversation",
  noAcceptedPeopleTitle: "No friends yet",
  noAcceptedPeople:
    "Once you're friends with someone, message them here.",
  conversationWith: (name: string) => `Conversation with ${name}`,
  conversationActions: (name: string) => `Conversation with ${name}: more actions`,
  openProfile: (name: string) => `${name}'s profile`,
  conversationStartDivider: "Start of the conversation on this device",
  conversationStartEmpty:
    "Say hello.",

  // Timeline.
  timelineLabel: (name: string) => `Messages with ${name}`,
  loadingHistory: "Loading conversation…",
  loadingOlder: "Loading older messages…",
  retryOlder: "Try again",
  olderFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.olderFailed"),
  historyFailedTitle: "Couldn't load this chat",
  historyFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.historyFailed"),
  historyRefreshFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.historyRefreshFailed"),
  retryHistory: "Try again",
  historySyncing: (percent: string) => `Syncing history from your other devices… ${percent}`,
  today: "Today",
  yesterday: "Yesterday",
  newMessagesDivider: "New messages",
  needsNewerVersion: "Update Yappers to see this message",
  unreadableMessage: "This message can't be read",
  jumpToNew: (count: number) =>
    count === 0
      ? "Jump to the newest"
      : count === 1
        ? "1 new message"
        : `${count} new messages`,
  newMessageAnnouncement: (name: string, text: string) => `${name}: ${text}`,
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
    "It's removed for everyone. A modified app could keep a copy.",
  changeError: (code: string) => commandErrorMessage("en", code, "messages.changeError"),

  reactionFailed: "Couldn't change the reaction",
  pinMessage: "Pin message",
  unpinMessage: "Unpin message",
  pinnedMarker: "Pinned",
  pinnedOpen: "Pinned messages",
  pinnedClose: "Close pinned messages",
  pinnedEmpty: "No pinned messages in this chat yet.",
  pinnedLoading: "Loading pinned messages…",
  pinnedErrorTitle: "Couldn't load pins",
  pinnedMore: "Show more",
  pinTimeline: (name: string) => `${name} pinned a message`,
  pinFailed: "Couldn't pin the message",
  unpinFailed: "Couldn't unpin the message",
  reactionError: (code: string) => commandErrorMessage("en", code, "messages.reactionError"),

  // Pokes: an opt-in, live-only nudge. No message is stored.
  pokes: {
    action: "Poke",
    menu: (name: string) => `Poke actions for ${name}`,
    mute: "Don't accept pokes from this person",
    unmute: "Accept pokes from this person",
    received: (name: string) => `👋 ${name} poked you`,
    peerOff: (name: string) => `${name} doesn't accept pokes`,
    unreachable: "Couldn’t reach their device to send the poke.",
    offline: "Not online",
    muted: (name: string) => `You don't accept pokes from ${name}`,
    wait: (seconds: number) => `Wait ${seconds}s`,
    unavailable: "Poking isn't available here",
    selfOff: "Turn on Receive pokes to poke friends who have it on too.",
  },

  // Composer.
  composerPlaceholder: (name: string) => `Message ${name}`,
  mobileComposerPlaceholder: "Message…",
  composerLabel: (name: string) => `Message to ${name}`,
  byteCount: (count: string, limit: string) => `${count} / ${limit}`,
  draftTooLarge: "This message is too long. Shorten it to send.",
  send: "Send",
  sending: "Sending…",
  sent: "Sent",
  retrySend: "Send again",
  resendNeedsFiles: "Send again (pick the files again to resend them)",
  discardMessage: "Discard",
  sendFailed: (code: string) => commandErrorMessage("en", code, "messages.sendFailed"),

  // Mailbox custody and authenticated device receipts.
  deliveryTickLabel: (
    label:
      | "waiting"
      | "sending"
      | "notSent"
      | "sent"
      | "delivered"
      | "read"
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
      case "sent":
        return "Sent";
      case "delivered":
        return "Delivered";
      case "read":
        return "Read";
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
      | "sent"
      | "delivered"
      | "read"
      | "notDelivered"
      | "unknown",
  ) => {
    switch (label) {
      case "waiting":
        return "Goes out after the messages before it.";
      case "sending":
        return "Sending your message.";
      case "notSent":
        return "It was not saved. Try again or discard it.";
      case "sent":
        return "Sent from your account; no receipt on this device.";
      case "delivered":
        return "A device of theirs confirmed it arrived.";
      case "read":
        return "The other person read this message.";
      case "notDelivered":
        return "Delivery stopped. The message stays on this device.";
      case "unknown":
        return "The delivery state could not be fully refreshed.";
    }
  },
  // #33: the read of the conversation's message history failed, not delivery.
  deliveryRefreshFailed: (time: string) => `Message details couldn't load · tried ${time}`,
  deliveryRefreshRetrying: "Loading message details…",
  retryDeliveryFacts: "Try again",
  retryDelivery: "Retry delivery",
  retryRequested: "Retry requested.",
  retryFailedTitle: "Retry didn't start",
  cancelDelivery: "Cancel delivery",
  cancelDeliveryTitle: "Cancel this delivery?",
  cancelDeliveryDetail: (name: string) =>
    `Stops trying to reach ${name}. The message stays here.`,
  keepDelivery: "Keep trying",
  cancelRequested: "Sending canceled.",
  cancelNothingTitle: "Nothing to cancel",
  cancelNothingDetail: "This delivery had already finished.",
  cancelNoLongerNeeded: "This delivery already finished; nothing to cancel.",
  cancelFailedTitle: "Cancelling didn't work",
  diagnosticCode: (code: string) => `Diagnostic code: ${code}`,

  // Conversation profile (design-system 10.9).
  profileEyebrow: "Profile",
  profileAdvanced: "Advanced",
  profileUnavailable: "Profile unavailable",
  profileUnavailableDetail:
    "You're no longer friends, so their profile is hidden.",
  profileAbout: "About",
  profileGroupTrust: "Trust",
  profileGroupHistory: "History",
  profileGroupFriendship: "Friendship",
  localControls: "On this device",
  localControlsDetail:
    "Each of your devices keeps its own history.",
  clearThisDeviceEllipsis: "Clear on this device…",
  clearThisDeviceTitle: "Clear this device's copy?",
  clearThisDeviceDetail: (name: string) =>
    `Your chat with ${name} is removed from this device. This can't be undone.`,
  clearThisDeviceBoundary:
    "Their copy and your other devices keep the conversation.",
  clearConfirmWord: "clear",
  clearConfirmPrompt: (word: string) => `Type "${word}" to confirm`,
  confirmClearThisDevice: "Clear from device",
  blockEllipsis: "Block…",
  blockPerson: "Block",
  blockTitle: (name: string) => `Block ${name}?`,
  blockDetail:
    "They can't message you or see profile changes. Unblock anytime in People.",
  // #37: a message's info (when it was sent and when this device received it), and this device's clock.
  messageInfo: "Message info",
  messageSentAt: "Sent",
  messageReceivedAt: "Received",
  messageSource: "Source",
  messageInfoClockNote: "Sent is the author's time; Received is this device's.",
  clockOff: (amount: string, behind: boolean) => (behind ? `This device's clock is ~${amount} behind` : `This device's clock is ~${amount} ahead`),
  clockOffDetail: "Messages use the server's time meanwhile, so their order stays right.",
  clockOffUncorrected: (amount: string) => `Messages carry this device's time, ~${amount} off. Set the right time.`,
  clockAmount: (unit: "second" | "minute" | "hour", value: number) =>
    unit === "second" ? `${value} s` : unit === "minute" ? `${value} min` : `${value} h`,
  clockHowToFix: "How to fix",
  clockOpenSettings: "Open date & time settings",
  clockFixTitle: "Fix this device's clock",
  clockFixLead: "Turn on automatic date and time:",
  clockFixSteps: {
    windows: "Settings > Time & language > Date & time: turn on Set time automatically, then press Sync now.",
    macos: "System Settings > General > Date & Time: turn on Set time and date automatically.",
    linux: "In a terminal, run timedatectl set-ntp true.",
    android: "Settings > System > Date & time: turn on Set time automatically.",
    ios: "Settings > General > Date & Time: turn on Set Automatically.",
  },
  // #182: request a friend's copy of this chat after a restore.
  historyShare: {
    drawerRow: "Request history",
    tipLabel: "About requesting history",
    tip: (name: string) =>
      `Missing chats on this device? Ask ${name} for their copy. They say yes once, and the messages you picked appear here. Photos and files load when you open them.`,
    rangeLegend: "How far back",
    range7: "Last 7 days",
    range30: "Last 30 days",
    range90: "Last 90 days",
    rangeAll: "Everything",
    rangeDays: (days: number) => days === 1 ? "Last day" : `Last ${days} days`,
    chooseLine: (name: string) => `${name} approves once on their side.`,
    ask: (name: string) => `Ask ${name}`,
    waiting: (name: string) => `Waiting for ${name}`,
    getting: (done: number, total: number | null) =>
      total === null ? `${done} messages so far` : `${done} of about ${total} messages`,
    done: "History added",
    doneButton: "Done",
    ended: "Some messages didn't arrive",
    noAnswer: "No answer yet",
    askAgain: "Ask again",
    stop: "Stop",
    stateAsked: "Asked",
    stateGetting: "Getting messages",
    stateAdded: "Added",
    restoreHint: "Older messages aren't on this device",
    restoreAction: "Request history",
    dismiss: "Dismiss",
    messageInfo: (name: string) => `From ${name}'s copy`,
    restoredMarker: (name: string) => `(restored from ${name})`,
    restoredTip: (name: string) => `This message came back from ${name}'s copy after a restore. Edits you made later may be missing.`,
    bellRow: (name: string, range: string) => `${name} asks for your chat history · ${range}`,
    deviceLine: (time: string) => `Asked from a device added ${time} ago`,
    cardSend: "Send",
    cardDecline: "Decline",
    confirmTitle: "Send your chat history?",
    confirmText: (name: string, range: string) =>
      `${name} gets your copy of this chat (${range}). Say yes only if you're sure it's really them.`,
    confirmSend: "Send",
    sending: "Sending history",
    sent: "History sent",
    securityBell: (name: string, device: string) =>
      `Chat history with ${name} was requested on ${device}`,
  },
  controlFailed: (code: string) =>
    commandErrorMessage("en", code, "messages.controlFailed"),
} as const;
