import {
  attachmentSelectionImagePreview, storedAttachmentImagePreview,
} from "../../../bridge/attachmentImagePreviewsBridge";
import {
  attachmentSelectionThumbnail, storedAttachmentThumbnail,
  type AttachmentThumbnailTarget, type StoredAttachmentThumbnailTarget,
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
  if (!extendedImage(source)) return (await storedAttachmentThumbnail(target))?.url ?? null;
  const image = await storedAttachmentImagePreview(target);
  if (!live() || image === null) return null;
  const url = await prepareImageUrl(image.bytes, image.mimeType, { still, maxAxis, live });
  if (!live()) { releaseImageUrl(url); return null; }
  return url;
}

export async function loadSelectionAttachmentImage(
  source: { fileName: string; mediaType: string },
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  index: number,
  live: () => boolean,
): Promise<string | null> {
  if (!live()) return null;
  if (!extendedImage(source)) return (await attachmentSelectionThumbnail(target, selection, index))?.url ?? null;
  const image = await attachmentSelectionImagePreview(target, selection, index);
  if (!live() || image === null) return null;
  const url = await prepareImageUrl(image.bytes, image.mimeType, { still: true, maxAxis: 256, live });
  if (!live()) { releaseImageUrl(url); return null; }
  return url;
}
