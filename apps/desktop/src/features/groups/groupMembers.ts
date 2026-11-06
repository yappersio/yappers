import { useStore } from "zustand";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { scopedMembersKey } from "../scopedSpaces/scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore, type ScopedSpaceQueryState } from "../scopedSpaces/scopedSpaceQueryStore";

const NONE: readonly ScopedSpaceMember[] = [];
/** The longest member-names fallback a group without a name of its own shows, ellipsis included. */
export const MEMBER_NAMES_MAX = 20;

/** The members this device already holds for a group (its page loaded them); never a read of its own. */
export function loadedGroupMembers(state: ScopedSpaceQueryState, accountId: string, groupId: string): readonly ScopedSpaceMember[] {
  const entry = state.accountId === accountId ? state.entries[scopedMembersKey(groupId)] : undefined;
  return entry?.kind === "members" ? entry.members : NONE;
}

export function useLoadedGroupMembers(accountId: string, groupId: string): readonly ScopedSpaceMember[] {
  return useStore(scopedSpaceQueryStore, state => loadedGroupMembers(state, accountId, groupId));
}

/**
 * A group without a name of its own goes by its other members' names, in the held member order,
 * joined with ", " and cut to `MEMBER_NAMES_MAX` characters with an ellipsis; members without a
 * known name are left out, so no id ever shows. Null when no name is known.
 */
export function memberNamesLabel(members: readonly ScopedSpaceMember[], nameOf: (member: ScopedSpaceMember) => string | null): string | null {
  const names: string[] = [];
  for (const member of members) {
    if (member.isLocal) continue;
    const name = nameOf(member)?.trim();
    if (name) names.push(name);
    if (names.join(", ").length > MEMBER_NAMES_MAX) break;
  }
  if (names.length === 0) return null;
  const label = [...names.join(", ")];
  return label.length <= MEMBER_NAMES_MAX ? label.join("") : `${label.slice(0, MEMBER_NAMES_MAX - 1).join("").trimEnd()}\u2026`;
}

/** What a group's avatar stack shows: up to three slots, the last one "+N" when more people are in it. */
export interface GroupStack { members: readonly ScopedSpaceMember[]; more: number; }

/**
 * The other members first -- those with a known name before the rest -- then this account: up to
 * three avatars, or two and a "+N" slot for everyone the avatars leave out. `count` is the group's
 * own member count; a partly held list counts the rest in "+N" too.
 */
export function groupStack(members: readonly ScopedSpaceMember[], count: number, named: (member: ScopedSpaceMember) => boolean): GroupStack {
  const others = members.filter(m => !m.isLocal);
  const ordered = [...others.filter(named), ...others.filter(m => !named(m)), ...members.filter(m => m.isLocal)];
  const total = Math.max(count, ordered.length);
  if (total <= 3 && ordered.length >= total) return { members: ordered.slice(0, total), more: 0 };
  const shown = ordered.slice(0, 2);
  return { members: shown, more: total - shown.length };
}
