// Catalog of the Pixel City pack (design-system 4.5): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-pixel. Sign labels are written in sentence case here and set in caps by
// their style (the name's own language decides the casing of names).

export const experiencePixelMessages = {
  skyline: {
    /** The crane's and the door's signs (their full labels come from the host). */
    create: "Nouveau",
    join: "Rejoindre",
  },
  place: {
    refreshing: "Actualisation",
    refreshFailed: "Impossible d'actualiser",
    retry: "Réessayer",
    /** "6 here now": members online. */
    hereNow: (count: string) => `${count} ici maintenant`,
    members: (count: number, shown: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${shown} membre` : `${shown} membres`;
    },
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
    you: "Toi",
    more: (count: number) => `+${count}`,
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direct",
    pathRelayed: "via un relais",
    pathConnecting: "connexion",
    pathOnline: "en ligne, sans lien actif",
    yourDevice: "ton appareil",
  },
  building: {
    /** The Space menu's entry, in Pixel City only. */
    choose: "Choisir un bâtiment",
    title: (space: string) => `Bâtiment : ${space}`,
    description: "Choisis le bâtiment de ce Space sur ta ligne d'horizon.",
    automatic: "Automatique",
    use: "Utiliser ce bâtiment",
    failed: "Impossible d'enregistrer le bâtiment sur cet appareil.",
    loadFailed: "Impossible d'ouvrir le sélecteur de bâtiment.",
    names: {
      "lattice-tower": "Tour en treillis",
      "round-tower": "Tour ronde",
      "clock-tower": "Tour de l'horloge",
      lighthouse: "Phare",
      "radio-mast": "Pylône radio",
      "suspension-bridge": "Pont suspendu",
      "ferris-wheel": "Grande roue",
      observatory: "Observatoire",
      "wind-turbines": "Éoliennes",
      kiln: "Four",
      "water-tower": "Château d'eau",
      skyscraper: "Gratte-ciel",
      windmill: "Moulin",
      "tv-tower": "Tour de télévision",
      "harbour-crane": "Grue portuaire",
      "castle-keep": "Donjon",
      "library": "Bibliothèque",
      "market-hall": "Halle du marché",
      "ferry": "Ferry",
      "stadium": "Stade",
      "dam": "Barrage",
      "rocket-pad": "Pas de tir",
      "radio-telescope": "Radiotélescope",
      "oil-rig": "Plateforme pétrolière",
      "train-station": "Gare",
      "pyramid": "Pyramide",
      "aqueduct": "Aqueduc",
      "cable-car": "Téléphérique",
      "coastal-beacon": "Balise côtière",
      "campsite": "Camping",
    },
  },
  portal: {
    /** The travel card's kicker after the departing name: "TOKYO CREW -> ENTERING". */
    entering: "Entrée",
    channels: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} salon` : `${count} salons`;
    },
    members: (count: number) => {
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one" ? `${count} membre` : `${count} membres`;
    },
  },
} as const;
