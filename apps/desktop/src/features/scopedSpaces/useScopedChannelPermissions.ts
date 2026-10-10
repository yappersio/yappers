// One channel's permissions for the controls that depend on them, outside the
// Space scene (which reads the shown channel's entry itself, beside the rest of
// its queries): the entry's retained answer, `null` until the backend has
// stated one, and the fetch on mount (7f).

import { useEffect } from "react";

import type { ScopedChannelPermissions } from "../../bridge/scopedChannelPermissionsBridge";

import { fetchScopedChannelPermissions } from "./scopedChannelPermissionsQuery";
import { scopedChannelPermissionsKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

export function useScopedChannelPermissions(
  accountId: string,
  spaceId: string,
  channelId: string,
): ScopedChannelPermissions | null {
  const entry = useScopedSpaceQuery(accountId, scopedChannelPermissionsKey(spaceId, channelId));
  useEffect(() => {
    void fetchScopedChannelPermissions(scopedSpaceQueryStore, spaceId, channelId);
  }, [channelId, spaceId]);
  return entry?.kind === "channelPermissions" ? entry.permissions : null;
}
