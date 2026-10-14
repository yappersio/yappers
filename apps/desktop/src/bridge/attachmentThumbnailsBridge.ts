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
  const value = await invoke<unknown>("attachment_selection_thumbnail", {
    target, selectionToken: selection.selectionToken, generation: selection.generation, attachmentIndex,
  });
  return parseThumbnail(value);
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
  return parseThumbnail(await invoke<unknown>("attachment_stored_thumbnail", { target }));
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

function parseThumbnail(value: unknown): AttachmentThumbnailBytes | null {
  if (value === null) return null;
  const response = record(value, "Attachment thumbnail");
  exactKeys(response, ["bytesBase64", "mimeType", "width", "height"], "Attachment thumbnail");
  assertSafeCount(response.width, "width", 256);
  assertSafeCount(response.height, "height", 256);
  if (response.width === 0 || response.height === 0 || response.mimeType !== "image/png" ||
    typeof response.bytesBase64 !== "string" || response.bytesBase64.length > Math.ceil(MAX_PNG_BYTES / 3) * 4 ||
    !/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/u.test(response.bytesBase64)) {
    throw new BridgeValidationError("Attachment thumbnail is invalid");
  }
  const decoded = atob(response.bytesBase64);
  if (decoded.length > MAX_PNG_BYTES || !decoded.startsWith("\x89PNG\r\n\x1a\n")) {
    throw new BridgeValidationError("Attachment thumbnail is invalid");
  }
  const bytes = new Uint8Array(decoded.length);
  for (let index = 0; index < decoded.length; index += 1) bytes[index] = decoded.charCodeAt(index);
  return { bytes: bytes.buffer, width: response.width, height: response.height };
}
