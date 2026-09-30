// Pasted and dropped files (test round 1, wave 4, the composer lane). Mirrors the four Tauri
// commands registered from `src-tauri/src/composer_attachment_commands.rs`, whose state methods
// live in `src-tauri/src/state/composer_attachments.rs`: `stage_pasted_space_attachment` and
// `stage_pasted_dm_attachment` copy pasted bytes into a file of the app's own, and
// `add_dropped_space_attachments` and `add_dropped_dm_attachments` name files dropped on the
// window where they are. All four add to the selection the composer holds (its token and the
// generation it last saw), or start one, and answer with the selection as the pickers do
// (`SpaceAttachmentSelection`), so a send consumes it like a picked one.
//
// Errors are the backend's `{ code }` untouched (`commandErrorCode` reads it): the picker's
// `space_attachment_selection_*` codes, and `space_attachment_selection_full`,
// `space_attachment_paste_too_large`, `space_attachment_paste_invalid`,
// `space_attachment_staging_unavailable` and `space_attachment_source_unavailable`.

import { invoke } from "@tauri-apps/api/core";

import {
  assertSpaceAttachmentSelectionToken,
  parseSpaceAttachmentSelection,
  type SpaceAttachmentSelection,
} from "./backend";
import { assertSafeCount, assertScopedId, U32_MAX } from "./scopedValidation";

/** The most bytes one pasted file may hold (`PASTED_ATTACHMENT_MAX_BYTES`). */
export const PASTE_MAX_BYTES = 32 * 1024 * 1024;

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

const CHUNK = 0x8000;

/** Standard base64 of `bytes`, in chunks so a large paste does not overflow the call stack. */
export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let at = 0; at < bytes.length; at += CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(at, at + CHUNK));
  }
  return btoa(binary);
}

/**
 * Copies pasted `bytes` into a file named `fileName` in the app's data directory and adds it to
 * the tray of `target`. The backend refuses an empty paste and one over `PASTE_MAX_BYTES`, and a
 * tray that holds `ATTACHMENT_MAX_FILES` already.
 */
export async function stagePastedAttachment(
  target: FilesTarget,
  base: AttachmentBase | null,
  fileName: string,
  bytes: Uint8Array,
): Promise<SpaceAttachmentSelection> {
  assertTarget(target);
  assertBase(base);
  const data = bytesToBase64(bytes);
  const request =
    target.kind === "space"
      ? invoke<unknown>("stage_pasted_space_attachment", {
          spaceId: target.spaceId,
          channelId: target.channelId,
          base: baseArgument(base),
          fileName,
          data,
        })
      : invoke<unknown>("stage_pasted_dm_attachment", {
          peerAccountId: target.peerAccountId,
          base: baseArgument(base),
          fileName,
          data,
        });
  return request.then(parseSpaceAttachmentSelection);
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
          paths,
        })
      : invoke<unknown>("add_dropped_dm_attachments", {
          peerAccountId: target.peerAccountId,
          base: baseArgument(base),
          paths,
        });
  return request.then(parseSpaceAttachmentSelection);
}
