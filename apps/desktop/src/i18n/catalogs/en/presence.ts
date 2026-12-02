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
  activity: {
    playing: (name: string) => `Playing ${name}`,
    listening: (name: string) => `Listening to ${name}`,
    using: (name: string) => `In ${name}`,
  },
  activitySettings: {
    title: "Activity status",
    description: "This device only. Off by default.",
    master: "Share what I'm doing",
    masterDescription:
      "Match running games and apps against a small built-in list every few seconds.",
    privacy:
      "Only the matched app name, its kind and when it started leave this device. Your process list never does.",
    shareWith: "Share with",
    everyone: "Everyone I share presence with",
    friends: "Friends only",
    friendsDescription:
      "Only Spaces whose other current members are all your accepted friends.",
    spaces: "Chosen Spaces",
    chooseSpaces: "Choose Spaces",
    music: "Show music",
    musicDescription:
      "Read the system media session. macOS has no public Now Playing API, so music is not detected there.",
    hidden: "Hidden apps",
    hiddenDescription: "A hidden app is never shared, even while it runs.",
    noHidden: "Nothing is hidden.",
    custom: "Your apps",
    customDescription:
      "Add an app the catalog does not know by its executable or app name.",
    customExecutable: "Executable or app name",
    customName: "Display name",
    customKind: "Kind",
    customPlaying: "Playing",
    customUsing: "Using",
    addApp: "Add app",
    removeApp: (name: string) => `Remove ${name}`,
    preview: "Live preview",
    previewDescription: "What other people see right now.",
    previewNothing: "Nothing right now.",
    previewOff: "Activity sharing is off.",
    checkNow: "Check now",
    lastChecked: (time: string) => `Checked ${time}`,
    mobileUnavailable:
      "Detection runs on desktop. Phones can show what others share and set a manual status in the profile.",
    invalidExecutable: "Enter the executable or app name.",
    invalidName: "Enter a display name.",
    invalidTooLong: "That entry is too long.",
    tooManyApps: "Remove an app before adding another.",
    loadFailedTitle: "Couldn't load these settings",
    loadFailed: "This device's activity settings could not be read.",
    saveFailedTitle: "That change was not saved",
    saveFailed: "Activity sharing may be off or unchanged.",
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
