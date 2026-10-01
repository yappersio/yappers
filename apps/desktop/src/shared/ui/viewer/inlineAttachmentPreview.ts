import { detectFileKind, fileExtension, previewBlobType } from "../../files/fileKind";
import type { ViewerSource } from "./previewContent";
import { releaseImageUrl } from "./imagePreview";

/** A UI budget, independent of the manual viewer's larger plaintext limit. */
export const INLINE_ATTACHMENT_MAX_BYTES = 8 * 1_048_576;

export function inlineAttachmentKind(source: Pick<ViewerSource, "fileName" | "mediaType" | "sizeBytes">) {
  if (!Number.isSafeInteger(source.sizeBytes) || source.sizeBytes <= 0 || source.sizeBytes > INLINE_ATTACHMENT_MAX_BYTES) {
    return null;
  }
  const { kind } = detectFileKind(source.fileName, source.mediaType);
  if (kind === "image") {
    const supported = ["image/png", "image/jpeg", "image/gif", "image/webp"].includes(source.mediaType.toLowerCase()) ||
      ["png", "jpg", "jpeg", "gif", "webp"].includes(fileExtension(source.fileName).toLowerCase());
    return supported ? kind : null;
  }
  return kind === "audio" ? kind : null;
}

export type InlineAttachmentResult = { kind: "image" | "audio"; url: string } | null;

/** No network or plaintext read above the budget; a hidden/departed view stops between awaits. */
export async function loadInlineAttachment(
  source: ViewerSource,
  download?: () => Promise<boolean>,
  live: () => boolean = () => true,
  thumbnail?: () => Promise<string | null>,
): Promise<InlineAttachmentResult> {
  const kind = inlineAttachmentKind(source);
  if (kind === null || !live() || (kind === "image" && thumbnail === undefined)) return null;
  try {
    if (download !== undefined && !await download()) return null;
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
