// Catalog of the Aperture pack (design-system 4.3): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-lens.

export const experienceLensMessages = {
  /** The Space identity under the lens row: presence and the channel list's refresh state. */
  header: {
    here: (formatted: string) => `${formatted} ici`,
    refreshing: "Actualisation\u2026",
    failed: "Impossible d'actualiser",
  },
  /** The lens peek's fact for the Space on screen. */
  peek: {
    here: "Tu es ici",
  },
  /**
   * The portal: the barrel's engraving (set in capitals along the ring) and
   * the caption pill; facts appear only when the backend reported them.
   */
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
    id: (code: string) => `ID ${code}`,
  },
} as const;
