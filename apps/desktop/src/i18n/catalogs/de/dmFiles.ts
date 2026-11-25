import { commandErrorMessage } from "../../commandErrors";
/**
 * Files in direct messages (test round 1, T29h): the composer's attach button, a DM file's card in
 * the timeline and the panel, and why a send or a download failed. `errorMessage` covers the
 * `dm_attachment_*` codes and falls back to the Space composer's for the picker's
 * `space_attachment_selection_*` codes, which both kinds of selection share.
 */
export const dmFilesMessages = {
  // The composer.
  attachFiles: "Dateien anhängen",
  captionTooLarge: "Die Bildunterschrift ist zu lang. Kürze sie.",

  // A file's card.
  download: "Herunterladen",
  downloading: "Wird heruntergeladen…",
  cancelDownload: "Download abbrechen",
  retryDownload: "Erneut versuchen",
  save: "Speichern…",
  saving: "Wird gespeichert…",
  saved: (destination: string) => `Gespeichert unter ${destination}`,
  savedOffline: "Auf dem Gerät",

  // The pending row of a send with files.
  pendingFilesLabel: "Dateien werden gesendet",

  errorMessage: (code: string): string => commandErrorMessage("de", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("de", code, "dmFiles.sendFailed"),
} as const;
