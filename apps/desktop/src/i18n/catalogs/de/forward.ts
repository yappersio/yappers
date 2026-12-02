/** Weiterleiten und die Dateimenüs. */
export const forwardMessages = {
  forwarded: "Weitergeleitet",

  forward: "Weiterleiten",
  forwardFile: "Datei weiterleiten",
  copyImage: "Bild kopieren",
  imageCopied: "Bild kopiert",
  copyImageFailed: "Das Bild konnte nicht kopiert werden.",
  saveAs: "Speichern unter…",
  fileActions: "Datei",

  title: "Weiterleiten an",
  search: "Chats durchsuchen",
  clearSearch: "Suche leeren",
  resultCount: (count: number): string => (count === 1 ? "1 Chat" : `${count} Chats`),
  noMatch: (query: string): string => (query === "" ? "Noch keine Chats zum Weiterleiten." : `Kein Chat passt zu „${query}“.`),
  loading: "Chats werden geladen…",
  listLabel: "Chats zum Weiterleiten",
  people: "Personen",
  groups: "Gruppen",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${count} von ${limit} gewählt`,
  limitReached: (limit: number): string => `Du kannst an bis zu ${limit} Chats gleichzeitig weiterleiten.`,
  send: "Weiterleiten",
  sendTo: (count: number): string => (count === 1 ? "An 1 Chat weiterleiten" : `An ${count} Chats weiterleiten`),
  cancel: "Abbrechen",
  sending: "Wird weitergeleitet…",

  sent: (count: number): string => (count === 1 ? "An 1 Chat weitergeleitet" : `An ${count} Chats weitergeleitet`),
  partlyFailed: (failed: number, total: number): string => `An ${failed} von ${total} Chats konnte nicht weitergeleitet werden.`,
  failed: "Die Nachricht konnte nicht weitergeleitet werden.",

  downloadFirstTitle: "Zuerst die Dateien laden?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "Eine Datei dieser Nachricht ist noch nicht auf diesem Gerät. Beim Weiterleiten wird deine eigene Kopie gesendet, deshalb wird sie zuerst geladen."
      : `${count} Dateien dieser Nachricht sind noch nicht auf diesem Gerät. Beim Weiterleiten werden deine eigenen Kopien gesendet, deshalb werden sie zuerst geladen.`,
  downloadFirstConfirm: "Laden",
  downloadFailed: "Eine Datei konnte nicht geladen werden, daher wurde nichts weitergeleitet.",
};
