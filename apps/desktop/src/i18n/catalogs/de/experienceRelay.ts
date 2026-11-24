// Catalog of the Relay pack (design-system 4.6): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-relay. Micro-labels are written in sentence case here and set in caps
// by their style (the name's own language decides the casing of names).

export const experienceRelayMessages = {
  doors: {
    /** The door column's head: "SPACES 04". */
    head: "Spaces",
    /** The vertical tag along the column's foot; the word in brackets is lime. */
    tag: "Menschen verbinden sich [direkt]",
    /** The visible words of the two buttons under the doors (their full labels come from the host). */
    create: "Neu",
    join: "Beitreten",
    /** The column's foot, under the seeded barcode: "Build 0.0.1" (the app's own version). */
    build: (version: string) => `Build ${version}`,
  },
  place: {
    /** The place card's chip: "NODE 01 // TKY". */
    node: (index: string) => `Node ${index}`,
    refreshing: "Wird aktualisiert",
    refreshFailed: "Aktualisierung fehlgeschlagen",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
    unread: (count: number) => `${count} ungelesen`,
    voice: "Sprachchat hier aktiv",
    owner: "Eigentümer",
  },
  linkMap: {
    title: "Verbindungskarte",
    /**
     * The word beside the title: what this device holds with the people on the map. Live: a
     * link is up to `links` of them; Idle: people are here but no link is; Waiting: nobody
     * but you; a map of your own devices counts them.
     */
    status: {
      live: (links: number) => `Live ${links}`,
      connecting: "Verbinden",
      idle: "Im Leerlauf",
      waiting: "Warten",
      devices: (count: number) => {
        const plural = new Intl.PluralRules("de-DE").select(count);
        return `${count} ${plural === "one" ? "Gerät" : "Geräte"}`;
      },
    },
    you: "Du",
    relay: "Relay",
    direct: (count: number) => `Direkt ${count}`,
    relayed: (count: number) => `Relay ${count}`,
    more: (count: number) => `+${count} weitere`,
    waiting: "Warten auf andere",
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direkt",
    pathRelayed: "über Relay",
    pathConnecting: "verbindet",
    pathOnline: "online, keine aktive Verbindung",
    yourDevice: "dein Gerät",
  },
  portal: {
    /** "RELAY JUMP // HOP 01 // PEER TO PEER". */
    kicker: ["Relay-Sprung", "Hop 01", "Peer to Peer"],
    from: "Von",
    to: "Nach",
    node: (index: string) => `Node ${index}`,
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
    log: "Log",
    route: "Route",
    local: "Lokal",
    open: "Offen",
    peerToPeer: "Peer to Peer",
    ok: "OK",
    /** "RESOLVING ISTANBUL" (the name keeps its own language). */
    resolving: "Löse {name} auf",
    /** One segment of the tape: "RELAY JUMP > TKY -> IST > HOP 01 > ". */
    tape: (from: string, to: string) => `Relay-Sprung ▸ ${from} → ${to} ▸ Hop 01 ▸ `,
  },
  home: {
    /** The Home poster's chip: "NODE // HOME". */
    node: "Node",
    home: "Start",
  },
} as const;
