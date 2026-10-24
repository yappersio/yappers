// Turns a downloaded attachment's plaintext into what the viewer shows. The
// owner supplies the bytes (`ViewerSource.load`); this module decides the
// view from the file's name and claimed type (`shared/files/fileKind.ts`),
// decodes text, cuts it at the preview limit and wraps media in an object
// URL that the caller revokes. Nothing here touches React or the DOM.

import {
  detectFileKind,
  previewBlobType,
  type CodeLanguage,
  type FileKindInfo,
} from "../../files/fileKind";
import { attachmentPreviewInfo, type AttachmentSafety } from "../../files/attachmentSafety";
import type { AttachmentActionTarget } from "./attachmentActions";
import { MANUAL_STATIC_IMAGE_MAX_AXIS, prepareImageUrl } from "./imagePreview";

/** Never request an attachment over this many bytes: the Save card shows instead (100 MiB). */
export const PREVIEW_MAX_BYTES = 100 * 1_048_576;
/** Text and code show at most this many bytes; the rest is cut with a note (1 MiB). */
export const TEXT_PREVIEW_MAX_BYTES = 1_048_576;
/** Code above this many bytes is shown without syntax colours (256 KiB). */
export const CODE_HIGHLIGHT_MAX_BYTES = 262_144;

/** The bytes to preview for one attachment, and the facts the view is chosen from. */
export interface ViewerSource {
  fileName: string;
  /** The media type the sender claimed. */
  mediaType: string;
  /** The plaintext size in bytes. */
  sizeBytes: number;
  senderName?: string;
  actionTarget?: AttachmentActionTarget;
  /** Authenticated, bounded local inspection. Received files always supply it. */
  inspectSafety?(): Promise<AttachmentSafety>;
  invalidateSafety?(): void;
  /** Reads the downloaded plaintext; rejects when it cannot (see `previewFailure`). */
  load(): Promise<ArrayBuffer>;
}

/** Why an attachment is not shown as a preview. */
export type PreviewFailure = "not_downloaded" | "too_large" | "unsupported" | "failed";

/** What the viewer shows, once the bytes are in. */
export type PreviewContent =
  | { kind: "text"; text: string; truncated: boolean }
  | { kind: "code"; text: string; truncated: boolean; language: CodeLanguage | null }
  /** `still`: a GIF too large to animate, handed over as its first frame. */
  | { kind: "image" | "audio" | "video"; url: string; gif?: boolean; still?: boolean }
  /** No preview for this file; its card offers Save. */
  | { kind: "other"; reason: "unsupported" | "too_large" | "mismatch" };

export type PreviewResult =
  | { ok: true; content: PreviewContent; safety?: AttachmentSafety }
  | { ok: false; failure: PreviewFailure; safety?: AttachmentSafety };

/**
 * Reads the failure out of a rejected `load()`. A command error carries a
 * `code`: the scoped preview command's are `scoped_attachment_not_downloaded`
 * and `scoped_attachment_preview_too_large` (a twin for another kind of
 * attachment names them the same way after its own prefix).
 */
export function previewFailure(error: unknown): PreviewFailure {
  const code =
    typeof error === "object" && error !== null && "code" in error
      ? String((error as { code: unknown }).code)
      : "";
  if (code.endsWith("_attachment_not_downloaded")) return "not_downloaded";
  if (code.endsWith("_attachment_preview_too_large")) return "too_large";
  if (code.endsWith("_attachment_preview_unsupported")) return "unsupported";
  return "failed";
}

/** The UTF-16 the bytes are written in, by their byte order mark; null for anything else (UTF-8). */
function utf16Label(bytes: Uint8Array): "utf-16le" | "utf-16be" | null {
  if (bytes.length < 2) return null;
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return "utf-16le";
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return "utf-16be";
  return null;
}

/** A file whose first bytes hold a NUL is binary, not text (UTF-16 with a byte order mark is not). */
function looksBinary(bytes: Uint8Array): boolean {
  if (utf16Label(bytes) !== null) return false;
  const head = Math.min(bytes.length, 8_192);
  for (let index = 0; index < head; index += 1) if (bytes[index] === 0) return true;
  return false;
}

/**
 * The first `TEXT_PREVIEW_MAX_BYTES` of `bytes` as text, with every line
 * break a `\n`; a character the cut split is dropped.
 */
export function decodeText(bytes: Uint8Array): { text: string; truncated: boolean } {
  const truncated = bytes.length > TEXT_PREVIEW_MAX_BYTES;
  const shown = truncated ? bytes.subarray(0, TEXT_PREVIEW_MAX_BYTES) : bytes;
  const decoded = new TextDecoder(utf16Label(bytes) ?? "utf-8").decode(shown);
  const text = decoded.replace(/\r\n?/gu, "\n");
  return { text: truncated ? text.replace(/\u{fffd}$/u, "") : text, truncated };
}

