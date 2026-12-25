import { BridgeValidationError } from "./commandErrors";
// DM files (test round 1, T29h) and shared content (T23). Mirrors the Tauri
// commands registered from `src-tauri/src/dm_attachment_commands.rs`, whose
// state methods live in `src-tauri/src/state/dm_attachments.rs`:
//
// - the DM picker, `pick_dm_attachments`/`discard_dm_attachment_selection`/
//   `remove_dm_attachment_selection_file`: the Space picker's twins, bound to
//   one conversation, with the same `SpaceAttachmentSelection` shape and the
//   same `space_attachment_selection_*` error codes;
// - `dm_send_attachments`, `dm_fetch_attachment`, `dm_export_attachment` and
//   `dm_preview_attachment`: the twins of `scopedAttachmentsBridge.ts`'s four,
//   naming a file by its DM's `deliveryId` and its own `contentId` (a
//   conversation message's `attachments[].contentId`);
// - `dm_cancel_attachment_fetch`, which has no Space twin: it stops a running
//   fetch of one file; `dm_cancel_attachment_wait` ends the wait of one no
//   device could serve;
// - `set_dm_photo_downloads`: what the reader's photo choice and the transport
//   allow, which the app asks before it fetches a waiting photo by itself;
// - `dm_shared_content` and `scoped_shared_content`: a DM conversation's or a
//   Space channel's media, files or links, newest first, a page at a time.
//
// A DM's files ride on the conversation page itself
// (`ConversationMessageSnapshot.attachments` in `./backend`). A file waits for
// a device that has it: while none can serve it a fetch answers `waiting` and
// the file reads `waiting` until the app fetched it by itself, gave it up or
// was told to stop. The preview answers with raw bytes, like the Space
// one, and its two refusals end in the suffixes the viewer matches:
// `dm_attachment_not_downloaded` and `dm_attachment_preview_too_large`.
//
// Cancelling. The backend mints a cancel id for each fetch it runs and shows
// it as `fetchCancelId` on the file's snapshot while the fetch runs; the fetch
// command takes none. `dmCancelAttachmentFetch` names the fetch by that id, so
// a caller reads a fresh snapshot of the file to get it. The cancelled
// `dmFetchAttachment` then rejects `attachment_fetch_cancelled`, which is no
// failure: the file reads `not_downloaded` again.

import { invoke } from "@tauri-apps/api/core";
import { validateAttachmentFetchPurpose, validateExpectedAttachmentMetadata } from "./attachmentSafetyBridge";
import type { AttachmentFetchPurpose, ExpectedAttachmentMetadata } from "../shared/files/attachmentSafety";
import { characterLength, MESSAGE_TEXT_MAX_CHARACTERS, utf8ByteLength } from "../shared/format/textLimits";

import {
  assertSpaceAttachmentSelectionToken,
  parseNullableSpaceAttachmentSelection,
  parseRemoveSpaceAttachmentSelectionFileResponse,
  parseSpaceAttachmentSelection,
  type DmAttachmentSnapshot,
  type PacketDeliveryResponse,
  type RemoveSpaceAttachmentSelectionFileResponse,
  type SpaceAttachmentSelection,
} from "./backend";
import { parseScopedMessageAttachment, type ScopedMessageAttachment } from "./scopedMessageDto";
import { parseDmAttachment } from "./dmAttachmentDto";
import { parsePacketDelivery } from "./snapshotDto";
import {
  array,
  assertBoolean,
  assertClosedValue,
  assertNonEmptyString,
  assertOptionalScopedCursor,
  assertSafeCount,
  assertScopedId,
  assertShortId,
  exactKeys,
  record,
  U32_MAX,
} from "./scopedValidation";

export type { DmAttachmentSnapshot, DmAttachmentState } from "./backend";

/** The longest caption a DM with files carries, in UTF-8 bytes (`DIRECT_MESSAGE_ATTACHMENTS_TEXT_BYTES`). */
export const DM_ATTACHMENTS_TEXT_BYTES = 16 * 1024;

/**
 * Whether `text` fits a DM's caption as `dm_send_attachments` checks it: at most
 * `MESSAGE_TEXT_MAX_CHARACTERS` characters and `DM_ATTACHMENTS_TEXT_BYTES` UTF-8 bytes.
 */
