// Shell-level read of the scoped Space list (plan slice S7b2e cutover):
// mirrors the role `features/spaces/useSpaceListOwner.ts` played for the
// legacy list so `DesktopShell` can pass real Space entities to the Dock
// (pinned/entity targets, and Dock-layout authoritative-id reconciliation)
// regardless of which route is mounted. Activates the scoped query store's
// account namespace and triggers its own fetch on account activation, but
// does not take over `useScopedSpacesInvalidationOwner`: `DesktopShell`
// mounts that beside this hook (plan slice T5), and it is what keeps the list
// this hook exposes current on every route.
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
  }, [accountId]);

  const entry = useScopedSpaceQuery(accountId, SCOPED_SPACE_LIST_KEY);
  const missing = entry === null;
  useEffect(() => {
    if (missing) void fetchScopedSpaceList(scopedSpaceQueryStore);
  }, [accountId, missing]);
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
