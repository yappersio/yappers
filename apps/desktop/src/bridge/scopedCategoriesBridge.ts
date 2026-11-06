// Scoped-protocol bridge: categories, channel ordering and message search
// (ADR 0055 plan slice S7b2a). Mirrors five of the sixteen `scoped_*` Tauri
// commands registered from `src-tauri/src/scoped_settings_commands.rs`
// whose own state methods live in `src-tauri/src/state/scoped_space_settings.rs`
// (S7b1b): `scoped_create_category`, `scoped_rename_category`,
// `scoped_archive_category`, `scoped_move_channel`, `scoped_search_messages`.
// The Space avatar and join-policy/approval commands from that same Rust
// file are their own sibling bridge modules
// (`scopedAvatarBridge.ts`/`scopedJoinBridge.ts`), matching this file's own
// narrower scope.
//
// Every response is flat and carries no room revision -- the scoped
// protocol has none, see `state/scoped_spaces.rs`'s own doc.

import { invoke } from "@tauri-apps/api/core";

import { parseScopedMessageArray, type ScopedMessage } from "./scopedMessageDto";
import {
  assertOptionalScopedCursor,
  assertOptionalScopedId,
  assertScopedCursor,
  assertScopedId,
  assertBoolean,
  exactKeys,
  parseScopedOperationResponse,
  record,
  type ScopedOperationResponse,
} from "./scopedValidation";

export interface ScopedCreateCategoryResponse {
  categoryId: string;
}

export interface ScopedMessageSearchResponse {
  results: ScopedMessage[];
  nextCursor: string | null;
}

export type { ScopedOperationResponse };

function parseScopedCreateCategoryResponse(value: unknown): ScopedCreateCategoryResponse {
  const response = record(value, "Scoped create category response");
  exactKeys(response, ["categoryId"], "Scoped create category response");
  assertScopedId(response.categoryId, "categoryId");
  return { categoryId: response.categoryId };
}

function parseScopedMessageSearchResponse(value: unknown): ScopedMessageSearchResponse {
  const response = record(value, "Scoped message search response");
  exactKeys(response, ["results", "nextCursor"], "Scoped message search response");
  const results = parseScopedMessageArray(response.results, "Scoped message search results");
  if (response.nextCursor !== null) {
    assertScopedCursor(response.nextCursor, "nextCursor");
  }
  return { results, nextCursor: response.nextCursor as string | null };
}

export async function scopedCreateCategory(
  spaceId: string,
  name: string,
): Promise<ScopedCreateCategoryResponse> {
  assertScopedId(spaceId, "spaceId");
  return invoke<unknown>("scoped_create_category", { spaceId, name }).then(
    parseScopedCreateCategoryResponse,
  );
}

export async function scopedRenameCategory(
  spaceId: string,
  categoryId: string,
  name: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(categoryId, "categoryId");
  return invoke<unknown>("scoped_rename_category", { spaceId, categoryId, name }).then(
    parseScopedOperationResponse,
  );
}

export async function scopedArchiveCategory(
  spaceId: string,
  categoryId: string,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(categoryId, "categoryId");
  return invoke<unknown>("scoped_archive_category", { spaceId, categoryId }).then(
    parseScopedOperationResponse,
  );
}

/** `categoryId` is the channel's new bucket (`null` clears it back to uncategorised); `afterChannelId`/`beforeChannelId` name its new neighbours in that bucket -- see `ScopedChannelNeighbors`'s own doc in `state/scoped_space_settings.rs`. */
export async function scopedMoveChannel(
  spaceId: string,
  channelId: string,
  categoryId: string | null,
  afterChannelId: string | null,
  beforeChannelId: string | null,
): Promise<ScopedOperationResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedId(categoryId, "categoryId");
  assertOptionalScopedId(afterChannelId, "afterChannelId");
  assertOptionalScopedId(beforeChannelId, "beforeChannelId");
  return invoke<unknown>("scoped_move_channel", {
    spaceId,
    channelId,
    categoryId,
    afterChannelId,
    beforeChannelId,
  }).then(parseScopedOperationResponse);
}

/**
 * `scopedMoveChannel` into `categoryId`, and in the same batch the channel follows that category's
 * permissions when the local account holds `manage_roles` (0.0.1 test #39); without it, the move
 * alone. `categoryId` is a category here, never `null`. `synced` is false when the sync was
 * not made -- no `manage_roles`, or the Space's rules refused it (the creator lacks a bit the
 * category allows) -- while the move itself went through.
 */
export async function scopedMoveChannelAndSync(
  spaceId: string,
  channelId: string,
  categoryId: string,
  afterChannelId: string | null,
  beforeChannelId: string | null,
): Promise<ScopedMoveAndSyncResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertScopedId(categoryId, "categoryId");
  assertOptionalScopedId(afterChannelId, "afterChannelId");
  assertOptionalScopedId(beforeChannelId, "beforeChannelId");
  return invoke<unknown>("scoped_move_channel_and_sync", {
    spaceId,
    channelId,
    categoryId,
    afterChannelId,
    beforeChannelId,
  }).then((value) => {
    const response = record(value, "Scoped move-and-sync response");
    exactKeys(response, ["operationId", "synced"], "Scoped move-and-sync response");
    assertScopedId(response.operationId, "operationId");
    assertBoolean(response.synced, "Scoped move-and-sync synced");
    return { operationId: response.operationId, synced: response.synced };
  });
}

export interface ScopedMoveAndSyncResponse {
  operationId: string;
  synced: boolean;
}

export async function scopedSearchMessages(
  spaceId: string,
  channelId: string,
  query: string,
  cursor: string | null,
  limit: number,
): Promise<ScopedMessageSearchResponse> {
  assertScopedId(spaceId, "spaceId");
  assertScopedId(channelId, "channelId");
  assertOptionalScopedCursor(cursor, "cursor");
  return invoke<unknown>("scoped_search_messages", {
    spaceId,
    channelId,
    query,
    cursor,
    limit,
  }).then(parseScopedMessageSearchResponse);
}