/**
 * Reads and interprets one attachment. Above `PREVIEW_MAX_BYTES` nothing is
 * requested at all. A media view holds an object URL: the caller revokes it
 * (`revokePreview`) when the view closes.
 */
export async function loadPreview(source: ViewerSource,
  options: { reducedMotion?: boolean | (() => boolean); live?(): boolean; onGif?(): void } = {}): Promise<PreviewResult> {
  const live = () => options.live?.() !== false && source.actionTarget?.isCurrent() !== false;
  if (!live()) return { ok: false, failure: "not_downloaded" };
  if (source.actionTarget?.isCurrent() === false) return { ok: false, failure: "not_downloaded" };
  if (source.sizeBytes > PREVIEW_MAX_BYTES) return { ok: true, content: { kind: "other", reason: "too_large" } };
  let safety: AttachmentSafety | undefined;
  if (source.inspectSafety !== undefined) {
    try { safety = await source.inspectSafety(); }
    catch (error) {
      if (!live()) return { ok: false, failure: "not_downloaded" };
      const failure = previewFailure(error);
      // An unavailable inspection is no verdict about the file's type; bytes stay unread.
      return { ok: false, failure: failure === "unsupported" ? "failed" : failure };
    }
    if (!live()) return { ok: false, failure: "not_downloaded" };
  }
  const inspected = safety === undefined ? {} : { safety };
  const info: FileKindInfo = safety === undefined ? detectFileKind(source.fileName, source.mediaType) : attachmentPreviewInfo(source.fileName, source.mediaType, safety);
  if (safety?.mismatch) return { ok: true, content: { kind: "other", reason: "mismatch" }, ...inspected };
  if (info.kind === "other") return { ok: true, content: { kind: "other", reason: "unsupported" }, ...inspected };
  if (safety?.detectedType === "gif") options.onGif?.();
  let buffer: ArrayBuffer;
  try {
    buffer = await source.load();
  } catch (error) {
    const failure = previewFailure(error);
    return failure === "unsupported" ? { ok: true, content: { kind: "other", reason: "unsupported" }, ...inspected } : { ok: false, failure, ...inspected };
  }
  if (!live()) return { ok: false, failure: "not_downloaded" };
  if (buffer.byteLength > PREVIEW_MAX_BYTES) return { ok: true, content: { kind: "other", reason: "too_large" }, ...inspected };
  switch (info.kind) {
    case "text":
    case "code": {
      const bytes = new Uint8Array(buffer);
      if (looksBinary(bytes)) return { ok: true, content: { kind: "other", reason: "unsupported" }, ...inspected };
      const { text, truncated } = decodeText(bytes);
      return {
        ok: true,
        ...inspected,
        content:
          info.kind === "text"
            ? { kind: "text", text, truncated }
            : { kind: "code", text, truncated, language: info.language },
      };
    }
    default: {
      // Native hands a received image over as a clean copy (PNG, JPEG, or a fresh GIF): type it by its bytes.
      const cleanType = info.kind === "image" ? cleanImageType(new Uint8Array(buffer)) : null;
      const type = cleanType ?? previewBlobType(source.fileName, source.mediaType, info.kind);
      const gif = info.kind === "image" && type === "image/gif";
      // A GIF past the frame budget comes back as its first frame, a PNG or JPEG.
      if (safety?.detectedType === "gif" && cleanType !== null && !gif) {
        if (!live()) return { ok: false, failure: "not_downloaded" };
        const url = URL.createObjectURL(new Blob([buffer], { type: cleanType }));
        return { ok: true, content: { kind: "image", url, still: true }, ...inspected };
      }
      if (gif) options.onGif?.();
      const reducedMotion = typeof options.reducedMotion === "function" ? options.reducedMotion() : options.reducedMotion;
      if (gif && reducedMotion) {
        const url = await prepareImageUrl(buffer, type, { still: true, maxAxis: MANUAL_STATIC_IMAGE_MAX_AXIS, live });
        if (url === null) return { ok: true, content: { kind: "other", reason: "unsupported" }, ...inspected };
        if (!live()) { URL.revokeObjectURL(url); return { ok: false, failure: "not_downloaded" }; }
        return { ok: true, content: { kind: "image", url, gif: true }, ...inspected };
      }
      if (!live()) return { ok: false, failure: "not_downloaded" };
      const url = URL.createObjectURL(new Blob([buffer], { type }));
      return { ok: true, content: { kind: info.kind, url, ...(gif ? { gif: true } : {}) }, ...inspected };
    }
  }
}

/** The type of a clean native image copy (PNG, JPEG or GIF) by its signature; null for anything else. */
export function cleanImageType(bytes: Uint8Array): "image/png" | "image/jpeg" | "image/gif" | null {
  if (bytes.length >= 6 && bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) return "image/gif";
  if (bytes.length >= 8 && bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) return "image/png";
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return "image/jpeg";
  return null;
}

/** Frees what a loaded preview holds (a media view's object URL). */
export function revokePreview(content: PreviewContent): void {
  if ("url" in content) URL.revokeObjectURL(content.url);
}
