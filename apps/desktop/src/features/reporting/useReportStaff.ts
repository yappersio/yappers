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

/**
 * Which accounts of the Space cannot be reported (0.0.1 test #49), following the member and role
 * lists as they load and change. The set is the same object until one of them does, so a row that
 * asks does not re-render for anything else.
 */
export function useReportStaff(spaceId: string): ReadonlySet<string> {
  return useStore(scopedSpaceQueryStore, (state) => reportStaffOf(state, spaceId));
}
