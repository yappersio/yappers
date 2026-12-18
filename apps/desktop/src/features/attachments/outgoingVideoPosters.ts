// The sender's posters (`hub_core::video_poster`): before a message with videos goes out, each
// selected video's first frame is drawn here from its local bytes (handed over by the host, read
// from the file that was picked) as a small JPEG, and sent beside the selection. A poster is best
// effort: a video that cannot be read or decoded, or takes too long, goes without one and the
// message is never held back for it.

import {
  attachmentSelectionVideoSource,
  type AttachmentThumbnailTarget,
} from "../../bridge/attachmentThumbnailsBridge";
import type { OutgoingVideoPoster } from "../../bridge/scopedAttachmentsBridge";
import { commandErrorCode } from "../../bridge/commandErrors";
import { detectFileKind } from "../../shared/files/fileKind";
import { drawSenderPosterFromSource, SENDER_POSTER_MAX_SOURCE_BYTES } from "../../shared/ui/viewer/videoPoster";

/** One queued source read plus poster decode, with the caller's selection lifetime. */
export type DrawOutgoingPoster = (
  read: () => Promise<ArrayBuffer>,
  fileName: string,
  mediaType: string,
  live: () => boolean,
) => Promise<Uint8Array | null>;

/** The most videos given a poster in one message: a poster takes an attachment of its own, of eight. */
const MAX_POSTERS = 4;
/** The host's codes for a picked selection that is gone: the remaining videos are cancelled. */
const SELECTION_GONE = new Set([
  "space_attachment_selection_invalid",
  "space_attachment_selection_expired",
  "space_attachment_selection_in_use",
]);

/** Standard base64 of `bytes`, as the host reads it. */
export function posterBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let start = 0; start < bytes.length; start += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(start, start + 0x8000));
  }
  return btoa(binary);
}

/** The posters of the selection's videos, in file order; never throws. */
export async function outgoingVideoPosters(
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  files: readonly { fileName: string }[],
  draw: DrawOutgoingPoster = drawSenderPosterFromSource,
  live: () => boolean = () => true,
): Promise<OutgoingVideoPoster[]> {
  const posters: OutgoingVideoPoster[] = [];
  for (let fileIndex = 0; fileIndex < files.length && posters.length < MAX_POSTERS; fileIndex += 1) {
    if (!live()) break;
    const { fileName } = files[fileIndex]!;
    if (detectFileKind(fileName, "").kind !== "video") continue;
    try {
      // The read and the decode queue together, so a concurrent send holds no source while it
      // waits behind another poster extraction.
      const jpeg = await draw(
        () => attachmentSelectionVideoSource(target, selection, fileIndex),
        fileName,
        "",
        live,
      );
      if (!live()) break;
      if (jpeg !== null) posters.push({ fileIndex, jpeg: posterBase64(jpeg) });
    } catch (error) {
      // A gone selection cancels the rest; any other video goes without a poster.
      if (SELECTION_GONE.has(commandErrorCode(error))) break;
    }
  }
  return posters;
}
