// Catalog of the Aperture pack (design-system 4.3): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-lens.

export const experienceLensMessages = {
  /** The Space identity under the lens row: presence and the channel list's refresh state. */
  header: {
    here: (formatted: string) => `${formatted} aquí`,
    refreshing: "Actualizando\u2026",
    failed: "No se pudo actualizar",
  },
  /** The lens peek's fact for the Space on screen. */
  peek: {
    here: "Estás aquí",
  },
  /**
   * The portal: the barrel's engraving (set in capitals along the ring) and
   * the caption pill; facts appear only when the backend reported them.
   */
  portal: {
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    id: (code: string) => `ID ${code}`,
  },
} as const;
