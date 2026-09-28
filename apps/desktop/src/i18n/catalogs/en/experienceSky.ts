// Catalog of the Open Sky pack (design-system 4.1): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-sky.

export const experienceSkyMessages = {
  /** The Space header's sync strip, which says something only when it is true. */
  header: {
    refreshing: "Catching up\u2026",
    failed: "Couldn't refresh",
    /** The strip's calm line: the one fact that is always true. */
    encrypted: "End-to-end encrypted",
  },
  /** The channel start's title; `{name}` is the channel's name, set in its own language. */
  channelStart: "Welcome to #{name}",
  /** The portal's title card: the destination's facts, only when the backend reported them. */
  portal: {
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
  },
} as const;
