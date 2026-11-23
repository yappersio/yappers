// Catalog of the Pixel City pack (design-system 4.5): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-pixel. Sign labels are written in sentence case here and set in caps by
// their style (the name's own language decides the casing of names).

export const experiencePixelMessages = {
  skyline: {
    /** The crane's and the door's signs (their full labels come from the host). */
    create: "Novo",
    join: "Entrar",
  },
  place: {
    refreshing: "Atualizando",
    refreshFailed: "Não foi possível atualizar",
    retry: "Tentar de novo",
    /** "6 here now": members online. */
    hereNow: (count: string) => `${count} aqui agora`,
    members: (count: number, shown: string) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${shown} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
    unread: (count: number) => `${count} não lidas`,
    voice: "Voz ao vivo aqui",
    owner: "Proprietário",
  },
  linkMap: {
    you: "Você",
    more: (count: number) => `+${count}`,
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direta",
    pathRelayed: "por um relay",
    pathConnecting: "conectando",
    pathOnline: "on-line, sem conexão ativa",
    yourDevice: "seu dispositivo",
  },
  building: {
    /** The Space menu's entry, in Pixel City only. */
    choose: "Escolher prédio",
    title: (space: string) => `Prédio: ${space}`,
    description: "Escolha o prédio deste Space na sua cidade.",
    automatic: "Automático",
    use: "Usar prédio",
    failed: "Não foi possível salvar o prédio neste dispositivo.",
    loadFailed: "Não foi possível abrir o seletor de prédios.",
    names: {
      "lattice-tower": "Torre de treliça",
      "round-tower": "Torre redonda",
      "clock-tower": "Torre do relógio",
      lighthouse: "Farol",
      "radio-mast": "Antena de rádio",
      "suspension-bridge": "Ponte pênsil",
      "ferris-wheel": "Roda-gigante",
      observatory: "Observatório",
      "wind-turbines": "Turbinas eólicas",
      kiln: "Forno",
      "water-tower": "Caixa-d'água",
      skyscraper: "Arranha-céu",
      windmill: "Moinho de vento",
      "tv-tower": "Torre de TV",
      "harbour-crane": "Guindaste portuário",
      "castle-keep": "Torre do castelo",
      "library": "Biblioteca",
      "market-hall": "Mercado",
      "ferry": "Balsa",
      "stadium": "Estádio",
      "dam": "Represa",
      "rocket-pad": "Plataforma de foguetes",
      "radio-telescope": "Radiotelescópio",
      "oil-rig": "Plataforma de petróleo",
      "train-station": "Estação de trem",
      "pyramid": "Pirâmide",
      "aqueduct": "Aqueduto",
      "cable-car": "Teleférico",
      "coastal-beacon": "Farol costeiro",
      "campsite": "Acampamento",
    },
  },
  portal: {
    /** The travel card's kicker after the departing name: "TOKYO CREW -> ENTERING". */
    entering: "Entrando",
    channels: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "canal" : "canais"}`;
    },
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
  },
} as const;
