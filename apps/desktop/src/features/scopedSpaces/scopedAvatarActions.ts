// Mutation orchestration and local encoding for the Space avatar (ADR 0055
// plan slice S7b2c, brief item 4). Set/clear both refetch the Space list
// afterward: the avatar's `operationId`/`available` summary
// (`ScopedSpaceAvatarSummary`) lives on `ScopedSpaceSummary`, not on any
// per-Space entry, so the list is the one cached place a mutation here can
// change -- `ScopedSpaceAvatar.tsx`'s own avatar-loading session then
// notices the summary's new identity and reloads the decrypted image.

import { scopedClearSpaceAvatar, scopedSetSpaceAvatar } from "../../bridge/scopedAvatarBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";
import { stripRoomImageMetadata } from "../../shared/ui/photo/roomImageMetadata";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedSpaceList } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * Mirrors the legacy Space avatar editor's own limits
 * (`SPACE_AVATAR_MAX_BYTES`/`encodeSpaceAvatar` in
 * `features/spaces/spaceRouteModel.ts`): PNG/JPEG only, non-empty, capped at
 * 512 KiB. Duplicated rather than imported -- that module belongs to the
 * legacy room-protocol feature this slice must not depend on (deleted at
 * cutover, S7b2e) -- but the limit itself is protocol-agnostic: nothing
 * about "how big a locally chosen avatar image file may be" is specific to
 * the legacy room protocol's own asset pipeline.
 */
export const SCOPED_SPACE_AVATAR_MAX_BYTES = 512 * 1024;

export type ScopedSpaceAvatarEncoding =
  | { kind: "valid"; avatarBase64: string }
  | { kind: "invalid"; reason: "type" | "empty" | "too_large" };

/**
 * The upload encoding of a Space icon or group photo: PNG or JPEG only, with every chunk or segment
 * the backend refuses (an ICC profile or text a WebKit canvas wrote) dropped first.
 */
export function encodeScopedSpaceAvatar(
  source: Uint8Array,
  mediaType: string,
): ScopedSpaceAvatarEncoding {
  if (mediaType !== "image/png" && mediaType !== "image/jpeg") {
    return { kind: "invalid", reason: "type" };
  }
  const bytes = stripRoomImageMetadata(source, mediaType);
  if (bytes.byteLength === 0) {
    return { kind: "invalid", reason: "empty" };
  }
  if (bytes.byteLength > SCOPED_SPACE_AVATAR_MAX_BYTES) {
    return { kind: "invalid", reason: "too_large" };
  }
  let binary = "";
  for (let offset = 0; offset < bytes.byteLength; offset += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(offset, offset + 0x8000));
  }
  return { kind: "valid", avatarBase64: btoa(binary) };
}

export async function setScopedSpaceAvatarAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  avatarBase64: string,
): Promise<ScopedActionResult> {
  try {
    await scopedSetSpaceAvatar(spaceId, avatarBase64);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function clearScopedSpaceAvatarAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedClearSpaceAvatar(spaceId);
    await fetchScopedSpaceList(store);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
