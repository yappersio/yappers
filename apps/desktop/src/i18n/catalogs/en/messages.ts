export const messagesMessages = {
  routeTitle: "Messages",
  routeSummary: "Private conversations stored on this device",
  classicTitle: "Classic",
  choosePerson: "Choose an accepted person",
  choosePersonDetail:
    "Private conversations are available only for accepted relationships.",
  noAcceptedPeople: "No accepted people are available.",
  openConversation: (name: string) => `Open conversation with ${name}`,
  conversationWith: (name: string) => `Conversation with ${name}`,
  openProfile: (name: string) => `Open ${name}'s profile`,
  localHistoryNotice: "Conversation history and read state belong to this device.",
  timeline: "Conversation history on this device",
  loadingHistory: "Loading conversation history",
  loadingOlder: "Loading older messages",
  loadOlder: "Load older messages",
  retryOlder: "Retry older messages",
  emptyHistory: "No messages in this device's history.",
  historyFailed: "Conversation history could not be loaded on this device.",
  historyRefreshFailed:
    "New history could not be refreshed. Existing messages remain available.",
  retryHistory: "Retry history",
  sentAt: (time: string) => `Sent at ${time}`,
  jumpToNew: (count: number) => `${count} new messages · Jump`,
  readOnThisDevice: (archiveSeq: string) =>
    `Read on this device through archive sequence ${archiveSeq}.`,
  messageDraft: "Message draft",
  composerPlaceholder: "Write a message",
  byteCount: (count: number, limit: number) => `${count} / ${limit} bytes`,
  draftTooLarge: "Message must be no more than 16384 UTF-8 bytes.",
  send: "Send",
  sending: "Sending",
  sendFailed: (code: string) => {
    switch (code) {
      case "packet_payload_too_large":
        return "Message is too large.";
      case "packet_network_unavailable":
        return "Message could not be queued on this device.";
      case "packet_delivery_failed":
        return "Message send failed. Your draft is still here.";
      default:
        return `Message send failed. Your draft is still here. Diagnostic code: ${code}`;
    }
  },
  deliveryState: (
    state: "pending" | "queued" | "verified" | "failed" | "degraded",
  ) => {
    switch (state) {
      case "pending":
        return "Waiting for a verified receipt";
      case "queued":
        return "Submitted to mailbox · Queued";
      case "verified":
        return "Receipt verified";
      case "failed":
        return "Delivery needs attention";
      case "degraded":
        return "Delivery state could not be fully refreshed";
    }
  },
  deliveryRefreshFailed:
    "Delivery activity could not be refreshed. Unproven messages remain neutral.",
  deliveryRefreshing: "Refreshing delivery facts",
  retryDelivery: "Retry delivery",
  retryPending: "Requesting retry",
  retryFailed: (code: string) => `Retry failed. Diagnostic code: ${code}`,
  profileEyebrow: "Conversation profile",
  profileUnavailable: "Profile unavailable",
  profileDisplayName: "Display name",
  profileAbout: "About",
  profileStatusNotPresence: "Status (not presence)",
  profileAccountId: "Account ID",
  profileRelationship: "Relationship",
  profileNotProvided: "Not provided",
  localControls: "Local controls",
  localControlsDetail:
    "Conversation history and read state are stored separately on each device.",
  clearThisDevice: "Clear history on this device",
  clearThisDeviceTitle: "Clear history on this device?",
  clearThisDeviceDetail:
    "This removes this conversation history and read state from this device only.",
  clearThisDeviceBoundary:
    "It does not remove the other person's copy or history stored on another device.",
  confirmClearThisDevice: "Clear this device",
  blockPerson: "Block person",
  controlFailed: (code: string) =>
    `Conversation action failed. Diagnostic code: ${code}`,
} as const;
