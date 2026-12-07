import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";

import { assertSpaceAttachmentSelectionToken } from "./backend";
import { assertSafeCount, assertScopedId, exactKeys, record, U32_MAX } from "./scopedValidation";

export type AttachmentThumbnailTarget =
  | { kind: "spaceChannel"; spaceId: string; channelId: string }
  | { kind: "directMessage"; peerAccountId: string };

export type StoredAttachmentThumbnailTarget =
  | { kind: "spaceChannel"; spaceId: string; channelId: string; createOperationId: string; originOperationId: string }
  | { kind: "directMessage"; peerAccountId: string; deliveryId: string; contentId: string };

/**
 * Validated native PNG bytes. The bridge allocates no URL: the image loader wraps the bytes in a
 * Blob URL owned by the consumer that is still showing them (native img-src allows no data: URL).
 */
export interface AttachmentThumbnailBytes {
  bytes: ArrayBuffer;
  width: number;
  height: number;
}

const MAX_PNG_BYTES = 320 * 1_024;
const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/** Native selection bytes remain native; only a bounded, metadata-free PNG reaches the tray. */
export async function attachmentSelectionThumbnail(
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  attachmentIndex: number,
): Promise<AttachmentThumbnailBytes | null> {
  validateAttachmentThumbnailTarget(target);
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  assertSafeCount(selection.generation, "generation", U32_MAX);
  assertSafeCount(attachmentIndex, "attachmentIndex", U32_MAX);
  const value = await invoke<ArrayBuffer>("attachment_selection_thumbnail", {
    target, selectionToken: selection.selectionToken, generation: selection.generation, attachmentIndex,
  });
  return parseThumbnail(value);
}

/**
 * A selected video's raw bytes (an `ArrayBuffer`, no JSON), for the sender to draw its poster
 * from (`hub_core::video_poster`). Empty when the file is no video, is larger than the host
 * hands out, or changed since it was picked.
 */
export async function attachmentSelectionVideoSource(
  target: AttachmentThumbnailTarget,
  selection: { selectionToken: string; generation: number },
  attachmentIndex: number,
): Promise<ArrayBuffer> {
  validateAttachmentThumbnailTarget(target);
  assertSpaceAttachmentSelectionToken(selection.selectionToken);
  assertSafeCount(selection.generation, "generation", U32_MAX);
  assertSafeCount(attachmentIndex, "attachmentIndex", U32_MAX);
  const value = await invoke<ArrayBuffer>("attachment_selection_video_source", {
    target, selectionToken: selection.selectionToken, generation: selection.generation, attachmentIndex,
  });
  if (!(value instanceof ArrayBuffer)) throw new BridgeValidationError("Attachment video source is invalid");
  return value;
}

export function validateAttachmentThumbnailTarget(target: AttachmentThumbnailTarget): void {
  if (target.kind === "spaceChannel") {
    exactKeys(record(target, "Attachment thumbnail target"), ["kind", "spaceId", "channelId"], "Attachment thumbnail target");
    assertScopedId(target.spaceId, "spaceId");
    assertScopedId(target.channelId, "channelId");
  } else if (target.kind === "directMessage") {
    exactKeys(record(target, "Attachment thumbnail target"), ["kind", "peerAccountId"], "Attachment thumbnail target");
    assertScopedId(target.peerAccountId, "peerAccountId");
  } else {
    throw new BridgeValidationError("Attachment thumbnail target is invalid");
  }
}

/** Same authorization as manual previews, with native dimension/allocation limits before decode. */
export async function storedAttachmentThumbnail(target: StoredAttachmentThumbnailTarget): Promise<AttachmentThumbnailBytes | null> {
  validateStoredAttachmentThumbnailTarget(target);
  return parseThumbnail(await invoke<ArrayBuffer>("attachment_stored_thumbnail", { target }));
}

export function validateStoredAttachmentThumbnailTarget(target: StoredAttachmentThumbnailTarget): void {
  if (target.kind === "spaceChannel") {
    exactKeys(record(target, "Stored thumbnail target"),
      ["kind", "spaceId", "channelId", "createOperationId", "originOperationId"], "Stored thumbnail target");
    for (const key of ["spaceId", "channelId", "createOperationId", "originOperationId"] as const) {
      assertScopedId(target[key], key);
    }
  } else if (target.kind === "directMessage") {
    exactKeys(record(target, "Stored thumbnail target"), ["kind", "peerAccountId", "deliveryId", "contentId"], "Stored thumbnail target");
    assertScopedId(target.peerAccountId, "peerAccountId");
    assertScopedId(target.contentId, "contentId");
    if (typeof target.deliveryId !== "string" || !/^[0-9a-f]{32}$/u.test(target.deliveryId)) throw new BridgeValidationError("deliveryId is invalid");
  } else {
    throw new BridgeValidationError("Stored thumbnail target is invalid");
  }
}

/**
 * The native side answers raw PNG bytes (an `ArrayBuffer`, no JSON or base64); empty means no
 * thumbnail. The size comes from the PNG's IHDR chunk: width and height big-endian at 16 and 20.
 */
function parseThumbnail(value: unknown): AttachmentThumbnailBytes | null {
  if (!(value instanceof ArrayBuffer)) throw new BridgeValidationError("Attachment thumbnail is invalid");
  if (value.byteLength === 0) return null;
  const bytes = new Uint8Array(value);
  if (bytes.length > MAX_PNG_BYTES || bytes.length < 24 || !PNG_SIGNATURE.every((byte, index) => bytes[index] === byte) ||
    String.fromCharCode(...bytes.subarray(12, 16)) !== "IHDR") {
    throw new BridgeValidationError("Attachment thumbnail is invalid");
  }
  const view = new DataView(value);
  const width = view.getUint32(16);
  const height = view.getUint32(20);
  if (width === 0 || height === 0 || width > 256 || height > 256) {
    throw new BridgeValidationError("Attachment thumbnail is invalid");
  }
  return { bytes: value, width, height };
}
