import { BridgeValidationError } from "./commandErrors";
// Scoped-protocol bridge: message attachments (ADR 0055 plan slice S7b2a).
// Mirrors the four `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_attachment_commands.rs` whose own state methods
// live in `src-tauri/src/state/scoped_attachments.rs` (S7b1c, and plan slice
// T4 for the last): `scoped_send_attachments`, `scoped_fetch_attachment`,
// `scoped_export_attachment`, `scoped_preview_attachment`. Attachment
// *selection* itself is not part of this file: it reuses the desktop's
// existing, protocol-agnostic
// `pickSpaceAttachments`/`discardSpaceAttachmentSelection`/
// `removeSpaceAttachmentSelectionFile` wrappers already exported from
// `./backend` (`state/attachment_selections.rs`'s own registry binds a
// selection to a Space/channel id pair -- see `state/scoped_attachments.rs`'s
// own module doc, "The selection registry is reused, not reinvented"). Build
// a `ScopedAttachmentSelectionRef` from whatever `SpaceAttachmentSelection`
// that `pickSpaceAttachments` call returned (its own
// `selectionToken`/`generation` fields) and pass it to
// `scopedSendAttachments` below.
//
// Every JSON response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc. The preview is
// the exception to "JSON": its response is the attachment's raw bytes.

import { invoke } from "@tauri-apps/api/core";
import { validateAttachmentFetchPurpose, validateExpectedAttachmentMetadata } from "./attachmentSafetyBridge";
import type { AttachmentFetchPurpose, ExpectedAttachmentMetadata } from "../shared/files/attachmentSafety";

