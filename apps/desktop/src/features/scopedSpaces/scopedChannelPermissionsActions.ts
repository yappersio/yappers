// Mutation orchestration for a channel's permission overrides (7f). The one
// action calls its bridge command, then re-runs the already-tested store fetch
// for the channel -- `scopedChannelAccessActions.ts`'s own "call the bridge,
// then refetch" rule, so nothing writes an override by hand and nothing
// renders as done before the backend confirms it. The backend's own `space`
// invalidation refetches the same entry again once it arrives
// (`scopedSpaceInvalidation.ts`), and carries an override another device made.

import {
  scopedSetChannelPermissionOverride,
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
