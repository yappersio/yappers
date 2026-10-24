import { BridgeValidationError } from "./commandErrors";
import { invoke } from "@tauri-apps/api/core";

import { DETECTED_ATTACHMENT_TYPES, attachmentMetadataKey, attachmentMetadataSnapshot, type AttachmentSafety, type AttachmentFetchPurpose, type ExpectedAttachmentMetadata } from "../shared/files/attachmentSafety";
import type { StoredAttachmentThumbnailTarget } from "./attachmentThumbnailsBridge";
import { assertNonEmptyString, assertSafeCount, assertScopedId, exactKeys, record } from "./scopedValidation";

export function validateAttachmentFetchPurpose(purpose: AttachmentFetchPurpose): AttachmentFetchPurpose {
  if (purpose !== "automatic" && purpose !== "manual") throw new BridgeValidationError("Attachment fetch purpose is invalid");
  return purpose;
}

export function validateExpectedAttachmentMetadata(expected: ExpectedAttachmentMetadata): ExpectedAttachmentMetadata {
  const value = record(expected, "Expected attachment metadata");
  exactKeys(value, ["fileName", "mediaType", "plaintextBytes"], "Expected attachment metadata");
  assertNonEmptyString(expected.fileName, "Expected fileName");
  assertNonEmptyString(expected.mediaType, "Expected mediaType");
  assertSafeCount(expected.plaintextBytes, "Expected plaintextBytes");
  return attachmentMetadataSnapshot(expected);
}

export function validateAttachmentSafetyTarget(target: StoredAttachmentThumbnailTarget): void {
  const value = record(target, "Attachment safety target");
  if (target.kind === "spaceChannel") {
    exactKeys(value, ["kind", "spaceId", "channelId", "createOperationId", "originOperationId"], "Attachment safety target");
    for (const key of ["spaceId", "channelId", "createOperationId", "originOperationId"] as const) assertScopedId(target[key], key);
  } else if (target.kind === "directMessage") {
    exactKeys(value, ["kind", "peerAccountId", "deliveryId", "contentId"], "Attachment safety target");
    assertScopedId(target.peerAccountId, "peerAccountId");
    assertScopedId(target.contentId, "contentId");
    if (!/^[0-9a-f]{32}$/u.test(target.deliveryId)) throw new BridgeValidationError("deliveryId is invalid");
  } else throw new BridgeValidationError("Attachment safety target is invalid");
}

export async function inspectAttachmentContent(target: StoredAttachmentThumbnailTarget): Promise<AttachmentSafety> {
  validateAttachmentSafetyTarget(target);
  const value = record(await invoke<unknown>("attachment_content_safety", { target }), "Attachment safety");
  exactKeys(value, ["detectedType", "dangerous", "mismatch", "previewAllowed", "archiveRisky"], "Attachment safety");
  if (!DETECTED_ATTACHMENT_TYPES.includes(value.detectedType as AttachmentSafety["detectedType"]) ||
    typeof value.dangerous !== "boolean" || typeof value.mismatch !== "boolean" || typeof value.previewAllowed !== "boolean" ||
    typeof value.archiveRisky !== "boolean") {
    throw new BridgeValidationError("Attachment safety response is invalid");
  }
  return value as unknown as AttachmentSafety;
}

const inspections = new Map<string, Promise<AttachmentSafety>>();
let inspectionAccount: string | null = null;
export function attachmentSafetyKey(accountId: string, target: StoredAttachmentThumbnailTarget, expected?: ExpectedAttachmentMetadata): string {
  const identity = [accountId, target.kind, ...(target.kind === "directMessage" ? [target.peerAccountId, target.deliveryId, target.contentId] : [target.spaceId, target.channelId, target.createOperationId, target.originOperationId])].join(":");
  return expected === undefined ? identity : `${identity}:${attachmentMetadataKey(expected)}`;
}

/** Share only the same attachment IDs and mutable descriptor version, across its mounted owners. */
export function cachedAttachmentSafety(accountId: string, target: StoredAttachmentThumbnailTarget, expected: ExpectedAttachmentMetadata): Promise<AttachmentSafety> {
  assertScopedId(accountId, "accountId");
  validateAttachmentSafetyTarget(target);
  if (inspectionAccount !== accountId) { inspections.clear(); inspectionAccount = accountId; }
  const key = attachmentSafetyKey(accountId, target, validateExpectedAttachmentMetadata(expected));
  const held = inspections.get(key);
  if (held !== undefined) return held;
  while (inspections.size >= 128) inspections.delete(inspections.keys().next().value!);
  const pending = inspectAttachmentContent(target).catch((error: unknown) => { if (inspections.get(key) === pending) inspections.delete(key); throw error; });
  inspections.set(key, pending);
  return pending;
}

/** Availability loss/GC drops the proof; a later download must authenticate again. */
export function invalidateAttachmentSafety(accountId: string, target: StoredAttachmentThumbnailTarget): void {
  const identity = attachmentSafetyKey(accountId, target);
  for (const key of inspections.keys()) if (key === identity || key.startsWith(`${identity}:`)) inspections.delete(key);
}

/** Native requires a path recorded by a protected export in the current account. Never executes a file. */
export async function revealSavedAttachment(destination: string): Promise<void> {
  assertNonEmptyString(destination, "destination");
  if (/[\u0000-\u001f]/u.test(destination) || !/^(?:[a-z]:[\\/]|\\\\[^\\]+\\[^\\]+|\/)/iu.test(destination)) throw new BridgeValidationError("Saved destination is invalid");
  await invoke("attachment_reveal_saved", { destination });
}
