import { commandErrorMessage } from "../../commandErrors";
/**
 * Files in direct messages (test round 1, T29h): the composer's attach button, a DM file's card in
 * the timeline and the panel, and why a send or a download failed. `errorMessage` covers the
 * `dm_attachment_*` codes and falls back to the Space composer's for the picker's
 * `space_attachment_selection_*` codes, which both kinds of selection share.
 */
export const dmFilesMessages = {
  // The composer.
  attachFiles: "Attach files",
  captionTooLarge: "Shorten the caption to fit the 8,192-byte limit.",

  // A file's card.
  download: "Download",
  downloading: "Downloading…",
  cancelDownload: "Cancel download",
  retryDownload: "Try again",
  save: "Save…",
  saving: "Saving…",
  saved: (destination: string) => `Saved to ${destination}`,
  savedOffline: "Saved offline",

  // The pending row of a send with files.
  pendingFilesLabel: "Files being sent",

  errorMessage: (code: string): string => commandErrorMessage("en", code, "dmFiles.errorMessage"),

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => commandErrorMessage("en", code, "dmFiles.sendFailed"),
} as const;
