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
} as const;
