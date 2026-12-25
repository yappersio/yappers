/**
 * The Downloads menu in the title bar (test 0.0.1 #12) and the progress line a file's card shows
 * while it downloads (#10).
 */
export const downloadsMessages = {
  title: "Téléchargements",
  running: "En cours",
  ended: "Terminés",
  empty: "Aucun téléchargement",
  clear: "Effacer les terminés",
  open: "Ouvrir",
  save: "Enregistrer",
  showInFolder: "Afficher dans le dossier",
  cancel: "Annuler le téléchargement",
  failed: "Échec",
  cancelled: "Annulé",
  /** Where a file came from: a DM, or a Space's channel. */
  fromDm: (peer: string) => `MP · ${peer}`,
  fromSpace: (space: string, channel: string) => `${space} · #${channel}`,
  /** "4.2 MB/s". */
  speed: (size: string) => `${size}/s`,
  percent: (value: string) => `${value}%`,
  /** A file that brings no bytes now: whose device it waits for. */
  waitingFor: (name: string) => `En attente de ${name}`,
  waitingForOwnDevice: "En attente de ton autre appareil",
} as const;