export function fitsDmCaption(text: string): boolean {
  return characterLength(text) <= MESSAGE_TEXT_MAX_CHARACTERS && utf8ByteLength(text) <= DM_ATTACHMENTS_TEXT_BYTES;
}

/** The most entries one shared content page may ask for (`MAX_SHARED_CONTENT_PAGE`). */
export const SHARED_CONTENT_PAGE_MAX = 100;

/** The code a `dmFetchAttachment` that `dmCancelAttachmentFetch` stopped rejects with. */
export const DM_FETCH_CANCELLED_CODE = "attachment_fetch_cancelled";

/** Mirrors `DmAttachmentSelectionRef`: pick these two fields out of the DM picker's `SpaceAttachmentSelection`. */
export interface DmAttachmentSelectionRef {
  selectionToken: string;
  generation: number;
  /** The sender agreed to send files whose metadata cannot be removed. */
  allowUnstripped?: true;
}

/**
 * `fetched` is true both when the call downloaded the file and when this device already held it;
 * otherwise the file is `waiting` for a device that can serve it.
 */
export interface DmFetchAttachmentResponse {
  fetched: boolean;
  waiting: boolean;
}

/** What the reader's photo choice and the transport come to (`DmPhotoDownloads`). */
export type DmPhotoDownloads = "off" | "paused" | "friends" | "everyone";

export interface DmExportAttachmentResponse {
  destination: string;
  fileBytes: number;
}

export type SharedContentKind = "media" | "files" | "links";

export const SHARED_CONTENT_KINDS: readonly SharedContentKind[] = ["media", "files", "links"];

export type DmSharedItem =
  | { kind: "attachment"; attachment: DmAttachmentSnapshot }
  | { kind: "link"; url: string };

/** One shared file or link, with the DM that shares it (`deliveryId`, for `getConversationPageAround`). */
export interface DmSharedEntry {
  deliveryId: string;
  direction: "incoming" | "outgoing";
  createdAtMs: number;
  item: DmSharedItem;
}

/** `nextBeforeSeq` is the next page's `beforeSeq`, `null` once the oldest DM was read; a page may be empty while it is set. */
export interface DmSharedContentPage {
  entries: DmSharedEntry[];
  nextBeforeSeq: string | null;
}

export type ScopedSharedItem =
  | { kind: "attachment"; attachment: ScopedMessageAttachment }
  | { kind: "link"; url: string };

/** One shared file or link of a Space channel, with its message (`createOperationId`, for `scopedChannelMessagesAround`). */
export interface ScopedSharedEntry {
  createOperationId: string;
  authorAccountId: string;
  authorDisplayName: string | null;
  originAccountId: string | null;
  createdAtMs: number;
  item: ScopedSharedItem;
}

/** `nextCursor` is the next page's `before`, `null` once the oldest message was read. */
export interface ScopedSharedContentPage {
  entries: ScopedSharedEntry[];
  nextCursor: string | null;
}

const ARCHIVE_SEQ_PATTERN = /^[1-9][0-9]*$/u;

function assertArchiveSeq(value: unknown, field: string): asserts value is string {
  if (typeof value !== "string" || !ARCHIVE_SEQ_PATTERN.test(value)) {
    throw new BridgeValidationError(`${field} is invalid`);
  }
}

function assertSelectionRef(value: DmAttachmentSelectionRef): void {
  assertSpaceAttachmentSelectionToken(value.selectionToken);
  assertSafeCount(value.generation, "generation", U32_MAX);
}

function assertPageLimit(limit: number): void {
  if (!Number.isInteger(limit) || limit < 1 || limit > SHARED_CONTENT_PAGE_MAX) {
    throw new BridgeValidationError("limit is invalid");
  }
}

function parseLink(item: Record<string, unknown>, context: string): { kind: "link"; url: string } {
  exactKeys(item, ["kind", "url"], context);
  const url = item.url;
  if (typeof url !== "string" || !/^https?:\/\/\S+$/iu.test(url)) {
    throw new BridgeValidationError(`${context} url is invalid`);
  }
  return { kind: "link", url };
}

function parseDmSharedItem(value: unknown): DmSharedItem {
  const item = record(value, "DM shared item");
  if (item.kind === "link") return parseLink(item, "DM shared item");
  if (item.kind !== "attachment") throw new BridgeValidationError("DM shared item kind is invalid");
  exactKeys(item, ["kind", "attachment"], "DM shared item");
  return { kind: "attachment", attachment: parseDmAttachment(item.attachment) };
}

