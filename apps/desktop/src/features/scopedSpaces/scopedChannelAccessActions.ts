// Mutation orchestration for a channel's access list (ADR 0055 plan slice
// S36c). Each action calls its one bridge command, then re-runs the
// already-tested store fetch for exactly the cached entries that write
// changes -- `scopedRoleActions.ts`'s own "call the bridge, then refetch"
// rule, so nothing here writes a grant by hand and nothing renders as done
// before the backend confirms it. The backend's own `space`/`spaceChannel`
// invalidation scopes refetch the same entries again once they arrive
// (`scopedSpaceInvalidation.ts`), and carry a grant another device made.
//
// A grant or revocation changes the channel's access list and, for a grant
// to everyone or its revocation, whether the channel is private -- a row of
// the Space's channel list.

import {
  scopedGrantChannelAccess,
  scopedReplaceChannelAccess,
  scopedRevokeChannelAccess,
  type ScopedChannelGrantee,
  type ScopedChannelMode,
  type ScopedHistoryPolicy,
} from "../../bridge/scopedChannelAccessBridge";
import { commandErrorCode } from "../../bridge/scopedValidation";

import type { ScopedActionResult } from "./scopedSpaceActions";
import { fetchScopedChannelAccess, fetchScopedSpaceChannels } from "./scopedSpaceQueries";
import type { ScopedSpaceQueryStore } from "./scopedSpaceQueryStore";

export async function grantScopedChannelAccessAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  grantee: ScopedChannelGrantee,
  mode: ScopedChannelMode,
  history: ScopedHistoryPolicy | null,
  replaceGrantId?: string,
): Promise<ScopedActionResult> {
  try {
    if (replaceGrantId !== undefined) await scopedReplaceChannelAccess(spaceId, channelId, replaceGrantId, mode, history);
    else await scopedGrantChannelAccess(spaceId, channelId, grantee, mode, history);
    await Promise.all([
      fetchScopedChannelAccess(store, spaceId, channelId),
      fetchScopedSpaceChannels(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}

export async function revokeScopedChannelAccessAction(
  store: ScopedSpaceQueryStore,
  spaceId: string,
  channelId: string,
  grantId: string,
): Promise<ScopedActionResult> {
  try {
    await scopedRevokeChannelAccess(spaceId, channelId, grantId);
    await Promise.all([
      fetchScopedChannelAccess(store, spaceId, channelId),
      fetchScopedSpaceChannels(store, spaceId),
    ]);
    return { ok: true };
  } catch (error) {
    return { ok: false, errorCode: commandErrorCode(error) };
  }
}
