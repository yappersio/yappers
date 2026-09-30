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
  captionTooLarge: "A caption with files can hold up to 8,192 bytes. Shorten it to send.",

  // A file's card.
  download: "Download",
  downloading: "Downloading…",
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
        return "The sender's device is offline; try again later.";
      case "dm_attachment_sender_device_gone":
        return "The device that holds this file is no longer one of the sender's. It can't be downloaded.";
      case "dm_attachment_transfer_failed":
        return "The download was interrupted. Try again; it continues where it stopped.";
      case "dm_attachment_network_unavailable":
        return "The network is off on this device. Turn it on, then try again.";
      case "dm_attachment_storage_unavailable":
        return "This device couldn't read or store the file. Check the free space, then try again.";
      case "dm_attachment_contact_unavailable":
        return "You can no longer exchange files with this person.";
      case "dm_attachment_not_found":
        return "This message is no longer on this device.";
      case "dm_attachment_not_downloaded":
        return "This file isn't on this device yet. Download it first.";
      case "dm_attachment_preview_too_large":
        return "This file is too large to preview. Save it instead.";
      case "dm_attachment_corrupt":
        return "The file doesn't match what the message says, so it can't be used.";
      case "dm_attachment_text_too_long":
        return "The caption is too long. It can hold up to 8,192 bytes.";
      case "dm_attachment_invalid_input":
        return "These files can't be used. Attach them again.";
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
        return "These files are no longer ready to send. Attach them again.";
      case "dm_attachment_contact_unavailable":
        return "You can no longer send files to this person.";
      case "dm_attachment_storage_unavailable":
        return "The files couldn't be read or stored. Check that they're still there and that there's room, then try again.";
      case "dm_attachment_text_too_long":
        return "The caption is too long. It can hold up to 8,192 bytes.";
      case "dm_attachment_invalid_input":
        return "These files can't be sent. Attach them again.";
      case "dm_attachment_internal":
        return "Something went wrong on this device. Try again.";
      default:
        return messagesMessages.sendFailed(code);
    }
  },
} as const;
