// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Clique pour voyager",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Connexion stable",
      delays: "Connexion lente",
      suspended: "Aucune connexion",
    },
    detail: {
      ready: "Ta connexion fonctionne bien.",
      storage: "Le stockage nécessite ton attention ; ce qui est ici reste lisible.",
      starting: "Connexion…",
      waiting_for_account: "Se connecte dès que ton compte est ouvert.",
      unconfigured: "La connexion n'est pas configurée.",
      stopped: "La connexion s'est arrêtée.",
      error: "La connexion a rencontré une erreur.",
    },
  },
  /** The link map (`LinkMap`): your terminus's sign and how each person is reached, for the list read aloud. */
  linkMap: {
    you: "Toi",
    pathDirect: "direct",
    pathRelayed: "via relais",
    pathConnecting: "connexion",
    pathOnline: "en ligne, sans lien actif",
    yourDevice: "ton appareil",
  },
  /** The ring flight's caption. */
  portal: {
    kicker: "Arrivée imminente",
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
  },
} as const;
