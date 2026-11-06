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

/** A text file up to this size gets the inline preview toggle; a larger one is a plain row. */
export const INLINE_TEXT_MAX_BYTES = 262_144;

type SourceFacts = Pick<ViewerSource, "fileName" | "mediaType" | "sizeBytes">;

function positiveSize(source: SourceFacts): boolean {
  return Number.isSafeInteger(source.sizeBytes) && source.sizeBytes > 0;
}

/** The media the message column itself loads and shows; null for the rest (and past the budget). */
export function inlineAttachmentKind(source: SourceFacts) {
  if (!positiveSize(source) || source.sizeBytes > INLINE_ATTACHMENT_MAX_BYTES) return null;
  const { kind } = detectFileKind(source.fileName, source.mediaType);
  if (kind === "image") {
    const type = source.mediaType.split(";")[0]?.trim().toLowerCase() ?? "";
    const supported = PREVIEW_IMAGE_TYPES.has(type) || PREVIEW_IMAGE_EXTENSIONS.has(fileExtension(source.fileName));
    return supported ? kind : null;
  }
  return kind === "audio" || kind === "video" ? kind : null;
}

/**
 * How the message column draws a file (test 0.0.1 #105): a picture it can preview is the
 * attachment itself, a video is a tile to play, audio a player pill, a small text file a row
 * with an inline preview, and anything else one compact row. Audio and video past the inline
 * budget keep their pill and tile; their Play opens the viewer instead.
 */
export type AttachmentPresentation = "image" | "video" | "audio" | "text" | "file";

export function attachmentPresentation(source: SourceFacts): AttachmentPresentation {
  if (inlineAttachmentKind(source) === "image") return "image";
  if (!positiveSize(source)) return "file";
  const { kind } = detectFileKind(source.fileName, source.mediaType);
  if (kind === "audio" || kind === "video") return kind;
  if ((kind === "text" || kind === "code") && source.sizeBytes <= INLINE_TEXT_MAX_BYTES) return "text";
  return "file";
}

export type InlineAttachmentResult = { kind: "image" | "audio" | "video"; url: string } | null;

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