function parseDmSharedContentPage(value: unknown): DmSharedContentPage {
  const page = record(value, "DM shared content page");
  exactKeys(page, ["entries", "nextBeforeSeq"], "DM shared content page");
  const entries = array(page.entries, "DM shared content entries").map((value) => {
    const entry = record(value, "DM shared entry");
    exactKeys(entry, ["deliveryId", "direction", "createdAtMs", "item"], "DM shared entry");
    assertShortId(entry.deliveryId, "DM shared entry deliveryId");
    assertClosedValue(entry.direction, ["incoming", "outgoing"], "DM shared entry direction");
    assertSafeCount(entry.createdAtMs, "DM shared entry createdAtMs");
    return {
      deliveryId: entry.deliveryId,
      direction: entry.direction,
      createdAtMs: entry.createdAtMs,
      item: parseDmSharedItem(entry.item),
    };
  });
  const nextBeforeSeq = page.nextBeforeSeq;
  if (nextBeforeSeq !== null) assertArchiveSeq(nextBeforeSeq, "DM shared content nextBeforeSeq");
  return { entries, nextBeforeSeq };
}

function parseScopedSharedItem(value: unknown): ScopedSharedItem {
  const item = record(value, "Scoped shared item");
  if (item.kind === "link") return parseLink(item, "Scoped shared item");
  if (item.kind !== "attachment") throw new BridgeValidationError("Scoped shared item kind is invalid");
  exactKeys(item, ["kind", "attachment"], "Scoped shared item");
  return { kind: "attachment", attachment: parseScopedMessageAttachment(item.attachment) };
}

function parseScopedSharedContentPage(value: unknown): ScopedSharedContentPage {
  const page = record(value, "Scoped shared content page");
  exactKeys(page, ["entries", "nextCursor"], "Scoped shared content page");
  const entries = array(page.entries, "Scoped shared content entries").map((value) => {
    const entry = record(value, "Scoped shared entry");
    exactKeys(
      entry,
      ["createOperationId", "authorAccountId", "authorDisplayName", "originAccountId", "createdAtMs", "item"],
      "Scoped shared entry",
    );
    assertScopedId(entry.createOperationId, "Scoped shared entry createOperationId");
    assertScopedId(entry.authorAccountId, "Scoped shared entry authorAccountId");
    if (entry.authorDisplayName !== null && typeof entry.authorDisplayName !== "string") throw new Error("Invalid shared author name");
    if (entry.originAccountId !== null) assertScopedId(entry.originAccountId, "Scoped shared origin author");
    assertSafeCount(entry.createdAtMs, "Scoped shared entry createdAtMs");
    return {
      createOperationId: entry.createOperationId,
      authorAccountId: entry.authorAccountId,
      authorDisplayName: entry.authorDisplayName,
      originAccountId: entry.originAccountId,
      createdAtMs: entry.createdAtMs,
      item: parseScopedSharedItem(entry.item),
    };
  });
  assertOptionalScopedCursor(page.nextCursor, "Scoped shared content nextCursor");
  return { entries, nextCursor: page.nextCursor };
}

function parseDmFetchAttachmentResponse(value: unknown): DmFetchAttachmentResponse {
  const response = record(value, "DM fetch attachment response");
  exactKeys(response, ["fetched", "waiting"], "DM fetch attachment response");
  assertBoolean(response.fetched, "DM fetch attachment response fetched");
  assertBoolean(response.waiting, "DM fetch attachment response waiting");
  return { fetched: response.fetched, waiting: response.waiting };
}

function parseDmExportAttachmentResponse(value: unknown): DmExportAttachmentResponse {
  const response = record(value, "DM export attachment response");
  exactKeys(response, ["destination", "fileBytes"], "DM export attachment response");
  assertNonEmptyString(response.destination, "DM export attachment response destination");
  assertSafeCount(response.fileBytes, "DM export attachment response fileBytes");
  return { destination: response.destination, fileBytes: response.fileBytes };
}

/** A raw `tauri::ipc::Response` reaches the webview as an `ArrayBuffer` and nothing else. */
function parsePreviewResponse(value: unknown): ArrayBuffer {
  if (!(value instanceof ArrayBuffer)) {
    throw new BridgeValidationError("DM preview attachment response is invalid");
  }
  return value;
}

