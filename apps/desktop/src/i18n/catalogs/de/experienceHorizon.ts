// Catalog of the Horizon pack (design-system 4.4): the words its decor and
// portals overlay on art. Experience names stay in appearance. Owned by
// P2-horizon. Micro-labels are written in sentence case here and set in caps
// by their style (a name keeps its own language's casing).

export const experienceHorizonMessages = {
  header: {
    refreshing: "Wird aktualisiert",
    failed: "Aktualisieren fehlgeschlagen",
  },
  peek: {
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
    unread: (count: number) => `${count} ungelesen`,
    voiceHere: "Du bist hier im Sprachkanal",
    owner: "Der Space gehört dir",
    here: "Du bist hier",
    travel: "Klicken zum Reisen",
  },
  network: {
    /** The Network card's title in a call: "Voice with 4 peers". */
    voice: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `Sprachrunde mit ${count} ${plural === "one" ? "Person" : "Personen"}`;
    },
    direct: (count: number) => `${count} direkt`,
    relayed: (count: number) => `${count} über Relay`,
    connecting: (count: number) => `${count} verbinden`,
    online: "Online",
    starting: "Verbinden",
    offline: "Offline",
    error: "Netzwerkfehler",
    notConfigured: "Nicht eingerichtet",
    devices: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Gerät" : "Geräte"}`;
    },
    thisDevice: "Nur dieses Gerät",
    storage: "Speicher braucht Aufmerksamkeit",
  },
  linkMap: {
    you: "Du",
    more: (count: number) => `+${count} weitere`,
    pathDirect: "direkt",
    pathRelayed: "über Relay",
    pathConnecting: "verbindet",
    pathOnline: "online, keine aktive Verbindung",
    yourDevice: "dein Gerät",
  },
  portal: {
    members: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Mitglied" : "Mitglieder"}`;
    },
    channels: (count: number) => {
      const plural = new Intl.PluralRules("de-DE").select(count);
      return `${count} ${plural === "one" ? "Kanal" : "Kanäle"}`;
    },
  },
  home: {
    /** The artworks' names, set in caps on the hero with their coordinates. */
    /** Latitude and longitude with the degree sign: "41.01 N 28.98 E". */
    coordinates: (latitude: string, longitude: string) => `${latitude}\u00b0 N ${longitude}\u00b0 O`,
  },
} as const;
