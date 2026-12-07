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
import { detectFileKind } from "../../shared/files/fileKind";
import { drawSenderPoster } from "../../shared/ui/viewer/videoPoster";

/** The most videos given a poster in one message: a poster takes an attachment of its own, of eight. */
const MAX_POSTERS = 4;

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
  draw: typeof drawSenderPoster = drawSenderPoster,
): Promise<OutgoingVideoPoster[]> {
  const posters: OutgoingVideoPoster[] = [];
  for (let fileIndex = 0; fileIndex < files.length && posters.length < MAX_POSTERS; fileIndex += 1) {
    const { fileName } = files[fileIndex]!;
    if (detectFileKind(fileName, "").kind !== "video") continue;
    try {
      const bytes = await attachmentSelectionVideoSource(target, selection, fileIndex);
      const jpeg = bytes.byteLength === 0 ? null : await draw(bytes, fileName, "");
      if (jpeg !== null) posters.push({ fileIndex, jpeg: posterBase64(jpeg) });
    } catch {
      // This video goes without a poster.
    }
  }
  return posters;
}
