// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  /** The station sign's glass chip (the mockup's `.spacecard__top .chip-glass`): Space channels are end-to-end encrypted. */
  spaceCard: {
    e2ee: "End-to-end encrypted",
  },
  /** The beginning of a channel (the mockup's `.empty`): its title and the channel's promise. */
  channelStart: {
    title: (channelName: string) => `This is the start of #${channelName}`,
    e2ee: "Every message here syncs peer to peer and stays end-to-end encrypted, even when nobody else is online.",
  },
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Click to travel",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Good service",
      delays: "Delays",
      suspended: "Service suspended",
    },
    detail: {
      ready: "The network is running on this device.",
      storage: "Content storage needs maintenance. Messages and files already here stay readable.",
      starting: "The network is starting on this device.",
      waiting_for_account: "The network starts once this device has an account.",
      unconfigured: "The network is not set up on this device.",
      stopped: "The network is stopped on this device.",
      error: "The network reported an error on this device.",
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
