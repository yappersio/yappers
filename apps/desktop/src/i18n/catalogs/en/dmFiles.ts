import { messagesMessages } from "./messages";
import { scopedSpacesMessages } from "./scopedSpaces";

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

  errorMessage: (code: string): string => {
    switch (code) {
      case "dm_attachment_sender_unreachable":
        return "This file is unavailable from the sender's devices right now.";
      case "dm_attachment_sender_device_gone":
        return "This file cannot be downloaded from the removed sending device.";
      case "dm_attachment_transfer_failed":
        return "The download was interrupted.";
      case "peer_needs_update":
        return "The sender needs to update Yappers for this.";
      case "dm_attachment_network_unavailable":
        return "The network is unavailable on this device right now.";
      case "dm_attachment_storage_unavailable":
        return "This device could not read or save the file.";
      case "dm_attachment_contact_unavailable":
        return "You can no longer exchange files with this person.";
      case "dm_attachment_not_found":
        return "This message is no longer on this device.";
      case "dm_attachment_not_downloaded":
        return "Download this file before opening it.";
      case "dm_attachment_preview_too_large":
        return "Save this file to open it; it is too large to preview.";
      case "dm_attachment_corrupt":
        return "This file failed its integrity check and cannot be opened.";
      case "dm_attachment_text_too_long":
        return "The caption exceeds the 8,192-byte limit.";
      case "dm_attachment_invalid_input":
        return "Attach these files again to use them.";
      case "dm_attachment_internal":
        return "Something went wrong on this device.";
      default:
        return scopedSpacesMessages.errorMessage(code);
    }
  },

  /** Why a send with files stopped, on its pending row; other failures read as a text message's. */
  sendFailed: (code: string): string => {
    switch (code) {
      case "space_attachment_selection_invalid":
      case "space_attachment_selection_expired":
        return "Attach these files again before sending.";
      case "dm_attachment_contact_unavailable":
        return "You can no longer send files to this person.";
      case "dm_attachment_storage_unavailable":
        return "The files could not be read or stored; check them and the free space.";
      case "dm_attachment_text_too_long":
        return "The caption exceeds the 8,192-byte limit.";
      case "dm_attachment_invalid_input":
        return "Attach these files again before sending.";
      case "dm_attachment_internal":
        return "Try again; something went wrong on this device.";
      default:
        return messagesMessages.sendFailed(code);
    }
  },
} as const;
