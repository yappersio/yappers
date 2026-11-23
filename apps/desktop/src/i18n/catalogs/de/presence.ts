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
    groupDescription: "This device only.",
    shareStatus: "Show when I'm online",
    shareStatusDescription:
      "Space members see when you're online and last seen.",
    typingIndicators: "Typing indicators",
    typingIndicatorsDescription:
      "See when others type, and let them see you.",
    hiddenNote:
      "People connected directly can still tell you're online.",
    loadFailedTitle: "Couldn't load these settings",
    loadFailed: "This device's presence settings could not be read.",
    saveFailedTitle: "That change was not saved",
    saveFailedApplied: "It applies until Yappers restarts.",
    saveFailedUnchanged: "Nothing was changed.",
    saveFailedUnknown: "These switches may be out of date. Reopen this page.",
  },
} as const;
