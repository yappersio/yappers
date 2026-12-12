// Pasted and dropped files (test round 1, wave 4, the composer lane). Mirrors the three Tauri
// commands registered from `src-tauri/src/composer_attachment_commands.rs`, whose state methods
// live in `src-tauri/src/state/composer_attachments.rs`: `stage_pasted_attachment` copies pasted
// bytes (its raw body, the target in a header; on Android one base64 string with the header in
// `header`, since its webview has no raw body) into a file of the app's own, and
// `add_dropped_space_attachments` and `add_dropped_dm_attachments` name files dropped on the
// window where they are. All four add to the selection the composer holds (its token and the
// generation it last saw), or start one, and answer with the selection as the pickers do
// (`SpaceAttachmentSelection`), so a send consumes it like a picked one.
//
// A paste is a `Blob`: each request reads only its own `PASTE_PIECE_BYTES` slice, so a film of
// several gigabytes never has to fit in the page's memory.
//
// Errors are the backend's `{ code }` untouched (`commandErrorCode` reads it): the picker's
// `space_attachment_selection_*` codes, and `space_attachment_selection_full`,
// `space_attachment_paste_too_large`, `space_attachment_paste_invalid`,
// `space_attachment_staging_unavailable` and `space_attachment_source_unavailable`.

import { invoke } from "@tauri-apps/api/core";

import { ATTACHMENT_MAX_FILE_BYTES } from "../shared/format/attachmentLimits";
import { isAndroidRuntime } from "../shared/platform/mobileRuntime";
import {
  assertSpaceAttachmentSelectionToken,
  parseSpaceAttachmentSelection,
  type SpaceAttachmentSelection,
} from "./backend";
import { encodeBase64 } from "./base64";
import { BridgeValidationError } from "./commandErrors";
import { assertSafeCount, assertScopedId, exactKeys, record, U32_MAX } from "./scopedValidation";

/**
 * The most bytes one pasted or dropped file may hold: the attachment content bound
 * (`hub_app::SCOPED_ATTACHMENT_MAX_FILE_BYTES`), not a share cap.
 */
export const PASTE_MAX_BYTES = ATTACHMENT_MAX_FILE_BYTES;

/** The most files one message carries (`ROOM_ATTACHMENT_REFS`). */
export const ATTACHMENT_MAX_FILES = 8;

/** The selection a paste or a drop adds to: the one the composer holds, at the generation it last saw. */
export interface AttachmentBase {
  selectionToken: string;
  generation: number;
}

/** Whose tray the files go to: a Space channel's, or one friend's conversation's. */
export type FilesTarget =
  | { kind: "space"; spaceId: string; channelId: string }
  | { kind: "dm"; peerAccountId: string };

function assertBase(base: AttachmentBase | null): void {
  if (base === null) return;
  assertSpaceAttachmentSelectionToken(base.selectionToken);
  assertSafeCount(base.generation, "generation", U32_MAX);
}

function assertTarget(target: FilesTarget): void {
  if (target.kind === "space") {
    assertScopedId(target.spaceId, "spaceId");
    assertScopedId(target.channelId, "channelId");
  } else {
    assertScopedId(target.peerAccountId, "peerAccountId");
  }
}

/** The request's `base`: the selection's token and generation, and nothing else (`deny_unknown_fields`). */
function baseArgument(base: AttachmentBase | null): AttachmentBase | null {
  return base === null ? null : { selectionToken: base.selectionToken, generation: base.generation };
}

/** The header naming a paste's piece (`PASTED_HEADER`): base64 of its JSON, since a header is ASCII. */
const PASTE_HEADER = "x-yappers-paste";

/**
 * The bytes one piece of a paste carries. One IPC call of a whole 13 MB photo held the page and
 * the window for about half a second (0.0.1 #119); a piece of this size takes a few milliseconds.
 */
export const PASTE_PIECE_BYTES = 512 * 1024;

/** One piece's header, as the backend's `PastedPiece` reads it. */
export function pasteHeader(piece: {
  target: FilesTarget;
  base: AttachmentBase | null;
  fileName: string;
  size: number;
  upload: string | null;
}): string {
  const { target } = piece;
  const named = {
    target: target.kind === "space"
      ? { kind: "space", spaceId: target.spaceId, channelId: target.channelId }
      : { kind: "dm", peerAccountId: target.peerAccountId },
    base: baseArgument(piece.base),
    fileName: piece.fileName,
    size: piece.size,
    upload: piece.upload,
  };
  const utf8 = new TextEncoder().encode(JSON.stringify(named));
  return encodeBase64(utf8);
}

/** A piece's answer: the upload to name in the next piece, or the selection once the paste is whole. */
function parseProgress(value: unknown): { upload: string } | { selection: SpaceAttachmentSelection } {
  const progress = record(value, "Paste progress");
  if (progress.kind === "partial") {
    exactKeys(progress, ["kind", "upload"], "Paste progress");
    if (typeof progress.upload !== "string" || !/^[0-9a-f]{32}$/u.test(progress.upload)) {
      throw new BridgeValidationError("Paste progress upload is invalid");
    }
    return { upload: progress.upload };
  }
  exactKeys(progress, ["kind", "selection"], "Paste progress");
  if (progress.kind !== "done") throw new BridgeValidationError("Paste progress is invalid");
  return { selection: parseSpaceAttachmentSelection(progress.selection) };
}

