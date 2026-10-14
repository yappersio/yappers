import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";
import { assertSpaceAttachmentSelectionToken } from "./backend";
import { assertSafeCount, U32_MAX } from "./scopedValidation";
import {
  validateAttachmentThumbnailTarget, validateStoredAttachmentThumbnailTarget,
  type AttachmentThumbnailTarget, type StoredAttachmentThumbnailTarget,
} from "./attachmentThumbnailsBridge";

export const BOUNDED_IMAGE_MAX_BYTES = 8 * 1_048_576;
export type BoundedImageBytes = { bytes: ArrayBuffer; mimeType: "image/gif" | "image/webp" };

/** Native has validated every frame/chunk and the complete decoded budget. */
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
  if (bytes.length >= 20 && ascii(0, 4) === "RIFF" && ascii(8, 4) === "WEBP") {
    return { bytes: value, mimeType: "image/webp" };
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

export async function storedAttachmentImagePreview(
  target: StoredAttachmentThumbnailTarget,
): Promise<BoundedImageBytes | null> {
  validateStoredAttachmentThumbnailTarget(target);
  return parseBoundedImageBytes(await invoke<unknown>("attachment_stored_image_preview", { target }));
}
