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
//
// A departure says why (test round 1, T29a): the owner's own Space can only
// have gone because the owner deleted it -- on this device or another, since
// the owner cannot leave -- and a member's because its owner deleted it when
// this session learned so (`scopedDeletedSpaces.ts`); anything else is a leave,
// a kick or a ban.

import type { ScopedQueryEntry } from "./scopedSpaceQueryStore";

/** The open Space as the last settled Space list showed it. */
export interface ScopedListedSpace {
  spaceId: string;
  name: string;
  isOwner: boolean;
}

/** Why a Space left the list: this account's own doing or a kick (`left`), the account's own deletion of it (`deleted`), or its owner's (`deletedByOwner`). */
export type ScopedDepartureReason = "left" | "deleted" | "deletedByOwner";

export type ScopedDepartureCheck =
  | { kind: "listed"; space: ScopedListedSpace }
  | { kind: "departed"; name: string; reason: ScopedDepartureReason }
  | { kind: "unchanged" };

export function checkScopedSpaceDeparture(
  listEntry: ScopedQueryEntry | null,
  activeSpaceId: string,
  lastListed: ScopedListedSpace | null,
  wasDeleted: (spaceId: string) => boolean,
): ScopedDepartureCheck {
  if (listEntry?.kind !== "spaceList" || listEntry.status !== "ready") {
    return { kind: "unchanged" };
  }
  const listed = listEntry.spaces.find((space) => space.spaceId === activeSpaceId);
  if (listed !== undefined) {
    return {
      kind: "listed",
      space: { spaceId: listed.spaceId, name: listed.name, isOwner: listed.isOwner },
    };
  }
  if (lastListed?.spaceId === activeSpaceId) {
    const reason: ScopedDepartureReason = lastListed.isOwner
      ? "deleted"
      : wasDeleted(activeSpaceId)
        ? "deletedByOwner"
        : "left";
    return { kind: "departed", name: lastListed.name, reason };
  }
  return { kind: "unchanged" };
}
