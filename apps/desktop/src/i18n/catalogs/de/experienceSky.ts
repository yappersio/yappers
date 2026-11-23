// Catalog of the Open Sky pack (design-system 4.1): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-sky.

export const experienceSkyMessages = {
  /** The Space header's sync strip, which says something only when it is true. */
  header: {
    refreshing: "Wird abgeglichen\u2026",
    failed: "Aktualisieren fehlgeschlagen",
  },
  /** The portal's title card: the destination's facts, only when the backend reported them. */
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
  },
} as const;
