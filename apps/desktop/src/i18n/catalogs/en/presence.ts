// Presence and typing (test round 1, T29d and T29e): the typing line above a
// Space channel's composer, and this device's two choices in Settings >
// Privacy. Both choices apply to this device only (ADR 0055 decisions 64 and
// 67), which the words say wherever they could be read the other way.

export const presenceMessages = {
  /**
   * The typing line is assembled around the names, which it draws bold:
   * `<name>` + `one`, `<name>` + `and` + `<name>` + `two`, or `<name>` + `comma` + `<name>` + `and` +
   * `<name>` + `two`; more than three typers are not named.
   */
  typing: {
    one: " is typing…",
    comma: ", ",
    and: " and ",
    two: " are typing…",
    several: "Several people are typing…",
  },
  settings: {
    groupTitle: "Presence & typing",
    groupDescription: "Kept on this device only. Your other devices keep their own choice.",
    shareStatus: "Show when I'm online",
    shareStatusDescription:
      "Members of your Spaces see this device as online, and when it was last seen. Off, they see it as offline and are not told when it was last seen.",
    typingIndicators: "Typing indicators",
    typingIndicatorsDescription:
      "Show when others are typing, and let them see when you are. Off, this device neither sends nor shows typing.",
    hiddenNote:
      "Members this device is directly connected to can still tell that it is connected.",
    loadFailedTitle: "Presence settings unavailable",
    loadFailed: "This device's presence settings could not be read.",
    saveFailedTitle: "That change was not saved",
    saveFailedApplied: "It applies until Yappers restarts; then this device goes back to the saved choice.",
    saveFailedUnchanged: "Nothing was changed.",
    saveFailedUnknown: "The switches may not show what this device does now. Reopen this page to check.",
  },
} as const;
