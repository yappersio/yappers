import { useStore } from "zustand";

import { BoundedLruCache } from "../../shared/cache/boundedLruCache";
import { scopedMembersKey, scopedRolesKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedSpaceQueryState } from "../scopedSpaces/scopedSpaceQueryStore";

import { staffAccountIds } from "./reportPermissions";

const NO_STAFF: ReadonlySet<string> = new Set();

/** The accounts of the Space's loaded members that hold report moderation; none until both lists are read. */
export function reportStaffOf(state: ScopedSpaceQueryState, spaceId: string): ReadonlySet<string> {
  const members = state.entries[scopedMembersKey(spaceId)];
  const roles = state.entries[scopedRolesKey(spaceId)];
  if (members?.kind !== "members" || roles?.kind !== "roles") return NO_STAFF;
  return staffAccountIds(members.members, roles.roles);
}

function sameStaff(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left === right) return true;
  if (left.size !== right.size) return false;
  for (const accountId of left) if (!right.has(accountId)) return false;
  return true;
}

export const MAX_REPORT_STAFF_CACHE_ENTRIES = 64;
export const MAX_REPORT_STAFF_CACHE_BYTES = 2 * 1024 * 1024;

/**
 * F1: the last derived staff set of each Space, kept while who moderates reports stays the same.
 * Only the derived ids are cached (never the member or role query entries), bounded by entries
 * and approximate bytes: a member list that changes without touching moderators still keeps the
 * same set object, so message rows do not re-render.
 */
const staffBySpace = new BoundedLruCache<ReadonlySet<string>>({
  maxEntries: MAX_REPORT_STAFF_CACHE_ENTRIES,
  maxBytes: MAX_REPORT_STAFF_CACHE_BYTES,
  sizeOf: (staff) => staff.size * 160,
});

/**
 * The store selector behind `useReportStaff`: the same set object while who moderates reports
 * stays the same, even when the member list is read again.
 */
export function reportStaffSelector(state: ScopedSpaceQueryState, spaceId: string): ReadonlySet<string> {
  const staff = reportStaffOf(state, spaceId);
  const cached = staffBySpace.get(spaceId);
  if (cached !== undefined && sameStaff(cached, staff)) return cached;
  staffBySpace.set(spaceId, staff);
  return staff;
}

/**
 * Which accounts of the Space cannot be reported (0.0.1 test #49), following the member and role
 * lists as they load and change. The set is the same object until who moderates reports changes,
 * so a row that asks does not re-render for anything else.
 */
export function useReportStaff(spaceId: string): ReadonlySet<string> {
  return useStore(scopedSpaceQueryStore, (state) => reportStaffSelector(state, spaceId));
}
