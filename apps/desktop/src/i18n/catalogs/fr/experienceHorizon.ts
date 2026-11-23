// Catalog of the Horizon pack (design-system 4.4): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-horizon. Micro-labels are written in sentence case here and set in caps
// by their style (a name keeps its own language's casing).

export const experienceHorizonMessages = {
  header: {
    refreshing: "Actualisation",
    failed: "Impossible d'actualiser",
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
    voiceHere: "Tu es en vocal ici",
    owner: "Tu possèdes ce Space",
    here: "Tu es ici",
    travel: "Clique pour voyager",
  },
  network: {
    /** The Network card's title in a call: "Voice with 4 peers". */
    voice: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? "Vocal avec 1 personne" : `Vocal avec ${count} personnes`;
    },
    direct: (count: number) => `${count} en direct`,
    relayed: (count: number) => `${count} via un relais`,
    connecting: (count: number) => `${count} en connexion`,
    online: "En ligne",
    starting: "Connexion",
    offline: "Hors ligne",
    error: "Erreur réseau",
    notConfigured: "Non configuré",
    devices: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} appareil` : `${count} appareils`;
    },
    thisDevice: "Cet appareil uniquement",
    storage: "Le stockage nécessite ton attention",
  },
  linkMap: {
    you: "Toi",
    more: (count: number) => `+${count} de plus`,
    pathDirect: "direct",
    pathRelayed: "via un relais",
    pathConnecting: "connexion",
    pathOnline: "en ligne, sans lien actif",
    yourDevice: "ton appareil",
  },
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
  },
  home: {
    /** The artworks' names, set in caps on the hero with their coordinates. */
    /** Latitude and longitude with the degree sign: "41.01 N 28.98 E". */
    coordinates: (latitude: string, longitude: string) => `${latitude}\u00b0 N ${longitude}\u00b0 E`,
  },
} as const;
