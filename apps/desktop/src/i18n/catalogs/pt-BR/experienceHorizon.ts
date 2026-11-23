// Catalog of the Horizon pack (design-system 4.4): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-horizon. Micro-labels are written in sentence case here and set in caps
// by their style (a name keeps its own language's casing).

export const experienceHorizonMessages = {
  header: {
    refreshing: "Atualizando",
    failed: "Não foi possível atualizar",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
    unread: (count: number) => `${count} não lidas`,
    voiceHere: "Você está na voz aqui",
    owner: "Este Space é seu",
    here: "Você está aqui",
    travel: "Clique para viajar",
  },
  network: {
    /** The Network card's title in a call: "Voice with 4 peers". */
    voice: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `Voz com ${count} ${plural.select(count) === "one" ? "pessoa" : "pessoas"}`;
    },
    direct: (count: number) => `${count} diretos`,
    relayed: (count: number) => `${count} via relay`,
    connecting: (count: number) => `${count} conectando`,
    online: "On-line",
    starting: "Conectando",
    offline: "Off-line",
    error: "Erro de rede",
    notConfigured: "Não configurado",
    devices: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "dispositivo" : "dispositivos"}`;
    },
    thisDevice: "Somente este dispositivo",
    storage: "O armazenamento precisa de atenção",
  },
  linkMap: {
    you: "Você",
    more: (count: number) => `+${count} mais`,
    pathDirect: "direta",
    pathRelayed: "por um relay",
    pathConnecting: "conectando",
    pathOnline: "on-line, sem conexão ativa",
    yourDevice: "seu dispositivo",
  },
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
  },
  home: {
    /** The artworks' names, set in caps on the hero with their coordinates. */
    /** Latitude and longitude with the degree sign: "41.01 N 28.98 E". */
    coordinates: (latitude: string, longitude: string) => `${latitude}\u00b0 N ${longitude}\u00b0 E`,
  },
} as const;
