// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Clique para viajar",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Conexão estável",
      delays: "Conexão lenta",
      suspended: "Sem conexão",
    },
    detail: {
      ready: "Sua conexão está funcionando bem.",
      storage: "O armazenamento precisa de atenção; o que está aqui continua legível.",
      starting: "Conectando…",
      waiting_for_account: "Conecta assim que sua conta estiver aberta.",
      unconfigured: "A conexão não está configurada.",
      stopped: "A conexão parou.",
      error: "A conexão encontrou um erro.",
    },
  },
  /** The link map (`LinkMap`): your terminus's sign and how each person is reached, for the list read aloud. */
  linkMap: {
    you: "Você",
    pathDirect: "direta",
    pathRelayed: "via relay",
    pathConnecting: "conectando",
    pathOnline: "on-line, sem conexão ativa",
    yourDevice: "seu dispositivo",
  },
  /** The ring flight's caption. */
  portal: {
    kicker: "Chegando agora",
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
  },
} as const;
