// Catalog of the Relay pack (design-system 4.6): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-relay. Micro-labels are written in sentence case here and set in caps
// by their style (the name's own language decides the casing of names).

export const experienceRelayMessages = {
  doors: {
    /** The visible words of the two buttons under the doors (their full labels come from the host). */
    create: "Nouveau",
    join: "Rejoindre",
  },
  place: {
    refreshing: "Actualisation",
    refreshFailed: "Échec de l'actualisation",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
    unread: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} non lu` : `${count} non lus`;
    },
    voice: "Vocal en direct ici",
    owner: "Propriétaire",
  },
  linkMap: {
    title: "Carte des liens",
    /**
     * The word beside the title: what this device holds with the people on the map. Live: a
     * link is up to `links` of them; Idle: people are here but no link is; Waiting: nobody
     * but you; a map of your own devices counts them.
     */
    status: {
      live: (links: number) => `En direct ${links}`,
      connecting: "Connexion",
      idle: "Inactif",
      waiting: "En attente",
      devices: (count: number) => {
        const plural = new Intl.PluralRules("fr-FR").select(count);
        return plural === "one" ? `${count} appareil` : `${count} appareils`;
      },
    },
    you: "Toi",
    relay: "Relais",
    direct: (count: number) => `Direct ${count}`,
    relayed: (count: number) => `Relais ${count}`,
    more: (count: number) => `+${count} de plus`,
    waiting: "En attente des autres",
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direct",
    pathRelayed: "via un relais",
    pathConnecting: "connexion",
    pathOnline: "en ligne, sans lien actif",
    yourDevice: "ton appareil",
  },
  portal: {
    /** "RELAY JUMP". */
    kicker: ["Saut relais"],
    /** The caption under the route line; the local variant for a route on this device. */
    caption: {
      peerToPeer: "Pair à pair · chiffré",
      local: "Local · chiffré",
    },
    /** "RESOLVING ISTANBUL" (the name keeps its own language). */
    resolving: "Résolution de {name}",
    /** One segment of the tape: "RELAY JUMP > TKY -> IST > ". */
    tape: (from: string, to: string) => `Saut relais ▸ ${from} → ${to} ▸ `,
  },
} as const;
