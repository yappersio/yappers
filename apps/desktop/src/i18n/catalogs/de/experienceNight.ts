// Catalog of the Night Transit pack (design-system 4.2): the words its decor
// and portals overlay on art. Experience names stay in appearance. Owned by
// P2-night.

export const experienceNightMessages = {
  peek: {
    /** The hint on a station's peek (the mockup's "Click to travel"). */
    travel: "Klicken zum Reisen",
  },
  /** The service card (`ContextCard`): the network state of this device as transit service. */
  service: {
    title: {
      good: "Verbindung stabil",
      delays: "Verbindung langsam",
      suspended: "Keine Verbindung",
    },
    detail: {
      ready: "Deine Verbindung funktioniert.",
      storage: "Der Speicher braucht Aufmerksamkeit; was hier liegt, bleibt lesbar.",
      starting: "Verbinden…",
      waiting_for_account: "Verbindet, sobald dein Konto offen ist.",
      unconfigured: "Die Verbindung ist nicht eingerichtet.",
      stopped: "Die Verbindung wurde getrennt.",
      error: "Bei der Verbindung ist ein Fehler aufgetreten.",
    },
  },
  /** The link map (`LinkMap`): your terminus's sign and how each person is reached, for the list read aloud. */
  linkMap: {
    you: "Du",
    pathDirect: "direkt",
    pathRelayed: "über Relay",
    pathConnecting: "verbindet",
    pathOnline: "online, keine aktive Verbindung",
    yourDevice: "dein Gerät",
  },
  /** The ring flight's caption. */
  portal: {
    kicker: "Jetzt einfahrend",
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
  },
} as const;
