/**
 * The Downloads menu in the title bar (test 0.0.1 #12) and the progress line a file's card shows
 * while it downloads (#10).
 */
export const downloadsMessages = {
  title: "Downloads",
  running: "Läuft",
  ended: "Fertig",
  empty: "Noch keine Downloads",
  clear: "Fertige löschen",
  open: "Öffnen",
  save: "Speichern",
  showInFolder: "Im Ordner anzeigen",
  cancel: "Download abbrechen",
  failed: "Fehlgeschlagen",
  cancelled: "Abgebrochen",
  /** Where a file came from: a DM, or a Space's channel. */
  fromDm: (peer: string) => `DM · ${peer}`,
  fromSpace: (space: string, channel: string) => `${space} · #${channel}`,
  /** "4.2 MB/s". */
  speed: (size: string) => `${size}/s`,
  percent: (value: string) => `${value}%`,
  /** A file that brings no bytes now: whose device it waits for. */
  waitingFor: (name: string) => `Warte auf ${name}`,
  waitingForOwnDevice: "Warte auf dein anderes Gerät",
} as const;
