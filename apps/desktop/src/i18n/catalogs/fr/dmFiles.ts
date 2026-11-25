import { commandErrorMessage } from "../../commandErrors";
/**
 * Files in direct messages (test round 1, T29h): the composer's attach button, a DM file's card in
 * the timeline and the panel, and why a send or a download failed. `errorMessage` covers the
 * `dm_attachment_*` codes and falls back to the Space composer's for the picker's
 * `space_attachment_selection_*` codes, which both kinds of selection share.
 */
export const dmFilesMessages = {
  // The composer.
  attachFiles: "Joindre des fichiers",
  captionTooLarge: "La légende est trop longue. Raccourcis-la.",

  // A file's card.
  download: "Télécharger",
  downloading: "Téléchargement…",
  cancelDownload: "Annuler le téléchargement",
  retryDownload: "Réessayer",
  save: "Enregistrer…",
  saving: "Enregistrement…",
  saved: (destination: string) => `Enregistré dans ${destination}`,
  savedOffline: "Sur l'appareil",

  // The pending row of a send with files.
  pendingFilesLabel: "Fichiers en cours d'envoi",

  errorMessage: (code: string): string => commandErrorMessage("fr", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("fr", code, "dmFiles.sendFailed"),
} as const;
