// Catalog of the Pixel City pack (design-system 4.5): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-pixel. Sign labels are written in sentence case here and set in caps by
// their style (the name's own language decides the casing of names).

export const experiencePixelMessages = {
  skyline: {
    /** The crane's and the door's signs (their full labels come from the host). */
    create: "Neu",
    join: "Beitreten",
  },
  place: {
    refreshing: "Wird aktualisiert",
    refreshFailed: "Aktualisieren fehlgeschlagen",
    retry: "Erneut versuchen",
    /** "6 here now": members online. */
    hereNow: (count: string) => `${count} jetzt hier`,
    members: (count: number, shown: string) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${shown} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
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
    you: "Du",
    more: (count: number) => `+${count}`,
    /** How a peer in the list is reached, for assistive technology. */
    pathDirect: "direkt",
    pathRelayed: "über Relay",
    pathConnecting: "verbindet",
    pathOnline: "online, keine aktive Verbindung",
    yourDevice: "dein Gerät",
  },
  building: {
    /** The Space menu's entry, in Pixel City only. */
    choose: "Gebäude wählen",
    title: (space: string) => `Gebäude: ${space}`,
    description: "Wähle das Gebäude dieses Space auf deiner Skyline.",
    automatic: "Automatisch",
    use: "Gebäude verwenden",
    failed: "Das Gebäude konnte auf diesem Gerät nicht gespeichert werden.",
    loadFailed: "Die Gebäudeauswahl konnte nicht geöffnet werden.",
    names: {
      "lattice-tower": "Gitterturm",
      "round-tower": "Rundturm",
      "clock-tower": "Uhrturm",
      lighthouse: "Leuchtturm",
      "radio-mast": "Sendemast",
      "suspension-bridge": "Hängebrücke",
      "ferris-wheel": "Riesenrad",
      observatory: "Observatorium",
      "wind-turbines": "Windräder",
      kiln: "Brennofen",
      "water-tower": "Wasserturm",
      skyscraper: "Wolkenkratzer",
      windmill: "Windmühle",
      "tv-tower": "Fernsehturm",
      "harbour-crane": "Hafenkran",
      "castle-keep": "Burgfried",
      "library": "Bibliothek",
      "market-hall": "Markthalle",
      "ferry": "Fähre",
      "stadium": "Stadion",
      "dam": "Staudamm",
      "rocket-pad": "Raketenrampe",
      "radio-telescope": "Radioteleskop",
      "oil-rig": "Bohrinsel",
      "train-station": "Bahnhof",
      "pyramid": "Pyramide",
      "aqueduct": "Aquädukt",
      "cable-car": "Seilbahn",
      "coastal-beacon": "Küstenleuchtfeuer",
      "campsite": "Campingplatz",
    },
  },
  portal: {
    /** The travel card's kicker after the departing name: "TOKYO CREW -> ENTERING". */
    entering: "Einfahrt",
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
  },
} as const;