/**
 * Copies pasted `content` into a file named `fileName` in the app's data directory and adds it to
 * the tray of `target`. The bytes go as raw request bodies, never as text, in pieces of
 * `PASTE_PIECE_BYTES` read from the Blob one at a time, so no single call holds the page or the
 * window and the whole file is never in memory; on Android, where the webview has no raw body,
 * each piece goes as one base64 string beside its header. The backend refuses an empty paste and
 * one over `PASTE_MAX_BYTES`, and a tray that holds `ATTACHMENT_MAX_FILES` already.
 */
export async function stagePastedAttachment(
  target: FilesTarget,
  base: AttachmentBase | null,
  fileName: string,
  content: Blob,
  progress?: { signal: AbortSignal; update(name: string, fraction?: number, committing?: boolean): void },
): Promise<SpaceAttachmentSelection> {
  assertTarget(target);
  assertBase(base);
  if (content.size <= 0) throw new BridgeValidationError("A paste needs bytes");
  const android = isAndroidRuntime();
  let upload: string | null = null;
  let readMs = 0;
  let hostMs = 0;
  const send = (piece: Uint8Array) => {
    const header = pasteHeader({ target, base, fileName, size: content.size, upload });
    return android
      ? invoke<unknown>("stage_pasted_attachment", { header, piece: encodeBase64(piece) })
      : invoke<unknown>("stage_pasted_attachment", piece, { headers: { [PASTE_HEADER]: header } });
  };
  try {
    for (let offset = 0; offset < content.size; offset += PASTE_PIECE_BYTES) {
      progress?.signal.throwIfAborted();
      const end = Math.min(offset + PASTE_PIECE_BYTES, content.size);
      const reading = performance.now();
      const piece = new Uint8Array(await content.slice(offset, end).arrayBuffer());
      readMs += performance.now() - reading;
      progress?.signal.throwIfAborted();
      if (end === content.size) progress?.update(fileName, offset / content.size, true);
      const sending = performance.now();
      const answer = parseProgress(await send(piece));
      hostMs += performance.now() - sending;
      if ("selection" in answer) return answer.selection;
      upload = answer.upload;
      progress?.update(fileName, end / content.size);
    }
    throw new BridgeValidationError("Paste ended before the backend took it whole");
  } catch (error) {
    // An empty continuation consumes the one-use token and discards the staged partial file.
    if (upload !== null) await send(new Uint8Array()).catch(() => undefined);
    throw error;
  } finally {
    if (progress) console.info("Drop staging", { bytes: content.size, readMs, hostMs });
  }
}

/**
 * Adds the files at `paths`, dropped on the window by the operating system, to the tray of
 * `target`. Nothing is copied. The backend takes only paths the window's own drop event named
 * (the page cannot name a file the user did not drop), each once, and refuses a path that is
 * not an absolute, readable file outside the app's data directory, and more paths than a
 * message carries.
 */
export async function addDroppedAttachments(
  target: FilesTarget,
  base: AttachmentBase | null,
  paths: readonly string[],
): Promise<SpaceAttachmentSelection> {
  assertTarget(target);
  assertBase(base);
  const request =
    target.kind === "space"
      ? invoke<unknown>("add_dropped_space_attachments", {
          spaceId: target.spaceId,
          channelId: target.channelId,
          base: baseArgument(base),
          dropId: null,
          paths,
        })
      : invoke<unknown>("add_dropped_dm_attachments", {
          peerAccountId: target.peerAccountId,
          base: baseArgument(base),
          dropId: null,
          paths,
        });
  return request.then(parseSpaceAttachmentSelection);
}

/**
 * Adds the files a Windows WebView2 drop granted under `dropId` to the tray of `target`. The
 * paths stay on the host: only that drop's grant can answer, once, and the page names no path.
 */
export async function addDroppedAttachmentsByGrant(
  target: FilesTarget,
  base: AttachmentBase | null,
  dropId: string,
): Promise<SpaceAttachmentSelection> {
  assertTarget(target);
  assertBase(base);
  if (!/^[0-9a-f]{32}$/u.test(dropId)) {
    throw new BridgeValidationError("dropId is invalid");
  }
  const request =
    target.kind === "space"
      ? invoke<unknown>("add_dropped_space_attachments", {
          spaceId: target.spaceId,
          channelId: target.channelId,
          base: baseArgument(base),
          dropId,
          paths: null,
        })
      : invoke<unknown>("add_dropped_dm_attachments", {
          peerAccountId: target.peerAccountId,
          base: baseArgument(base),
          dropId,
          paths: null,
        });
  return request.then(parseSpaceAttachmentSelection);
}

/**
 * Forwarding: adds the plaintext of `source`, a file of a message this device holds, to the tray
 * of `target` (a staged copy beside pasted ones), or starts one, so a forward sends the file as
 * the target's own new attachment. A file this device has not downloaded is refused as its Save
 * is (`scoped_attachment_not_downloaded`, `dm_attachment_not_downloaded`).
 */
export async function stageForwardedAttachment(
  source: import("./attachmentThumbnailsBridge").StoredAttachmentThumbnailTarget,
  target: FilesTarget,
  base: AttachmentBase | null,
): Promise<SpaceAttachmentSelection> {
  assertTarget(target);
  assertBase(base);
  if (source.kind === "spaceChannel") {
    assertScopedId(source.spaceId, "spaceId");
    assertScopedId(source.channelId, "channelId");
    assertScopedId(source.createOperationId, "createOperationId");
    assertScopedId(source.originOperationId, "originOperationId");
  } else {
    assertScopedId(source.peerAccountId, "peerAccountId");
    assertScopedId(source.contentId, "contentId");
  }
  return invoke<unknown>("stage_forwarded_attachment", {
    source: { ...source },
    target: { ...target },
    base: baseArgument(base),
  }).then(parseSpaceAttachmentSelection);
}