function assertFileArguments(peerAccountId: string, deliveryId: string, contentId: string): void {
  assertScopedId(peerAccountId, "peerAccountId");
  assertShortId(deliveryId, "deliveryId");
  assertScopedId(contentId, "contentId");
}

/** Opens the native file picker for a DM to `peerAccountId`; `null` when the user cancelled it. */
export async function pickDmAttachments(
  peerAccountId: string,
): Promise<SpaceAttachmentSelection | null> {
  assertScopedId(peerAccountId, "peerAccountId");
  return invoke<unknown>("pick_dm_attachments", { peerAccountId }).then(
    parseNullableSpaceAttachmentSelection,
  );
}

export async function discardDmAttachmentSelection(
  peerAccountId: string,
  selectionToken: string,
): Promise<{ discarded: boolean }> {
  assertScopedId(peerAccountId, "peerAccountId");
  assertSpaceAttachmentSelectionToken(selectionToken);
  return invoke<{ discarded: boolean }>("discard_dm_attachment_selection", {
    peerAccountId,
    selectionToken,
  });
}

/** Drops one picked file; the response holds the shorter selection, `null` once none is left. */
export async function removeDmAttachmentSelectionFile(
  peerAccountId: string,
  selectionSnapshot: SpaceAttachmentSelection,
  attachmentIndex: number,
): Promise<RemoveSpaceAttachmentSelectionFileResponse> {
  assertScopedId(peerAccountId, "peerAccountId");
  const requestSelection = parseSpaceAttachmentSelection(selectionSnapshot);
  if (
    !Number.isInteger(attachmentIndex) ||
    attachmentIndex < 0 ||
    attachmentIndex >= requestSelection.files.length
  ) {
    throw new BridgeValidationError("DM attachment selection attachmentIndex is invalid");
  }
  if (requestSelection.files.length > 1 && requestSelection.generation === U32_MAX) {
    throw new BridgeValidationError("DM attachment selection generation is invalid");
  }
  return invoke<unknown>("remove_dm_attachment_selection_file", {
    peerAccountId,
    selectionToken: requestSelection.selectionToken,
    attachmentIndex,
    expectedSelectionGeneration: requestSelection.generation,
  }).then((response) =>
    parseRemoveSpaceAttachmentSelectionFileResponse(response, requestSelection, attachmentIndex),
  );
}

/**
 * Sends the selected files to `peerAccountId` with `text` as their caption
 * (refused before the command unless it {@link fitsDmCaption});
 * `replyTo`, a DM's `deliveryId` in this conversation, makes it a reply, as
 * `sendDirectMessage`'s does. The DM goes out like any other, through the
 * peer's mailbox while it is offline.
 */
export async function dmSendAttachments(
  peerAccountId: string,
  text: string | null,
  attachmentSelection: DmAttachmentSelectionRef,
  replyTo: string | null = null,
  forwarded = false,
  videoPosters: readonly import("./scopedAttachmentsBridge").OutgoingVideoPoster[] = [],
): Promise<PacketDeliveryResponse> {
  assertScopedId(peerAccountId, "peerAccountId");
  assertSelectionRef(attachmentSelection);
  if (replyTo !== null) assertShortId(replyTo, "replyTo");
  if (text !== null && !fitsDmCaption(text)) {
    throw new BridgeValidationError("text is too long");
  }
  return invoke<unknown>("dm_send_attachments", {
    peerAccountId,
    text,
    replyTo,
    attachmentSelection: {
      selectionToken: attachmentSelection.selectionToken,
      generation: attachmentSelection.generation,
      ...(attachmentSelection.allowUnstripped === true ? { allowUnstripped: true } : {}),
    },
    ...(forwarded ? { forwarded: true } : {}),
    ...(videoPosters.length === 0 ? {} : { videoPosters: videoPosters.map(({ fileIndex, jpeg }) => ({ fileIndex, jpeg })) }),
  }).then(parsePacketDelivery);
}

/** Downloads a file of a DM this device received from its sender's device. */
export async function dmFetchAttachment(
  peerAccountId: string,
  deliveryId: string,
  contentId: string,
  purpose: AttachmentFetchPurpose,
  expected: ExpectedAttachmentMetadata,
): Promise<DmFetchAttachmentResponse> {
  assertFileArguments(peerAccountId, deliveryId, contentId);
  return invoke<unknown>("dm_fetch_attachment", { peerAccountId, deliveryId, contentId,
    purpose: validateAttachmentFetchPurpose(purpose), expectedMetadata: validateExpectedAttachmentMetadata(expected) }).then(
    parseDmFetchAttachmentResponse,
  );
}

