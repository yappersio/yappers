// Fetch action for what the local account may do in one channel (7f): its
// effective permissions there and the channel's permission overrides, cached
// beside the other scoped queries. A role, membership or override change
// publishes the Space's own scope (`scopedSpaceInvalidation.ts` refetches
// every cached entry of that Space); a message publishes only its channel's,
// which changes none of this, so the channel scope does not refetch it. Same
// shape as `scopedSpaceQueries.ts`'s own fetches: a request generation
// captured first, an in-flight marker written synchronously, and the result
// written only while nothing newer claimed the key.

import { scopedChannelPermissions } from "../../bridge/scopedChannelPermissionsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import {
  coalesceLoad,
  isLatestGeneration,
  nextRequestGeneration,
  scopedChannelPermissionsKey,
} from "./scopedSpaceQueryRuntime";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Coalesced: a Space event that finds the entry loading asks for one trailing load, not a pile. */
export function fetchScopedChannelPermissions(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<void> {
  return coalesceLoad(store, scopedChannelPermissionsKey(spaceId, channelId), () =>
    fetchChannelPermissionsOnce(store, spaceId, channelId),
  );
}

async function fetchChannelPermissionsOnce(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<void> {
  const key = scopedChannelPermissionsKey(spaceId, channelId);
  const generation = nextRequestGeneration();
  const current = store.getState().entries[key];
  const permissions = current?.kind === "channelPermissions" ? current.permissions : null;
  store.getState().replace(key, {
    kind: "channelPermissions",
    spaceId,
    channelId,
    status: permissions !== null ? "refreshing" : "loading",
    permissions,
    requestGeneration: generation,
    errorCode: null,
  });
  try {
    const response = await scopedChannelPermissions(spaceId, channelId);
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channelPermissions",
      spaceId,
      channelId,
      status: "ready",
      permissions: response,
      requestGeneration: generation,
      errorCode: null,
    });
  } catch (error) {
    if (!isLatestGeneration(store, key, generation)) return;
    store.getState().replace(key, {
      kind: "channelPermissions",
      spaceId,
      channelId,
      status: "error",
      permissions,
      requestGeneration: generation,
      errorCode: commandErrorCode(error),
    });
  }
}

/** Refetches every cached channel entry of the Space: what a role, a membership or an override changes. */
export function refreshCachedScopedChannelPermissions(
  store: ScopedSpaceQueryStore,
  spaceId: string,
): void {
  for (const entry of Object.values(store.getState().entries)) {
    if (entry.kind === "channelPermissions" && entry.spaceId === spaceId) {
      void fetchScopedChannelPermissions(store, spaceId, entry.channelId);
    }
  }
}
