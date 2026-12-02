/** Transférer et les menus de fichier. */
export const forwardMessages = {
  forwarded: "Transféré",

  forward: "Transférer",
  forwardFile: "Transférer le fichier",
  copyImage: "Copier l'image",
  imageCopied: "Image copiée",
  copyImageFailed: "Impossible de copier l'image.",
  saveAs: "Enregistrer sous…",
  fileActions: "Fichier",

  title: "Transférer à",
  search: "Rechercher des discussions",
  clearSearch: "Effacer la recherche",
  resultCount: (count: number): string => (count === 1 ? "1 discussion" : `${count} discussions`),
  noMatch: (query: string): string => (query === "" ? "Aucune discussion vers laquelle transférer pour l'instant." : `Aucune discussion ne correspond à « ${query} ».`),
  loading: "Chargement des discussions…",
  listLabel: "Discussions vers lesquelles transférer",
  people: "Personnes",
  groups: "Groupes",
  channel: (channel: string, space: string): string => `#${channel} · ${space}`,
  chosen: (count: number, limit: number): string => `${count} sur ${limit} choisies`,
  limitReached: (limit: number): string => `Tu peux transférer à ${limit} discussions à la fois au maximum.`,
  send: "Transférer",
  sendTo: (count: number): string => (count === 1 ? "Transférer à 1 discussion" : `Transférer à ${count} discussions`),
  cancel: "Annuler",
  sending: "Transfert…",

  sent: (count: number): string => (count === 1 ? "Transféré à 1 discussion" : `Transféré à ${count} discussions`),
  partlyFailed: (failed: number, total: number): string => `Impossible de transférer à ${failed} discussions sur ${total}.`,
  failed: "Impossible de transférer le message.",

  downloadFirstTitle: "Télécharger d'abord les fichiers ?",
  downloadFirstDetail: (count: number): string =>
    count === 1
      ? "Un fichier de ce message n'est pas encore sur cet appareil. Un transfert envoie ta propre copie, il est donc d'abord téléchargé."
      : `${count} fichiers de ce message ne sont pas encore sur cet appareil. Un transfert envoie tes propres copies, ils sont donc d'abord téléchargés.`,
  downloadFirstConfirm: "Télécharger",
  downloadFailed: "Un fichier n'a pas pu être téléchargé, donc rien n'a été transféré.",
};
