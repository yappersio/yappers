import { commandErrorMessage } from "../../commandErrors";
/**
 * Files in direct messages (test round 1, T29h): the composer's attach button, a DM file's card in
 * the timeline and the panel, and why a send or a download failed. `errorMessage` covers the
 * `dm_attachment_*` codes and falls back to the Space composer's for the picker's
 * `space_attachment_selection_*` codes, which both kinds of selection share.
 */
export const dmFilesMessages = {
  // The composer.
  attachFiles: "Adjuntar archivos",
  captionTooLarge: "El texto es demasiado largo. Acórtalo.",

  // A file's card.
  download: "Descargar",
  downloading: "Descargando…",
  cancelDownload: "Cancelar descarga",
  retryDownload: "Reintentar",
  save: "Guardar…",
  saving: "Guardando…",
  saved: (destination: string) => `Guardado en ${destination}`,
  savedOffline: "En el dispositivo",

  // The pending row of a send with files.
  pendingFilesLabel: "Archivos en envío",

  errorMessage: (code: string): string => commandErrorMessage("en", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("en", code, "dmFiles.sendFailed"),
} as const;
