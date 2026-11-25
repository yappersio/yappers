// Catalog of the Open Sky pack (design-system 4.1): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-sky.

export const experienceSkyMessages = {
  /** The Space header's sync strip, which says something only when it is true. */
  header: {
    refreshing: "Mise à jour\u2026",
    failed: "Impossible d'actualiser",
  },
  /** The portal's title card: the destination's facts, only when the backend reported them. */
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
  },
} as const;
