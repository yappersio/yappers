// Tells the scoped Space route when its open Space has left this account's
// Space list (ADR 0055 plan slice S36a): the local account left it, or its
// kick or ban arrived from another device. Pure, so the route's own effect
// stays a thin caller and the rule is testable without rendering.
//
// Only a settled ("ready") Space list decides anything -- a loading,
// refreshing or failed one says nothing new about membership. The route
// remembers the open Space once a settled list shows it; a later settled list
// without it is a departure. A Space no settled list has shown during this
// visit -- a stale link, or one this device never joined -- is no departure,
// and keeps whatever its own panes show.

import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/** The open Space as the last settled Space list showed it. */
export interface ScopedListedSpace {
  spaceId: string;
  name: string;
}

export type ScopedDepartureCheck =
  | { kind: "listed"; space: ScopedListedSpace }
  | { kind: "departed"; name: string }
  | { kind: "unchanged" };

export function checkScopedSpaceDeparture(
  listEntry: ScopedQueryEntry | null,
  activeSpaceId: string,
  lastListed: ScopedListedSpace | null,
): ScopedDepartureCheck {
  if (listEntry?.kind !== "spaceList" || listEntry.status !== "ready") {
    return { kind: "unchanged" };
  }
  const listed = listEntry.spaces.find((space) => space.spaceId === activeSpaceId);
  if (listed !== undefined) {
    return { kind: "listed", space: { spaceId: listed.spaceId, name: listed.name } };
  }
  if (lastListed?.spaceId === activeSpaceId) {
    return { kind: "departed", name: lastListed.name };
  }
  return { kind: "unchanged" };
}
