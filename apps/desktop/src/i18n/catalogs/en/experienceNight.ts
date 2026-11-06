// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Click to travel",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Connection stable",
      delays: "Connection slow",
      suspended: "No connection",
    },
    detail: {
      ready: "Your connection is working fine.",
      storage: "Storage needs attention; what's here stays readable.",
      starting: "Connecting…",
      waiting_for_account: "Connects once your account is open.",
      unconfigured: "The connection is not set up.",
      stopped: "The connection stopped.",
      error: "The connection hit an error.",
    },
  },
  /** The link map (`LinkMap`): your terminus's sign and how each person is reached, for the list read aloud. */
  linkMap: {
    you: "You",
    pathDirect: "direct",
    pathRelayed: "relayed",
    pathConnecting: "connecting",
    pathOnline: "online, no live link",
    yourDevice: "your device",
  },
  /** The ring flight's caption. */
  portal: {
    kicker: "Now arriving",
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
  },
} as const;
