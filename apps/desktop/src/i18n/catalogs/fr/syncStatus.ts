/**
 * The logo's sync status: what is syncing now, in counts, device names and
 * times only. A row appears only when it applies.
 */
export const syncStatusMessages = {
  label: "État de la synchro",
  title: "État de la synchro",
  catchingUpTitle: "Mise à jour",
  unavailable: "État indisponible.",
  retry: "Réessayer",
  connection: {
    onlineDirect: "En ligne, direct",
    onlineServers: "En ligne, via les serveurs Yappers",
    offline: "Hors ligne, nouvelle tentative",
  },
  devices: {
    upToDate: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `À jour sur ${formatted} appareil` : `À jour sur ${formatted} appareils`;
    },
    syncingWith: (name: string) => `Synchronisation avec ${name}`,
  },
  spaces: {
    upToDate: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `${formatted} Space à jour` : `${formatted} Spaces à jour`;
    },
    catchingUp: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `Mise à jour de ${formatted} Space` : `Mise à jour de ${formatted} Spaces`;
    },
    records: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `${formatted} enregistrement à récupérer` : `${formatted} enregistrements à récupérer`;
    },
  },
  messages: {
    waiting: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `${formatted} message en attente d'envoi` : `${formatted} messages en attente d'envoi`;
    },
    noneWaiting: "Aucun message en attente d'envoi",
    checked: (ago: string) => `vérifié ${ago}`,
    checkedNow: "vérifié à l'instant",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} en envoi, ${downloads} en téléchargement · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} en envoi, ${downloads} en téléchargement`,
    uploading: (formatted: string, percent: string) => `${formatted} en envoi · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} en envoi`,
    downloading: (formatted: string, percent: string) => `${formatted} en téléchargement · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} en téléchargement`,
    percent: (formatted: string) => `${formatted}%`,
    progressLabel: "Transferts de fichiers",
    openDownloads: "Ouvrir les téléchargements",
  },
  backup: {
    lastBackup: (ago: string) => `Dernière sauvegarde ${ago}`,
    lastBackupNow: "Dernière sauvegarde à l'instant",
    never: "Pas encore sauvegardé",
    holding: (formatted: string) => {
      const count = Number(formatted.replace(/\s/g, ""));
      const plural = new Intl.PluralRules("fr-FR").select(count);
      return plural === "one"
        ? `Garde la sauvegarde de ${formatted} ami`
        : `Garde les sauvegardes de ${formatted} amis`;
    },
  },
  call: {
    inCall: (formatted: string) => {
      const plural = new Intl.PluralRules("fr-FR").select(Number(formatted.replace(/\s/g, "")));
      return plural === "one" ? `En appel : ${formatted} personne` : `En appel : ${formatted} personnes`;
    },
  },
} as const;