import {
  assertBoolean,
  assertNonEmptyString,
  assertOptionalScopedId,
  assertSafeCount,
  assertScopedId,
  assertScopedMentions,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

/**
 * Mirrors `ScopedAttachmentSelectionRef` (Deserialize, camelCase,
 * `deny_unknown_fields`) in `src-tauri/src/state/scoped_attachments.rs`
 * exactly: `selectionToken`/`generation`, and nothing else. Build one from a
 * `SpaceAttachmentSelection` (`pickSpaceAttachments`'s own return value) by
 * picking exactly these two fields back out.
 */
export interface ScopedAttachmentSelectionRef {
  selectionToken: string;
  generation: number;
  /** The sender agreed to send files whose metadata cannot be removed. */
  allowUnstripped?: true;
}

/** Distinct from `ScopedMessageSentResponse` even though the shape is identical -- the Rust response type is its own from-scratch struct, not a reuse of that sibling type, so this mirrors that choice rather than importing across bridge modules. */
/** A poster the sender drew for one selected video: its file's index in the selection, and its JPEG in base64. */
export interface OutgoingVideoPoster {
  fileIndex: number;
  jpeg: string;
}

export interface ScopedSendAttachmentsResponse {
  messageId: string;
  operationId: string;
}

/**
 * `fetched` is `true` both when this call actually downloaded the
 * attachment's ciphertext and when this device already held it locally --
 * the same "already have it" fold `scopedFetchSpaceAvatar` already applies.
 * The remaining fields are `null` exactly when this call folded an
 * "already available" refusal into success rather than completing a fresh
 * fetch: there is then no freshly-resolved ciphertext identity or provider
 * to report.
 */
export interface ScopedFetchAttachmentResponse {
  fetched: boolean;
  /** No holder could serve the file: it waits for one, and the backend fetches it on its own. */
  waiting: boolean;
  contentId: string | null;
  ciphertextBlobHash: string | null;
  ciphertextBytes: number | null;
  providerAccountId: string | null;
}

export interface ScopedExportAttachmentResponse {
  destination: string;
  fileBytes: number;
}

const CANONICAL_BASE64URL_PATTERN = /^[A-Za-z0-9_-]+$/u;

/**
 * Copied from `backend.ts`'s own `parseCanonicalBase64UrlBytes`/
 * `assertSpaceAttachmentSelectionToken` (both private to that module, so
 * not importable) rather than duplicated in full: a selection token is
 * always 32 canonical, non-all-zero base64url bytes, the shape
 * `AttachmentSelectionRegistry` (`state/attachment_selections.rs`) itself
 * generates for both the legacy and the scoped path alike. Trimmed to just
 * the shape check this file needs -- it never has to recover the raw bytes
 * the way `backend.ts`'s own copy does for other callers.
 */
function assertScopedAttachmentSelectionToken(value: unknown, field: string): asserts value is string {
  const expectedEncodedLength = Math.ceil((32 * 8) / 6);
  if (
    typeof value !== "string" ||
    value.length !== expectedEncodedLength ||
    !CANONICAL_BASE64URL_PATTERN.test(value)
  ) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const padding = "=".repeat((4 - (value.length % 4)) % 4);
  let binary: string;
  try {
    binary = atob(value.replace(/-/gu, "+").replace(/_/gu, "/") + padding);
  } catch {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const bytes = Uint8Array.from(binary, (character) => character.charCodeAt(0));
  if (bytes.length !== 32 || bytes.every((byte) => byte === 0)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
  const canonical = btoa(String.fromCharCode(...bytes))
    .replace(/\+/gu, "-")
    .replace(/\//gu, "_")
    .replace(/=+$/u, "");
  if (canonical !== value) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertScopedAttachmentSelectionRef(
  value: ScopedAttachmentSelectionRef,
): void {
  assertScopedAttachmentSelectionToken(value.selectionToken, "selectionToken");
  assertSafeCount(value.generation, "generation", U32_MAX);
}

function parseScopedSendAttachmentsResponse(value: unknown): ScopedSendAttachmentsResponse {
  const response = record(value, "Scoped send attachments response");
  exactKeys(response, ["messageId", "operationId"], "Scoped send attachments response");
  assertScopedId(response.messageId, "messageId");
  assertScopedId(response.operationId, "operationId");
  return { messageId: response.messageId, operationId: response.operationId };
}

function parseScopedFetchAttachmentResponse(value: unknown): ScopedFetchAttachmentResponse {
  const response = record(value, "Scoped fetch attachment response");
  exactKeys(
    response,
    ["fetched", "waiting", "contentId", "ciphertextBlobHash", "ciphertextBytes", "providerAccountId"],
    "Scoped fetch attachment response",
  );
  assertBoolean(response.fetched, "Scoped fetch attachment response fetched");
  assertBoolean(response.waiting, "Scoped fetch attachment response waiting");
  assertOptionalScopedId(response.contentId, "contentId");
  assertOptionalScopedId(response.ciphertextBlobHash, "ciphertextBlobHash");
  if (response.ciphertextBytes !== null) {
    assertSafeCount(response.ciphertextBytes, "ciphertextBytes");
  }
  assertOptionalScopedId(response.providerAccountId, "providerAccountId");
  return {
    fetched: response.fetched,
    waiting: response.waiting,
    contentId: response.contentId,
    ciphertextBlobHash: response.ciphertextBlobHash,
    ciphertextBytes: response.ciphertextBytes as number | null,
    providerAccountId: response.providerAccountId,
  };
}

function parseScopedExportAttachmentResponse(value: unknown): ScopedExportAttachmentResponse {
  const response = record(value, "Scoped export attachment response");
  exactKeys(response, ["destination", "fileBytes"], "Scoped export attachment response");
  assertNonEmptyString(response.destination, "Scoped export attachment response destination");
  assertSafeCount(response.fileBytes, "Scoped export attachment response fileBytes");
  return { destination: response.destination, fileBytes: response.fileBytes };
}

/**
 * The one shape a raw `tauri::ipc::Response` reaches the webview in. A JSON
 * array of numbers, a typed-array view or a string means the command did not
 * answer with bytes.
 */
function parseScopedPreviewAttachmentResponse(value: unknown): ArrayBuffer {
  if (!(value instanceof ArrayBuffer)) {
    throw new BridgeValidationError("Scoped preview attachment response is invalid");
  }
  return value;
}

/**
 * Sends the selected files with `text`; `replyTo`, a message's
 * `createOperationId` in the same channel, makes the message a reply (test
 * round 1, T20), refused as `scopedSendMessage` refuses one. `mentions`, the
 * accounts the mention picker picked, are each told of the message, as
 * `scopedSendMessage` tells them (FE-03).
 */
export async function scopedSendAttachments(
  spaceId: string,
  channelId: string,
  text: string | null,
  attachmentSelection: ScopedAttachmentSelectionRef,
  replyTo: string | null = null,
  mentions: readonly string[] = [],
  references: readonly import("../state/sendIntents").SpaceReference[] = [],
  thread: string | null = null,
  forwarded = false,
  videoPosters: readonly OutgoingVideoPoster[] = [],
): Promise<ScopedSendAttachmentsResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedAttachmentSelectionRef(attachmentSelection);
  assertOptionalScopedId(replyTo, "replyTo");
  assertOptionalScopedId(thread, "thread");
  assertScopedMentions(mentions);
  return invoke<unknown>("scoped_send_attachments", {
    spaceId,
    channelId,
    text,
    replyTo,
    ...(thread === null ? {} : { thread }),
    attachmentSelection: {
      selectionToken: attachmentSelection.selectionToken,
      generation: attachmentSelection.generation,
      ...(attachmentSelection.allowUnstripped === true ? { allowUnstripped: true } : {}),
    },
    ...(mentions.length === 0 ? {} : { mentions: [...mentions] }),
    ...(references.length === 0 ? {} : { references: [...references] }),
    // Forwarding: the caption and files go labelled forwarded from another chat.
    ...(forwarded ? { forwarded: true } : {}),
    ...(videoPosters.length === 0 ? {} : { videoPosters: videoPosters.map(({ fileIndex, jpeg }) => ({ fileIndex, jpeg })) }),
  }).then(parseScopedSendAttachmentsResponse);
}

export async function scopedFetchAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
  purpose: AttachmentFetchPurpose,
  expected: ExpectedAttachmentMetadata,
): Promise<ScopedFetchAttachmentResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_fetch_attachment", {
    spaceId,
    channelId,
    createOperationId,
    originOperationId,
    purpose: validateAttachmentFetchPurpose(purpose),
    expectedMetadata: validateExpectedAttachmentMetadata(expected),
  }).then(parseScopedFetchAttachmentResponse);
}

