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
} as const;
