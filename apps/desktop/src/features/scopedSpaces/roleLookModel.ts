// What a member's name shows in a Space (test round 1, T10): the colour and
// badge of its top roles, the role the badge comes from (its tooltip names
// it), and the hoisted role that groups it in the member list. Pure: the
// resolution rule is the bridge's (`scopedMemberRoleLook`, Discord's), this
// only adds the badge's role name and an index over a member list.

import {
  scopedMemberRoleLook,
  type ScopedMemberRoleLook,
  type ScopedRoleSummary,
} from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import type { LookId } from "../../shared/theme/experiences";

import { readableRoleColor } from "./roleColor";

export interface ResolvedMemberLook extends ScopedMemberRoleLook {
  /** The role the badge comes from, which the badge's tooltip names; `null` without a badge. */
  badgeRoleName: string | null;
}

/** A member without a role, or whose roles are not loaded: nothing to draw, no group. */
export const PLAIN_MEMBER_LOOK: ResolvedMemberLook = {
  color: null,
  badge: null,
  badgeRoleName: null,
  hoistRoleId: null,
};

/**
 * `roleIds` (a member's roles in the Space's role order) against `roles`:
 * the colour of the first role with one, the badge of the first with one
 * (and that role's name) and the first hoisted role. A role id `roles` does
 * not list is passed over, so a role deleted since the member row was read,
 * or not loaded yet, changes nothing.
 */
export function resolveMemberLook(
  roleIds: readonly string[],
  roles: readonly ScopedRoleSummary[],
): ResolvedMemberLook {
  const look = scopedMemberRoleLook(roleIds, roles);
  if (look.color === null && look.badge === null && look.hoistRoleId === null) {
    return PLAIN_MEMBER_LOOK;
  }
  let badgeRoleName: string | null = null;
  if (look.badge !== null) {
    for (const roleId of roleIds) {
      const role = roles.find((candidate) => candidate.roleId === roleId);
      if (role !== undefined && role.badge === look.badge) {
        badgeRoleName = role.name;
        break;
      }
    }
  }
  return { ...look, badgeRoleName };
}

/**
 * The looks of the members who have a colour or a badge, by account id: the
 * lookup the deep rows of a Space (voice participants, search results)
 * share. Nothing until both lists are loaded.
 */
export function memberLookIndex(
  members: readonly ScopedSpaceMember[] | null,
  roles: readonly ScopedRoleSummary[] | null,
): ReadonlyMap<string, ResolvedMemberLook> {
  const index = new Map<string, ResolvedMemberLook>();
  if (members === null || roles === null) return index;
  for (const member of members) {
    const look = resolveMemberLook(member.roleIds, roles);
    if (look.color !== null || look.badge !== null) index.set(member.accountId, look);
  }
  return index;
}

/** What a name draws with its role look, in the look on screen. */
export interface NameLookDraw {
  /** The CSS colour to draw the name in, moved to read in the look on screen; `undefined` for the default. */
  color: string | undefined;
  /** The badge's icon and the role it belongs to (the badge's name), or `null` for none. */
  badge: { icon: string; roleName: string } | null;
}

/**
 * How a name with role look `look` (`undefined` for one without) is drawn in `screen`: the role's
 * colour made readable there (`readableRoleColor`) and the badge with the role it names. One rule
 * for every surface that draws a name.
 */
export function nameLookFor(look: ResolvedMemberLook | undefined, screen: LookId,
  backgrounds?: readonly string[]): NameLookDraw {
  if (look === undefined) return { color: undefined, badge: null };
  return {
    color: look.color === null ? undefined : readableRoleColor(look.color, screen, backgrounds),
    badge:
      look.badge !== null && look.badgeRoleName !== null
        ? { icon: look.badge, roleName: look.badgeRoleName }
        : null,
  };
}