/**
 * Stops the running fetch of one file that `fetchCancelId` (its snapshot's, read while the fetch
 * runs) names. `true` when a fetch was stopped, `false` when none matched (it had ended, or a
 * newer one runs); the stopped `dmFetchAttachment` rejects `DM_FETCH_CANCELLED_CODE`.
 */
export async function dmCancelAttachmentFetch(
  peerAccountId: string,
  deliveryId: string,
  contentId: string,
  fetchCancelId: string,
): Promise<boolean> {
  assertFileArguments(peerAccountId, deliveryId, contentId);
  assertShortId(fetchCancelId, "fetchCancelId");
  return invoke<unknown>("dm_cancel_attachment_fetch", {
    peerAccountId,
    deliveryId,
    contentId,
    fetchCancelId,
  }).then((value) => {
    assertBoolean(value, "DM cancel attachment fetch response");
    return value;
  });
}

/** Ends the wait of a file and its retry in flight; `false` when it did not wait any more. */
export async function dmCancelAttachmentWait(
  peerAccountId: string,
  deliveryId: string,
  contentId: string,
): Promise<boolean> {
  assertFileArguments(peerAccountId, deliveryId, contentId);
  return invoke<unknown>("dm_cancel_attachment_wait", { peerAccountId, deliveryId, contentId }).then((value) => {
    assertBoolean(value, "DM cancel attachment wait response");
    return value;
  });
}

/** Tells the app which waiting photos it may fetch by itself. */
export async function setDmPhotoDownloads(choice: DmPhotoDownloads): Promise<void> {
  await invoke("set_dm_photo_downloads", { choice });
}

/** Saves a file into a folder the user picks; `null` when the user cancelled the picker. */
export async function dmExportAttachment(
  peerAccountId: string,
  deliveryId: string,
  contentId: string,
  expected: ExpectedAttachmentMetadata,
): Promise<DmExportAttachmentResponse | null> {
  assertFileArguments(peerAccountId, deliveryId, contentId);
  return invoke<unknown>("dm_export_attachment", { peerAccountId, deliveryId, contentId,
    expectedMetadata: validateExpectedAttachmentMetadata(expected) }).then(
    (value) => (value === null ? null : parseDmExportAttachmentResponse(value)),
  );
}

/**
 * A downloaded file's plaintext for the in-app viewer as an `ArrayBuffer`.
 * Rejects `dm_attachment_not_downloaded` before `dmFetchAttachment`, and
 * `dm_attachment_preview_too_large` past 100 MiB (offer `dmExportAttachment`).
 */
export async function previewDmAttachment(
  peerAccountId: string,
  deliveryId: string,
  contentId: string,
): Promise<ArrayBuffer> {
  assertFileArguments(peerAccountId, deliveryId, contentId);
  return invoke<unknown>("dm_preview_attachment", { peerAccountId, deliveryId, contentId }).then(
    parsePreviewResponse,
  );
}

/** One page of a DM conversation's media, files or links, newest first, from `beforeSeq` on. */
export async function dmSharedContent(
  peerAccountId: string,
  kind: SharedContentKind,
  beforeSeq: string | null = null,
  limit = 30,
): Promise<DmSharedContentPage> {
  assertScopedId(peerAccountId, "peerAccountId");
  assertClosedValue(kind, SHARED_CONTENT_KINDS, "kind");
  if (beforeSeq !== null) assertArchiveSeq(beforeSeq, "beforeSeq");
  assertPageLimit(limit);
  return invoke<unknown>("dm_shared_content", { peerAccountId, kind, beforeSeq, limit }).then(
    parseDmSharedContentPage,
  );
}

/** One page of a Space channel's media, files or links, newest first, from `before` on. */
export async function scopedSharedContent(
  spaceId: string,
  channelId: string,
  kind: SharedContentKind,
  before: string | null = null,
  limit = 30,
): Promise<ScopedSharedContentPage> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertClosedValue(kind, SHARED_CONTENT_KINDS, "kind");
  assertOptionalScopedCursor(before, "before");
  assertPageLimit(limit);
  return invoke<unknown>("scoped_shared_content", {
    spaceId,
    channelId,
    kind,
    before,
    limit,
  }).then(parseScopedSharedContentPage);
}
