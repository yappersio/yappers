// Catalog of the Horizon pack (design-system 4.4): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-horizon. Micro-labels are written in sentence case here and set in caps
// by their style (a name keeps its own language's casing). Encryption is
// stated only where it is true: Space channels and voice are end-to-end
// encrypted (owner decision D2, flipped 2026-09-26).

export const experienceHorizonMessages = {
  encryption: {
    /** The concept's abbreviation, drawn; assistive technology gets `full`. */
    short: "E2EE",
    full: "End-to-end encrypted",
  },
  header: {
    refreshing: "Refreshing",
    failed: "Couldn't refresh",
  },
  peek: {
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
    unread: (count: number) => `${count} unread`,
    voiceHere: "You're in voice here",
    owner: "You own this Space",
    here: "You are here",
    travel: "Click to travel",
  },
  network: {
    /** The Network card's title in a call: "Voice with 4 peers". */
    voice: (count: number) => `Voice with ${count} peer${count === 1 ? "" : "s"}`,
    direct: (count: number) => `${count} direct`,
    relayed: (count: number) => `${count} through a relay`,
    connecting: (count: number) => `${count} connecting`,
    online: "Online",
    starting: "Connecting",
    offline: "Offline",
    error: "Network error",
    notConfigured: "Not set up",
    devices: (count: number) => `${count} device${count === 1 ? "" : "s"}`,
    thisDevice: "This device only",
    mailboxReady: "Mailbox reachable",
    mailboxDown: "Mailbox unreachable",
    storage: "Storage needs attention",
  },
  linkMap: {
    you: "You",
    more: (count: number) => `+${count} more`,
    pathDirect: "direct",
    pathRelayed: "through a relay",
    pathConnecting: "connecting",
    pathOnline: "online, no live link",
    yourDevice: "your device",
  },
  portal: {
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
  },
  home: {
    /** The artworks' names, set in caps on the hero with their coordinates. */
    artworks: { tokyo: "Tokyo", istanbul: "Istanbul" },
    /** Latitude and longitude with the degree sign: "41.01 N 28.98 E". */
    coordinates: (latitude: string, longitude: string) => `${latitude}\u00b0 N ${longitude}\u00b0 E`,
  },
} as const;
