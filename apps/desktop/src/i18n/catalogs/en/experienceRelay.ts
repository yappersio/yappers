// Catalog of the Relay pack (design-system 4.6): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-relay. Micro-labels are written in sentence case here and set in caps
// by their style (the name's own language decides the casing of names).
// Encryption is stated only where it is true: Space channels are end-to-end
// encrypted (owner decision D2, flipped 2026-09-26).

export const experienceRelayMessages = {
  encryption: {
    /** The concept's abbreviation, drawn; assistive technology gets `full`. */
    short: "E2EE",
    full: "End-to-end encrypted",
  },
  doors: {
    /** The door column's head: "SPACES 04". */
    head: "Spaces",
    /** The vertical tag along the column's foot; the word in brackets is lime. */
    tag: "People connect [directly]",
    /** The visible words of the two buttons under the doors (their full labels come from the host). */
    create: "New Space",
    join: "Join",
    /** The column's foot, under the seeded barcode: "Build 0.1.0" (the app's own version). */
    build: (version: string) => `Build ${version}`,
  },
  place: {
    /** The place card's chip: "NODE 01 // TKY". */
    node: (index: string) => `Node ${index}`,
    refreshing: "Refreshing",
    refreshFailed: "Refresh failed",
  },
  peek: {
    channels: (count: number) => `${count} channel${count === 1 ? "" : "s"}`,
    unread: (count: number) => `${count} unread`,
    voice: "Voice live here",
    owner: "Owner",
  },
  channelStart: {
    kicker: "Start of channel",
    /** "WELCOME TO #GENERAL" (the name keeps its own language). */
    welcome: "Welcome to #{name}",
    history: "History lives on members' devices",
  },
  linkMap: {
    title: "Link map",
    /**
     * The word beside the title: what this device holds with the people on the map. Live: a
     * link is up to `links` of them; Idle: people are here but no link is; Waiting: nobody
     * but you; a map of your own devices counts them.
     */
    status: {
      live: (links: number) => `Live ${links}`,
      connecting: "Connecting",
      idle: "Idle",
      waiting: "Waiting",
      devices: (count: number) => `${count} device${count === 1 ? "" : "s"}`,
    },
    you: "You",
    relay: "Relay",
    direct: (count: number) => `Direct ${count}`,
    relayed: (count: number) => `Relay ${count}`,
    more: (count: number) => `+${count} more`,
    waiting: "Waiting for peers",
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direct",
    pathRelayed: "through a relay",
    pathConnecting: "connecting",
    pathOnline: "online, no live link",
    yourDevice: "your device",
  },
  portal: {
    /** "RELAY JUMP // HOP 01 // PEER TO PEER". */
    kicker: ["Relay jump", "Hop 01", "Peer to peer"],
    from: "From",
    to: "To",
    node: (index: string) => `Node ${index}`,
    members: (count: number) => `${count} member${count === 1 ? "" : "s"}`,
    log: "Log",
    route: "Route",
    local: "Local",
    open: "Open",
    peerToPeer: "Peer to peer",
    ok: "OK",
    /** "RESOLVING ISTANBUL" (the name keeps its own language). */
    resolving: "Resolving {name}",
    /** One segment of the tape: "RELAY JUMP > TKY -> IST > HOP 01 > ". */
    tape: (from: string, to: string) => `Relay jump ▸ ${from} → ${to} ▸ Hop 01 ▸ `,
  },
  home: {
    /** The Home poster's chip: "NODE // HOME". */
    node: "Node",
    home: "Home",
  },
} as const;