/** The code a `scopedFetchAttachment` that `scopedCancelAttachmentFetch` stopped rejects with. */
export const SCOPED_FETCH_CANCELLED_CODE = "attachment_fetch_cancelled";

/**
 * Stops the running fetch of a Space file, and its wait for a holder. Resolves whether a fetch was
 * stopped; the stopped `scopedFetchAttachment` rejects `SCOPED_FETCH_CANCELLED_CODE`.
 */
export async function scopedCancelAttachmentFetch(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<boolean> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_cancel_attachment_fetch", {
    spaceId,
    channelId,
    originOperationId,
  }).then((value) => {
    const response = record(value, "Scoped cancel attachment fetch response");
    exactKeys(response, ["cancelled"], "Scoped cancel attachment fetch response");
    assertBoolean(response.cancelled, "Scoped cancel attachment fetch response cancelled");
    return response.cancelled;
  });
}

/**
 * Ends the wait of a file waiting for a holder (`waiting`); its card reads
 * `not_downloaded` again. Resolves whether it was waiting.
 */
export async function scopedCancelAttachmentWait(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<boolean> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_cancel_attachment_wait", {
    spaceId,
    channelId,
    originOperationId,
  }).then((value) => {
    const response = record(value, "Scoped cancel attachment wait response");
    exactKeys(response, ["cancelled"], "Scoped cancel attachment wait response");
    assertBoolean(response.cancelled, "Scoped cancel attachment wait response cancelled");
    return response.cancelled;
  });
}

/**
 * Tries a file waiting for a holder (`waiting`) again now, as a download the person asked for
 * (#212): it resumes from the bytes already here and reads `wait.retrying` while it runs.
 * Resolves whether it was waiting.
 */
export async function scopedRetryAttachmentWait(
  spaceId: string,
  channelId: string,
  originOperationId: string,
): Promise<boolean> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_retry_attachment_wait", {
    spaceId,
    channelId,
    originOperationId,
  }).then((value) => {
    const response = record(value, "Scoped retry attachment wait response");
    exactKeys(response, ["retried"], "Scoped retry attachment wait response");
    assertBoolean(response.retried, "Scoped retry attachment wait response retried");
    return response.retried;
  });
}

/** `null` means the user cancelled the native folder picker -- mirroring legacy `exportSpaceAttachment`'s own `cancelled` flag, but as `Option<T>` on the Rust side here instead of a boolean field (see `scoped_export_attachment`'s own Tauri wrapper doc in `scoped_attachment_commands.rs`). */
export async function scopedExportAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
  expected: ExpectedAttachmentMetadata,
): Promise<ScopedExportAttachmentResponse | null> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_export_attachment", {
    spaceId,
    channelId,
    createOperationId,
    originOperationId,
    expectedMetadata: validateExpectedAttachmentMetadata(expected),
  }).then((value) => (value === null ? null : parseScopedExportAttachmentResponse(value)));
}

/**
 * A downloaded attachment's plaintext for the in-app viewer (plan slice T4):
 * the raw bytes as an `ArrayBuffer`, never JSON or base64, and no file is
 * written (`scoped_preview_attachment` answers with a `tauri::ipc::Response`).
 * Takes the same ids as `scopedExportAttachment`.
 *
 * Rejects with the backend's `{ code }` untouched, like every function here
 * (`commandErrorCode` reads it): `scoped_attachment_not_downloaded` when this
 * device has not fetched the attachment yet (`scopedFetchAttachment` first),
 * `scoped_attachment_preview_too_large` when its plaintext is over the
 * backend's 100 MiB cap (offer `scopedExportAttachment` instead), or one of
 * the codes every scoped command can return.
 */
export async function previewScopedAttachment(
  spaceId: string,
  channelId: string,
  createOperationId: string,
  originOperationId: string,
): Promise<ArrayBuffer> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(createOperationId, "createOperationId");
  assertScopedId(originOperationId, "originOperationId");
  return invoke<unknown>("scoped_preview_attachment", {
    spaceId,
    channelId,
    createOperationId,
    originOperationId,
  }).then(parseScopedPreviewAttachmentResponse);
}
