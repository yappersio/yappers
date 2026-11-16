/**
 * The logo's sync status: what is syncing now, in counts, device names and
 * times only. A row appears only when it applies.
 */
export const syncStatusMessages = {
  label: "Sync status",
  title: "Sync status",
  catchingUpTitle: "Catching up",
  unavailable: "Status unavailable.",
  retry: "Try again",
  connection: {
    onlineDirect: "Online, direct",
    onlineServers: "Online, through Yappers servers",
    offline: "Offline, retrying",
  },
  devices: {
    upToDate: (formatted: string) => `Up to date on ${formatted} device${formatted === "1" ? "" : "s"}`,
    syncingWith: (name: string) => `Syncing with ${name}`,
  },
  spaces: {
    upToDate: (formatted: string) => `${formatted} Space${formatted === "1" ? "" : "s"} up to date`,
    catchingUp: (formatted: string) => `Catching up ${formatted} Space${formatted === "1" ? "" : "s"}`,
    records: (formatted: string) => `${formatted} record${formatted === "1" ? "" : "s"} left to fetch`,
  },
  messages: {
    waiting: (formatted: string) => `${formatted} message${formatted === "1" ? "" : "s"} waiting to send`,
    noneWaiting: "No messages waiting to send",
    checked: (ago: string) => `checked ${ago}`,
    checkedNow: "checked just now",
  },
  files: {
    summary: (uploads: string, downloads: string, percent: string) =>
      `${uploads} uploading, ${downloads} downloading · ${percent}`,
    summaryPlain: (uploads: string, downloads: string) =>
      `${uploads} uploading, ${downloads} downloading`,
    uploading: (formatted: string, percent: string) => `${formatted} uploading · ${percent}`,
    uploadingPlain: (formatted: string) => `${formatted} uploading`,
    downloading: (formatted: string, percent: string) => `${formatted} downloading · ${percent}`,
    downloadingPlain: (formatted: string) => `${formatted} downloading`,
    percent: (formatted: string) => `${formatted}%`,
    progressLabel: "File transfers",
    openDownloads: "Open Downloads",
  },
  backup: {
    lastBackup: (ago: string) => `Last backed up ${ago}`,
    lastBackupNow: "Last backed up just now",
    never: "Not backed up yet",
    holding: (formatted: string) => `Holding backups for ${formatted} friend${formatted === "1" ? "" : "s"}`,
  },
  call: {
    inCall: (formatted: string) => `In a call: ${formatted} ${formatted === "1" ? "person" : "people"}`,
  },
} as const;
