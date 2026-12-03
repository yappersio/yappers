// Scoped-protocol bridge: the Space banner and the channel cover. Mirrors eight `scoped_*` Tauri
// commands and reuses `scopedAvatarBridge.ts`'s image and fetch parsers, since a cover's image
// is answered in the same shape as a Space avatar's: `image` is `null` when none is set, and a
// cover that is set but not on this device yet errors with `scoped_not_found` (call the fetch,
// then read again). Both are optional keys on the Space and channel summaries, absent for none.

import { invoke } from "@tauri-apps/api/core";

import {
  parseScopedFetchSpaceAvatarResponse,
  parseScopedSpaceAvatarImageResponse,
  type ScopedFetchSpaceAvatarResponse,
  type ScopedSpaceAvatarImageResponse,
} from "./scopedAvatarBridge";
import {
  assertBoolean,
  assertNonEmptyString,
  assertSafeCount,
  assertScopedId,
  exactKeys,
  parseScopedOperationResponse,
  record,
  U16_MAX,
  U32_MAX,
  type ScopedOperationResponse,
} from "./scopedValidation";

/** The cover (or banner) a channel (or Space) has, as its summary carries it. */
export interface ScopedCoverSummary {
  /** The record that set it: a cache version. */
  operationId: string;
  mediaType: string;
  pixelWidth: number;
  pixelHeight: number;
  encodedBytes: number;
  /** The point of the image kept in view when it is cropped to fit, in percent (0 to 100). */
  focalX: number;
  focalY: number;
  /** The ciphertext is already on this device; otherwise fetch it first. */
  available: boolean;
}

export type ScopedCoverImageResponse = ScopedSpaceAvatarImageResponse;
export type ScopedFetchCoverResponse = ScopedFetchSpaceAvatarResponse;
export type { ScopedOperationResponse };

const COVER_KEYS = [
  "operationId",
  "mediaType",
  "pixelWidth",
  "pixelHeight",
  "encodedBytes",
  "focalX",
  "focalY",
  "available",
];

function assertPercent(value: unknown, field: string): asserts value is number {
  assertSafeCount(value, field, 100);
}

export function parseScopedCoverSummary(value: unknown, what: string): ScopedCoverSummary {
  const cover = record(value, `Scoped ${what} summary`);
  exactKeys(cover, COVER_KEYS, `Scoped ${what} summary`);
  assertScopedId(cover.operationId, "operationId");
  assertNonEmptyString(cover.mediaType, `Scoped ${what} summary mediaType`);
  assertSafeCount(cover.pixelWidth, `Scoped ${what} summary pixelWidth`, U16_MAX);
  assertSafeCount(cover.pixelHeight, `Scoped ${what} summary pixelHeight`, U16_MAX);
  assertSafeCount(cover.encodedBytes, `Scoped ${what} summary encodedBytes`, U32_MAX);
  assertPercent(cover.focalX, `Scoped ${what} summary focalX`);
  assertPercent(cover.focalY, `Scoped ${what} summary focalY`);
  assertBoolean(cover.available, `Scoped ${what} summary available`);
  return {
    operationId: cover.operationId,
    mediaType: cover.mediaType,
    pixelWidth: cover.pixelWidth,
    pixelHeight: cover.pixelHeight,
    encodedBytes: cover.encodedBytes,
    focalX: cover.focalX,
    focalY: cover.focalY,
    available: cover.available,
  };
}

/** What a cover write sends: the image as base64, or `null` to keep the current one and move only its focal point. */
export interface ScopedCoverWrite {
  imageBase64: string | null;
  focalX: number;
  focalY: number;
}

function assertWrite(write: ScopedCoverWrite): void {
  if (write.imageBase64 !== null) assertNonEmptyString(write.imageBase64, "imageBase64");
  assertPercent(write.focalX, "focalX");
  assertPercent(write.focalY, "focalY");
}

export async function scopedSetSpaceBanner(
  spaceId: string,
  write: ScopedCoverWrite,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertWrite(write);
  return invoke<unknown>("scoped_set_space_banner", { spaceId, ...write }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedClearSpaceBanner(spaceId: string): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_clear_space_banner", { spaceId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedSpaceBannerImage(spaceId: string): Promise<ScopedCoverImageResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_space_banner_image", { spaceId }).then(
    parseScopedSpaceAvatarImageResponse,
  );
}

export async function scopedFetchSpaceBanner(spaceId: string): Promise<ScopedFetchCoverResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_fetch_space_banner", { spaceId }).then(
    parseScopedFetchSpaceAvatarResponse,
  );
}

export async function scopedSetChannelCover(
  spaceId: string,
  channelId: string,
  write: ScopedCoverWrite,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertWrite(write);
  return invoke<unknown>("scoped_set_channel_cover", { spaceId, channelId, ...write }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedClearChannelCover(
  spaceId: string,
  channelId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_clear_channel_cover", { spaceId, channelId }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedChannelCoverImage(
  spaceId: string,
  channelId: string,
): Promise<ScopedCoverImageResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_channel_cover_image", { spaceId, channelId }).then(
    parseScopedSpaceAvatarImageResponse,
  );
}

export async function scopedFetchChannelCover(
  spaceId: string,
  channelId: string,
): Promise<ScopedFetchCoverResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  return invoke<unknown>("scoped_fetch_channel_cover", { spaceId, channelId }).then(
    parseScopedFetchSpaceAvatarResponse,
  );
}
