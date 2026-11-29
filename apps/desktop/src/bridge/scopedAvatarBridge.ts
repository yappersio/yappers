// Scoped-protocol bridge: the Space avatar (ADR 0055 plan slice S7b2a).
// Mirrors four of the sixteen `scoped_*` Tauri commands registered from
// `src-tauri/src/scoped_settings_commands.rs` whose own state methods live
// in `src-tauri/src/state/scoped_space_settings.rs` (S7b1b):
// `scoped_set_space_avatar`, `scoped_clear_space_avatar`,
// `scoped_space_avatar_image`, `scoped_fetch_space_avatar`. Categories/
// search and join-policy/approval commands from that same Rust file are
// their own sibling bridge modules
// (`scopedCategoriesBridge.ts`/`scopedJoinBridge.ts`), matching this file's
// own narrower scope.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import {
  assertBoolean,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  U16_MAX,
  type ScopedOperationResponse,
} from "./scopedValidation";

export interface ScopedSpaceAvatarImage {
  mediaType: string;
  pixelWidth: number;
  pixelHeight: number;
  dataBase64: string;
}

/**
 * `image` is `null` when the Space has no avatar set at all -- distinct
 * from the avatar being set but not yet fetched to this device, which
 * surfaces as a `scoped_not_found` error instead (see
 * `DesktopState::scoped_space_avatar_image`'s own doc): call
 * `scopedFetchSpaceAvatar` and retry. The desktop CSP allows `blob:` but not
 * `data:`, so a caller turns `dataBase64` into a `blob:` URL rather than
 * using it as an `<img src>` directly.
 */
export interface ScopedSpaceAvatarImageResponse {
  image: ScopedSpaceAvatarImage | null;
}

/**
 * `fetched` is `true` both when this call actually downloaded the avatar
 * ciphertext and when this device already held it -- see
 * `DesktopState::scoped_fetch_space_avatar`'s own doc for why "already have
 * it" is folded into an ordinary success rather than a distinct outcome.
 */
export interface ScopedFetchSpaceAvatarResponse {
  fetched: boolean;
}

export type { ScopedOperationResponse };

function parseScopedSpaceAvatarImage(value: unknown): ScopedSpaceAvatarImage {
  const image = record(value, "Scoped space avatar image");
  exactKeys(
    image,
    ["mediaType", "pixelWidth", "pixelHeight", "dataBase64"],
    "Scoped space avatar image",
  );
  assertNonEmptyString(image.mediaType, "Scoped space avatar image mediaType");
  assertSafeCount(image.pixelWidth, "Scoped space avatar image pixelWidth", U16_MAX);
  assertSafeCount(image.pixelHeight, "Scoped space avatar image pixelHeight", U16_MAX);
  assertNonEmptyString(image.dataBase64, "Scoped space avatar image dataBase64");
  return {
    mediaType: image.mediaType,
    pixelWidth: image.pixelWidth,
    pixelHeight: image.pixelHeight,
    dataBase64: image.dataBase64,
  };
}

export function parseScopedSpaceAvatarImageResponse(value: unknown): ScopedSpaceAvatarImageResponse {
  const response = record(value, "Scoped space avatar image response");
  exactKeys(response, ["image"], "Scoped space avatar image response");
  const image = response.image === null ? null : parseScopedSpaceAvatarImage(response.image);
  return { image };
}

export function parseScopedFetchSpaceAvatarResponse(value: unknown): ScopedFetchSpaceAvatarResponse {
  const response = record(value, "Scoped fetch space avatar response");
  exactKeys(response, ["fetched"], "Scoped fetch space avatar response");
  assertBoolean(response.fetched, "Scoped fetch space avatar response fetched");
  return { fetched: response.fetched };
}

export async function scopedSetSpaceAvatar(
  spaceId: string,
  avatarBase64: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_set_space_avatar", { spaceId, avatarBase64 }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedClearSpaceAvatar(spaceId: string): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_clear_space_avatar", { spaceId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedSpaceAvatarImage(
  spaceId: string,
): Promise<ScopedSpaceAvatarImageResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_avatar_image", { spaceId }).then(
    parseScopedSpaceAvatarImageResponse,
  );
}

export async function scopedFetchSpaceAvatar(
  spaceId: string,
): Promise<ScopedFetchSpaceAvatarResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_fetch_space_avatar", { spaceId }).then(
    parseScopedFetchSpaceAvatarResponse,
  );
}
