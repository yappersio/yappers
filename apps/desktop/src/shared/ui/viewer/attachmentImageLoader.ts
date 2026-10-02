import {
  attachmentSelectionImagePreview, storedAttachmentImagePreview,
} from "../../../bridge/attachmentImagePreviewsBridge";
import {
  attachmentSelectionThumbnail, storedAttachmentThumbnail,
  type AttachmentThumbnailBytes, type AttachmentThumbnailTarget,
  type StoredAttachmentThumbnailTarget,
} from "../../../bridge/attachmentThumbnailsBridge";
import { extendedImage, prepareImageUrl, releaseImageUrl } from "./imagePreview";

export async function loadStoredAttachmentImage(
  source: { fileName: string; mediaType: string },
  target: StoredAttachmentThumbnailTarget,
  live: () => boolean,
  still: boolean,
  maxAxis = still ? 256 : 1024,
): Promise<string | null> {
  if (!live()) return null;
  if (!extendedImage(source)) return thumbnailUrl(await storedAttachmentThumbnail(target), live);
  return imageUrl(await storedAttachmentImagePreview(target), { still, maxAxis, live });
}

export async function loadSelectionAttachmentImage(
  source: { fileName: string; mediaType: string },
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  index: number,
  live: () => boolean,
): Promise<string | null> {
  if (!live()) return null;
  if (!extendedImage(source)) {
    return thumbnailUrl(await attachmentSelectionThumbnail(target, selection, index), live);
  }
  const image = await attachmentSelectionImagePreview(target, selection, index);
  return imageUrl(image, { still: true, maxAxis: 256, live });
}

/** The native thumbnail is already a bounded static PNG: wrap its bytes, never re-encode them. */
function thumbnailUrl(
  thumbnail: AttachmentThumbnailBytes | null,
  live: () => boolean,
): Promise<string | null> {
  const image = thumbnail === null ? null : { bytes: thumbnail.bytes, mimeType: "image/png" };
  return imageUrl(image, { still: false, maxAxis: 256, live });
}

/** A URL made for a consumer that retired meanwhile is revoked here, not handed back. */
async function imageUrl(
  image: { bytes: ArrayBuffer; mimeType: string } | null,
  options: { still: boolean; maxAxis: number; live(): boolean },
): Promise<string | null> {
  if (!options.live() || image === null) return null;
  const url = await prepareImageUrl(image.bytes, image.mimeType, options);
  if (!options.live()) { releaseImageUrl(url); return null; }
  return url;
}
