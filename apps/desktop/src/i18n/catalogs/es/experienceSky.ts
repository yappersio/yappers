// Catalog of the Open Sky pack (design-system 4.1): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-sky.

export const experienceSkyMessages = {
  /** The Space header's sync strip, which says something only when it is true. */
  header: {
    refreshing: "Poniéndose al día\u2026",
    failed: "No se pudo actualizar",
  },
  /** The portal's title card: the destination's facts, only when the backend reported them. */
  portal: {
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
  },
} as const;
