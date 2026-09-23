// Shell-level read of the scoped Space list (plan slice S7b2e cutover):
// mirrors the role `features/spaces/useSpaceListOwner.ts` played for the
// legacy list so `DesktopShell` can pass real Space entities to the Dock
// (pinned/entity targets, and Dock-layout authoritative-id reconciliation)
// regardless of which route is mounted. Activates the scoped query store's
// account namespace and triggers its own fetch on account activation, but
// does not take over `useScopedSpacesInvalidationOwner`: that subscription
// stays owned by `ScopedSpacesRoute` alone (that hook's own "one owner per
// mounted route" contract), so the list this hook exposes is current as of
// the last fetch here or the last time the Spaces route itself was mounted
// -- not live-subscribed to invalidation while the user is elsewhere.
import { useEffect, useMemo } from "react";

import type { ScopedSpaceSummary } from "../../bridge/scopedSpacesBridge";

import { fetchScopedSpaceList } from "./scopedSpaceQueries";
import { SCOPED_SPACE_LIST_KEY } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, useScopedSpaceQuery } from "./scopedSpaceQueryStore";

// Stable while the list is loading, so memos keyed on `spaces` hold.
const NO_SPACES: readonly ScopedSpaceSummary[] = [];

export function useScopedSpaceListOwner(accountId: string): {
  spaces: readonly ScopedSpaceSummary[];
  authoritativeIds: readonly string[] | null;
} {
  useEffect(() => {
    scopedSpaceQueryStore.getState().activateAccount(accountId);
    void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId]);

  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const spaces = entry?.kind === "spaceList" ? entry.spaces : NO_SPACES;

  return useMemo(
    () => ({
      spaces,
      authoritativeIds:
        entry?.kind === "spaceList" && entry.status === "ready"
          ? spaces.map((space) => space.spaceId)
          : null,
    }),
    [entry, spaces],
  );
}
