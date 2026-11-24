// Catalog of the Relay pack (design-system 4.6): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-relay. Micro-labels are written in sentence case here and set in caps
// by their style (the name's own language decides the casing of names).

export const experienceRelayMessages = {
  doors: {
    /** The door column's head: "SPACES 04". */
    head: "Spaces",
    /** The vertical tag along the column's foot; the word in brackets is lime. */
    tag: "La gente se conecta [directamente]",
    /** The visible words of the two buttons under the doors (their full labels come from the host). */
    create: "Nuevo",
    join: "Unirse",
    /** The column's foot, under the seeded barcode: "Build 0.0.1" (the app's own version). */
    build: (version: string) => `Compilación ${version}`,
  },
  place: {
    /** The place card's chip: "NODE 01 // TKY". */
    node: (index: string) => `Nodo ${index}`,
    refreshing: "Actualizando",
    refreshFailed: "Falló la actualización",
  },
  peek: {
    channels: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} canal` : `${count} canales`;
    },
    unread: (count: number) => `${count} sin leer`,
    voice: "Voz en directo aquí",
    owner: "Propietario",
  },
  linkMap: {
    title: "Mapa de enlaces",
    /**
     * The word beside the title: what this device holds with the people on the map. Live: a
     * link is up to `links` of them; Idle: people are here but no link is; Waiting: nobody
     * but you; a map of your own devices counts them.
     */
    status: {
      live: (links: number) => `En vivo ${links}`,
      connecting: "Conectando",
      idle: "Inactivo",
      waiting: "Esperando",
      devices: (count: number) => {
        const rules = new Intl.PluralRules("es-ES");
        return rules.select(count) === "one" ? `${count} dispositivo` : `${count} dispositivos`;
      },
    },
    you: "Tú",
    relay: "Retransmisión",
    direct: (count: number) => `Directos ${count}`,
    relayed: (count: number) => `Retransmisión ${count}`,
    more: (count: number) => `+${count} más`,
    waiting: "Esperando a los demás",
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "directa",
    pathRelayed: "por retransmisión",
    pathConnecting: "conectando",
    pathOnline: "en línea, sin enlace activo",
    yourDevice: "tu dispositivo",
  },
  portal: {
    /** "RELAY JUMP // HOP 01 // PEER TO PEER". */
    kicker: ["Salto de retransmisión", "Salto 01", "Entre pares"],
    from: "De",
    to: "A",
    node: (index: string) => `Nodo ${index}`,
    members: (count: number) => {
      const rules = new Intl.PluralRules("es-ES");
      return rules.select(count) === "one" ? `${count} miembro` : `${count} miembros`;
    },
    log: "Registro",
    route: "Ruta",
    local: "Local",
    open: "Abierto",
    peerToPeer: "Entre pares",
    ok: "OK",
    /** "RESOLVING ISTANBUL" (the name keeps its own language). */
    resolving: "Resolviendo {name}",
    /** One segment of the tape: "RELAY JUMP > TKY -> IST > HOP 01 > ". */
    tape: (from: string, to: string) => `Salto de retransmisión ▸ ${from} → ${to} ▸ Salto 01 ▸ `,
  },
  home: {
    /** The Home poster's chip: "NODE // HOME". */
    node: "Nodo",
    home: "Inicio",
  },
} as const;
