// Catalog of the Relay pack (design-system 4.6): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-relay. Micro-labels are written in sentence case here and set in caps
// by their style (the name's own language decides the casing of names).

export const experienceRelayMessages = {
  doors: {
    /** The door column's head: "SPACES 04". */
    head: "Spaces",
    /** The vertical tag along the column's foot; the word in brackets is lime. */
    tag: "Pessoas se conectam [diretamente]",
    /** The visible words of the two buttons under the doors (their full labels come from the host). */
    create: "Novo",
    join: "Entrar",
    /** The column's foot, under the seeded barcode: "Build 0.0.1" (the app's own version). */
    build: (version: string) => `Build ${version}`,
  },
  place: {
    /** The place card's chip: "NODE 01 // TKY". */
    node: (index: string) => `Nó ${index}`,
    refreshing: "Atualizando",
    refreshFailed: "Falha ao atualizar",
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
    title: "Mapa de conexões",
    /**
     * The word beside the title: what this device holds with the people on the map. Live: a
     * link is up to `links` of them; Idle: people are here but no link is; Waiting: nobody
     * but you; a map of your own devices counts them.
     */
    status: {
      live: (links: number) => `Ativos ${links}`,
      connecting: "Conectando",
      idle: "Inativo",
      waiting: "Aguardando",
      devices: (count: number) => {
        const plural = new Intl.PluralRules("pt-BR");
        return `${count} ${plural.select(count) === "one" ? "dispositivo" : "dispositivos"}`;
      },
    },
    you: "Você",
    relay: "Relay",
    direct: (count: number) => `Diretos ${count}`,
    relayed: (count: number) => `Via relay ${count}`,
    more: (count: number) => `mais ${count}`,
    waiting: "Aguardando outras pessoas",
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direta",
    pathRelayed: "por um relay",
    pathConnecting: "conectando",
    pathOnline: "on-line, sem conexão ativa",
    yourDevice: "seu dispositivo",
  },
  portal: {
    /** "RELAY JUMP // HOP 01 // PEER TO PEER". */
    kicker: ["Salto de relay", "Salto 01", "Ponto a ponto"],
    from: "De",
    to: "Para",
    node: (index: string) => `Nó ${index}`,
    members: (count: number) => {
      const plural = new Intl.PluralRules("pt-BR");
      return `${count} ${plural.select(count) === "one" ? "membro" : "membros"}`;
    },
    log: "Registro",
    route: "Rota",
    local: "Local",
    open: "Abrir",
    peerToPeer: "Ponto a ponto",
    ok: "OK",
    /** "RESOLVING ISTANBUL" (the name keeps its own language). */
    resolving: "Resolvendo {name}",
    /** One segment of the tape: "RELAY JUMP > TKY -> IST > HOP 01 > ". */
    tape: (from: string, to: string) => `Salto de relay ▸ ${from} → ${to} ▸ Salto 01 ▸ `,
  },
  home: {
    /** The Home poster's chip: "NODE // HOME". */
    node: "Nó",
    home: "Início",
  },
} as const;
