// Pure decisions about the files of a direct message (test round 1, T29h): which state the card
// wears, which failures a later try can clear, and what a pending send shows of its files.

import type {
  DmAttachmentSelectionRef,
  DmAttachmentSnapshot,
  DmAttachmentState,
} from "../../bridge/dmAttachmentsBridge";
import type { AttachmentCardState } from "../../shared/ui/composite/HubAttachmentCard";

/**
 * The attachment card's state for a DM file (design-system 6.49). A failed download is `downloadable`
 * again while a try can help, and `unavailable` once it cannot (a block, a cleared conversation).
 */
export function dmAttachmentCardState(state: DmAttachmentState, retryable: boolean): AttachmentCardState {
  switch (state) {
    case "available":
      return "available";
    case "downloading":
    // On its way: the app fetches it as soon as a device can serve it.
    case "waiting":
      return "transferring";
    case "not_downloaded":
      return "downloadable";
    case "failed":
      return retryable ? "downloadable" : "unavailable";
  }
}

/** Download failures that end with the DM's own state; every other one may clear on a later try. */
const FETCH_ENDED = new Set([
  "dm_attachment_invalid_input",
  "dm_attachment_not_found",
  "dm_attachment_contact_unavailable",
  "dm_attachment_sender_device_gone",
  "dm_attachment_corrupt",
]);

/** Whether a failed download is worth offering again ("The sender's device is offline; try again later"). */
export function dmFetchRetryable(code: string): boolean {
  return !FETCH_ENDED.has(code);
}

/**
 * Send failures a retry cannot clear: the picked files are gone from the backend (expired or
 * dropped), the caption is over its limit, the friend is no contact any more, or the selection
 * cannot be used. The row then offers Discard only.
 */
const SEND_ENDED = new Set([
  "space_attachment_selection_invalid",
  "space_attachment_selection_expired",
  "space_attachment_selection_in_use",
  "dm_attachment_invalid_input",
  "dm_attachment_text_too_long",
  "dm_attachment_contact_unavailable",
]);

export function dmSendRetryable(code: string | null): boolean {
  return code === null || !SEND_ENDED.has(code);
}

/** The files a pending send is still holding, as the timeline's pending row lists them. */
export interface PendingDmFile {
  fileName: string;
  sizeBytes: number;
}

/**
 * The picked files a send takes over: the backend's selection it consumes, and the names and sizes
 * its pending row shows meanwhile.
 */
export interface DmSendFiles {
  selection: DmAttachmentSelectionRef;
  files: readonly PendingDmFile[];
}

/**
 * A pending send's files as the message snapshot the timeline draws carries them. They have no
 * content id of their own yet: the pending row names them by the send's local id and their place.
 */
export function pendingDmAttachments(localId: string, files: readonly PendingDmFile[]): DmAttachmentSnapshot[] {
  return files.map((file, index) => ({
    contentId: `${localId}:${index}`,
    fileName: file.fileName,
    mediaType: "application/octet-stream",
    plaintextBytes: file.sizeBytes,
    // The sender's own copy is the one being staged.
    state: "available",
    failure: null,
    fetchCancelId: null,
  }));
}
