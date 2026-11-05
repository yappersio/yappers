import { detectFileKind, fileExtension, previewBlobType } from "../../files/fileKind";
import type { ViewerSource } from "./previewContent";
import { releaseImageUrl } from "./imagePreview";
import { attachmentMetadataSnapshot, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../../files/attachmentSafety";

/** A UI budget, independent of the manual viewer's larger plaintext limit. */
export const INLINE_ATTACHMENT_MAX_BYTES = 8 * 1_048_576;

/**
 * The image types the native side decodes (PNG and JPEG thumbnails, GIF and WebP previews), by the
 * names and media types senders give them: JPEG's `.jfif`, `.jpe` and `.pjpeg` too. The native
 * decoder reads the format from the bytes, so a name only decides whether a preview is tried.
 */
const PREVIEW_IMAGE_TYPES = new Set([
  "image/png", "image/apng", "image/x-png", "image/jpeg", "image/jpg", "image/pjpeg", "image/gif",
  "image/webp",
]);
const PREVIEW_IMAGE_EXTENSIONS = new Set(["png", "apng", "jpg", "jpeg", "jpe", "jfif", "pjpeg",
  "pjp", "gif", "webp"]);

export function inlineAttachmentKind(source: Pick<ViewerSource, "fileName" | "mediaType" | "sizeBytes">) {
  if (!Number.isSafeInteger(source.sizeBytes) || source.sizeBytes <= 0 || source.sizeBytes > INLINE_ATTACHMENT_MAX_BYTES) {
    return null;
  }
  const { kind } = detectFileKind(source.fileName, source.mediaType);
  if (kind === "image") {
    const type = source.mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
    const supported = PREVIEW_IMAGE_TYPES.has(type) || PREVIEW_IMAGE_EXTENSIONS.has(fileExtension(source.fileName));
    return supported ? kind : null;
  }
  return kind === "audio" ? kind : null;
}

export type InlineAttachmentResult = { kind: "image" | "audio"; url: string } | null;

/** Skips ineligible UI descriptors; native fetch enforces the fresh descriptor's automatic cap.
 * A hidden/departed view stops before consuming later bytes or URLs. */
export async function loadInlineAttachment(
  source: ViewerSource,
  download?: (purpose: AttachmentFetchPurpose, expected: ExpectedAttachmentMetadata) => Promise<boolean>,
  live: () => boolean = () => true,
  thumbnail?: () => Promise<string | null>,
): Promise<InlineAttachmentResult> {
  const kind = inlineAttachmentKind(source);
  if (kind === null || !live() || (kind === "image" && thumbnail === undefined)) return null;
  try {
    const expected = attachmentMetadataSnapshot(source);
    if (download !== undefined && !await download(kind === "image" ? "automatic" : "manual", expected)) return null;
    if (!live()) return null;
    // Native code bounds dimensions and decoded allocation before handing the browser a small PNG.
    if (kind === "image") {
      const url = await thumbnail!();
      if (!live()) { releaseImageUrl(url); return null; }
      return live() && url !== null ? { kind, url } : null;
    }
    const bytes = await source.load();
    if (!live() || bytes.byteLength === 0 || bytes.byteLength > INLINE_ATTACHMENT_MAX_BYTES) return null;
    const type = previewBlobType(source.fileName, source.mediaType, kind);
    return { kind, url: URL.createObjectURL(new Blob([bytes], { type })) };
  } catch {
    return null;
  }
}

export function releaseInlinePreview(preview: InlineAttachmentResult): void {
  if (preview?.url.startsWith("blob:")) URL.revokeObjectURL(preview.url);
}
