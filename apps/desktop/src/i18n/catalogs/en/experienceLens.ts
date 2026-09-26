// Catalog of the Aperture pack (design-system 4.3): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-lens.

export const experienceLensMessages = {
  /** The Space identity under the lens row: presence and the channel list's refresh state. */
  header: {
    here: (formatted: string) => `${formatted} here`,
    refreshing: "Refreshing\u2026",
    failed: "Couldn't refresh",
  },
  /** The lens peek's fact for the Space on screen. */
  peek: {
    here: "You are here",
  },
  /** The channel start: `{name}` is the channel's name, set in its own language. */
  channelStart: {
    title: "Welcome to #{name}",
    body: "This channel lives on its members' devices and syncs whenever two of you meet.",
  },
  /**
   * The portal: the barrel's engraving (set in capitals along the ring) and
   * the caption pill; facts appear only when the backend reported them.
   */
  portal: {
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
    encrypted: "End-to-end encrypted",
    id: (code: string) => `ID ${code}`,
  },
} as const;
