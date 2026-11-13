import { useStore } from "zustand";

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

/**
 * F1: the last staff set of each Space, kept while its contents stay the same. A member list that
 * changes in a way that does not touch who moderates reports keeps this object, so the message
 * rows that ask (one each) do not re-render for it.
 */
const staffBySpace = new Map<string, { members: unknown; roles: unknown; staff: ReadonlySet<string> }>();

/**
 * The store selector behind `useReportStaff`: the same set object while who moderates reports
 * stays the same, even when the member list is read again.
 */
export function reportStaffSelector(state: ScopedSpaceQueryState, spaceId: string): ReadonlySet<string> {
  const members = state.entries[scopedMembersKey(spaceId)];
  const roles = state.entries[scopedRolesKey(spaceId)];
  const cached = staffBySpace.get(spaceId);
  if (cached !== undefined && cached.members === members && cached.roles === roles) return cached.staff;
  const staff = reportStaffOf(state, spaceId);
  if (cached !== undefined && sameStaff(cached.staff, staff)) {
    staffBySpace.set(spaceId, { members, roles, staff: cached.staff });
    return cached.staff;
  }
  staffBySpace.set(spaceId, { members, roles, staff });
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
