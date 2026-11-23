// Catalog of the Aperture pack (design-system 4.3): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-lens.

export const experienceLensMessages = {
  /** The Space identity under the lens row: presence and the channel list's refresh state. */
  header: {
    here: (formatted: string) => `${formatted} aqui`,
    refreshing: "Atualizando\u2026",
    failed: "Não foi possível atualizar",
  },
  /** The lens peek's fact for the Space on screen. */
  peek: {
    here: "Você está aqui",
  },
  /**
   * The portal: the barrel's engraving (set in capitals along the ring) and
   * the caption pill; facts appear only when the backend reported them.
   */
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
    id: (code: string) => `ID ${code}`,
  },
} as const;
