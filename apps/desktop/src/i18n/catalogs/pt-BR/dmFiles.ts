import { commandErrorMessage } from "../../commandErrors";
/**
 * Files in direct messages (test round 1, T29h): the composer's attach button, a DM file's card in
 * the timeline and the panel, and why a send or a download failed. `errorMessage` covers the
 * `dm_attachment_*` codes and falls back to the Space composer's for the picker's
 * `space_attachment_selection_*` codes, which both kinds of selection share.
 */
export const dmFilesMessages = {
  // The composer.
  attachFiles: "Anexar arquivos",
  captionTooLarge: "A legenda é longa demais. Encurte-a.",

  // A file's card.
  download: "Baixar",
  downloading: "Baixando…",
  cancelDownload: "Cancelar download",
  retryDownload: "Tentar de novo",
  save: "Salvar…",
  saving: "Salvando…",
  saved: (destination: string) => `Salvo em ${destination}`,
  savedOffline: "No dispositivo",

  // The pending row of a send with files.
  pendingFilesLabel: "Arquivos sendo enviados",

  errorMessage: (code: string): string => commandErrorMessage("pt-BR", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("pt-BR", code, "dmFiles.sendFailed"),
} as const;
