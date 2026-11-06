// Mutation orchestration for a channel's or a category's permission overrides (7f; categories and
// "sync with category", 0.0.1 test #39). Each action calls its bridge command, then re-runs the already-tested store fetch
// for the channel -- `scopedChannelAccessActions.ts`'s own "call the bridge,
// then refetch" rule, so nothing writes an override by hand and nothing
// renders as done before the backend confirms it. The backend's own `space`
// invalidation refetches the same entry again once it arrives
// (`scopedSpaceInvalidation.ts`), and carries an override another device made.

import {
  scopedKeepOwnChannelPermissions,
  scopedSetCategoryPermissionOverride,
  scopedSetChannelPermissionOverride,
  scopedSyncChannelPermissions,
  type ScopedPermission,
  type ScopedPermissionTarget,
} from "../../bridge/scopedChannelPermissionsBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import type { ScopedActionResult } from "./scopedSpaceActions";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** Replaces `target`'s whole override of the channel; both lists empty clears it. */
export async function setScopedChannelPermissionOverrideAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  target: ScopedPermissionTarget,
  allow: readonly ScopedPermission[],
  deny: readonly ScopedPermission[],
): Promise<ScopedActionResult> {
  try {
    await scopedSetChannelPermissionOverride(spaceId, channelId, target, allow, deny);
    await fetchScopedChannelPermissions(store, spaceId, channelId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/**
 * Clears the channel's own overrides so it inherits its category's again. The channel's entry is
 * read again here; the backend's `space` invalidation does the same for the others.
 */
export async function syncScopedChannelPermissionsAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedSyncChannelPermissions(spaceId, channelId);
    await fetchScopedChannelPermissions(store, spaceId, channelId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Makes what applies to the channel now its own overrides, so it follows no category any more. */
export async function keepOwnScopedChannelPermissionsAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedKeepOwnChannelPermissions(spaceId, channelId);
    await fetchScopedChannelPermissions(store, spaceId, channelId);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

/** Replaces `target`'s whole override of the category; both lists empty clears it. */
export async function setScopedCategoryPermissionOverrideAction(
  spaceId: string,
  categoryId: string,
  target: ScopedPermissionTarget,
  allow: readonly ScopedPermission[],
  deny: readonly ScopedPermission[],
): Promise<ScopedActionResult> {
  try {
    await scopedSetCategoryPermissionOverride(spaceId, categoryId, target, allow, deny);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
