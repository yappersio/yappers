import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { assertSpaceAttachmentSelectionToken } from "./backend";
import { assertSafeCount, U32_MAX } from "./scopedValidation";
import {
  validateAttachmentThumbnailTarget, validateStoredAttachmentThumbnailTarget,
  type AttachmentThumbnailTarget, type StoredAttachmentThumbnailTarget,
} from "./attachmentThumbnailsBridge";

/** The sanitized-output budget, native `CLEAN_GIF_OUTPUT_MAX_BYTES`: a fresh GIF re-encodes delta frames
 * whole, so it may exceed the 8 MiB source budget; native makes a still past this. */
export const BOUNDED_IMAGE_MAX_BYTES = 24 * 1_048_576;
export type BoundedImageBytes = { bytes: ArrayBuffer; mimeType: "image/gif" | "image/png" | "image/jpeg" };

/** Native has decoded and re-encoded the image within its limits: a fresh GIF, or
 * the clean PNG/JPEG copy of a WebP or of a GIF too large to animate. */
export function parseBoundedImageBytes(value: unknown): BoundedImageBytes | null {
  if (value === null) return null;
  if (!(value instanceof ArrayBuffer) || value.byteLength === 0 ||
    value.byteLength > BOUNDED_IMAGE_MAX_BYTES) {
    throw new BridgeValidationError("Bounded image response is invalid");
  }
  const bytes = new Uint8Array(value);
  const ascii = (start: number, length: number) =>
    String.fromCharCode(...bytes.subarray(start, start + length));
  if (bytes.length >= 13 && ["GIF87a", "GIF89a"].includes(ascii(0, 6))) {
    return { bytes: value, mimeType: "image/gif" };
  }
  if (bytes.length >= 8 && bytes[0] === 0x89 && ascii(1, 3) === "PNG") return { bytes: value, mimeType: "image/png" };
  if (bytes.length >= 3 && bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) {
    return { bytes: value, mimeType: "image/jpeg" };
  }
  throw new BridgeValidationError("Bounded image signature is invalid");
}

export async function attachmentSelectionImagePreview(
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  attachmentIndex: number,
): Promise<BoundedImageBytes | null> {
  validateAttachmentThumbnailTarget(target);
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  assertSafeCount(selection.generation, "generation", U32_MAX);
  assertSafeCount(attachmentIndex, "attachmentIndex", U32_MAX);
  return parseBoundedImageBytes(await invoke<unknown>("attachment_selection_image_preview", {
    target, selectionToken: selection.selectionToken, generation: selection.generation, attachmentIndex,
  }));
}

/** File safety: the indexes of a selection's first `fileCount` files that are photos whose
 * metadata (their location among it) cannot be removed before they are sent. */
export async function attachmentSelectionUnstrippablePhotos(
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  fileCount: number,
): Promise<number[]> {
  validateAttachmentThumbnailTarget(target);
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  assertSafeCount(selection.generation, "generation", U32_MAX);
  assertSafeCount(fileCount, "fileCount", U32_MAX);
  const value = await invoke<unknown>("attachment_selection_unstrippable_photos", {
    target, selectionToken: selection.selectionToken, generation: selection.generation, fileCount,
  });
  if (!Array.isArray(value) || value.some((index) => !Number.isSafeInteger(index) || index < 0 || index >= fileCount)) {
    throw new BridgeValidationError("Unstrippable photos response is invalid");
  }
  return value as number[];
}

export async function storedAttachmentImagePreview(
  target: StoredAttachmentThumbnailTarget,
): Promise<BoundedImageBytes | null> {
  validateStoredAttachmentThumbnailTarget(target);
  return parseBoundedImageBytes(await invoke<unknown>("attachment_stored_image_preview", { target }));
}
