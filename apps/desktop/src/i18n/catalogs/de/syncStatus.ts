/**
 * The logo's sync status: what is syncing now, in counts, device names and
 * times only. A row appears only when it applies.
 */
export const syncStatusMessages = {
  label: "Sync-Status",
  title: "Sync-Status",
  catchingUpTitle: "Wird abgeglichen",
  unavailable: "Status nicht verfügbar.",
  retry: "Erneut versuchen",
  connection: {
    onlineDirect: "Online, direkt",
    onlineServers: "Online, über Yappers-Server",
    offline: "Offline, neuer Versuch",
  },
  devices: {
    upToDate: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `Auf ${formatted} ${plural === "one" ? "Gerät" : "Geräten"} aktuell`;
    },
    syncingWith: (name: string) => `Abgleich mit ${name}`,
  },
  spaces: {
    upToDate: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `${formatted} ${plural === "one" ? "Space" : "Spaces"} aktuell`;
    },
    catchingUp: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `${formatted} ${plural === "one" ? "Space wird" : "Spaces werden"} abgeglichen`;
    },
    records: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `${formatted} ${plural === "one" ? "Eintrag" : "Einträge"} noch abzurufen`;
    },
  },
  messages: {
    waiting: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `${formatted} ${plural === "one" ? "Nachricht wartet" : "Nachrichten warten"} auf das Senden`;
    },
    noneWaiting: "Keine Nachrichten warten auf das Senden",
    checked: (ago: string) => `geprüft ${ago}`,
    checkedNow: "gerade geprüft",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} hochladen, ${downloads} herunterladen · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} hochladen, ${downloads} herunterladen`,
    uploading: (formatted: string, percent: string) => `${formatted} hochladen · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} hochladen`,
    downloading: (formatted: string, percent: string) => `${formatted} herunterladen · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} herunterladen`,
    percent: (formatted: string) => `${formatted}%`,
    progressLabel: "Dateiübertragungen",
    openDownloads: "Downloads öffnen",
  },
  backup: {
    lastBackup: (ago: string) => `Zuletzt gesichert ${ago}`,
    lastBackupNow: "Gerade eben gesichert",
    never: "Noch nicht gesichert",
    holding: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `Bewahrt Backups für ${formatted} ${plural === "one" ? "Freund" : "Freunde"} auf`;
    },
  },
  call: {
    inCall: (formatted: string) => {
      const plural = new Intl.PluralRules("de-DE").select(Number(formatted.replaceAll(".", "")));
      return `Im Anruf: ${formatted} ${plural === "one" ? "Person" : "Personen"}`;
    },
  },
} as const;
