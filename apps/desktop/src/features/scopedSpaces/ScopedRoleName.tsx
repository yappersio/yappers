import "./roleLook.css";

import { createContext, useContext, useMemo, type CSSProperties, type ReactNode } from "react";
import { useStore } from "zustand";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { appliedAppearanceStore } from "../../shared/theme/applyAppearance";
import { userTextLang } from "../../shared/theme/userTextLang";
import { GameIcon } from "../../shared/ui/icons/game/GameIcon";
import { useGameIconStatus } from "../../shared/ui/icons/game/GameIconWithFallback";
import { HubTooltip } from "../../shared/ui/primitive/HubTooltip";

import { readableRoleColor } from "./roleColor";
import { memberLookIndex, nameLookFor, type ResolvedMemberLook } from "./roleLookModel";
import { scopedMembersKey, scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { useScopedSpaceQuery } from "./scopedSpaceQueryStore";

// How a name wears its role (test round 1, T10): the colour it is drawn in and the badge beside
// it. The colour is the role's own, moved just far enough to read in the look on screen
// (`readableRoleColor`); the badge is the role's icon in that colour, and its tooltip names the
// role it belongs to. Nothing here decides who has which role -- that is `roleLookModel.ts`.

/** The colour a name is drawn in when its role has `color`, in the look on screen; `undefined` for none. */
export function useRoleColor(color: number | null): string | undefined {
  const look = useStore(appliedAppearanceStore, (state) => state.effective.look);
  return color === null ? undefined : readableRoleColor(color, look);
}

/** The inline style that draws a name in `color`; `undefined` for the default colour. */
export function roleNameStyle(color: string | undefined): CSSProperties | undefined {
  return color === undefined ? undefined : { color };
}

/**
 * A role's badge beside a name: the icon in the name's `color`, named by the role it belongs to in
 * a tooltip and to assistive technology. An icon the library does not have (a role from a newer
 * set) draws nothing at all, and the icon's place is held while the library loads. `decorative`
 * drops the name and the tooltip, for a badge that stands right beside its role's name.
 */
export function ScopedRoleBadge({
  badge,
  roleName,
  color,
  size = 14,
  decorative = false,
}: {
  badge: string;
  roleName: string;
  color?: string;
  size?: number;
  decorative?: boolean;
}) {
  const status = useGameIconStatus(badge);
  if (status === "unknown") return null;
  const mark = (
    <span
      data-scope="role-badge"
      data-part="root"
      role={decorative ? undefined : "img"}
      aria-label={decorative ? undefined : roleName}
      aria-hidden={decorative ? true : undefined}
      style={roleNameStyle(color)}
      className="hub-has-scope hub-scope-role-badge hub-has-part hub-part-root"
    >
      <GameIcon id={badge} size={size} />
    </span>
  );
  return decorative ? mark : <HubTooltip content={roleName}>{mark}</HubTooltip>;
}

/** A role by name: its badge, then its name in its colour (the role list, the roles a member can hold). */
export function ScopedRoleLabel({ role }: { role: Pick<ScopedRoleSummary, "name" | "color" | "badge"> }) {
  const color = useRoleColor(role.color);
  return (
    <span data-scope="role-label" data-part="root"
      className="hub-has-scope hub-scope-role-label hub-has-part hub-part-root"
    >
      {role.badge !== null && (
        <ScopedRoleBadge badge={role.badge} roleName={role.name} color={color} decorative />
      )}
      <span
        data-scope="role-label"
        data-part="name"
        lang={userTextLang(role.name)}
        style={roleNameStyle(color)}
        className="hub-has-scope hub-scope-role-label hub-has-part hub-part-name"
      >
        {role.name}
      </span>
    </span>
  );
}

const NO_LOOKS: ReadonlyMap<string, ResolvedMemberLook> = new Map();

/** The looks of a Space's members with a colour or a badge, by account id (`memberLookIndex`). */
const MemberLooksContext = createContext<ReadonlyMap<string, ResolvedMemberLook>>(NO_LOOKS);

/**
 * Hands everything a Space scene draws the looks of its members' names -- the voice participants
 * in the channel list and on the stage, the rows of a search or the pinned list -- so those rows
 * need no member or role list of their own. The lists are the Space's cached ones, which every
 * change of a role or an assignment refetches; until both are loaded nobody has a look.
 */
export function ScopedMemberLooksProvider({
  accountId,
  spaceId,
  children,
}: {
  accountId: string;
  spaceId: string;
  children: ReactNode;
}) {
  const membersEntry = useScopedSpaceQuery(accountId, scopedMembersKey(spaceId));
  const rolesEntry = useScopedSpaceQuery(accountId, scopedRolesKey(spaceId));
  const members = membersEntry?.kind === "members" ? membersEntry.members : null;
  const roles = rolesEntry?.kind === "roles" ? rolesEntry.roles : null;
  const looks = useMemo(() => memberLookIndex(members, roles), [members, roles]);
  return <MemberLooksContext.Provider value={looks}>{children}</MemberLooksContext.Provider>;
}

/** What draws one account's name in its role look: an inline style for the name and the badge to put beside it. */
export interface NameLook {
  style: CSSProperties | undefined;
  badge: ReactNode;
}

const PLAIN_NAME: NameLook = { style: undefined, badge: null };

/** `accountId`'s name look in the Space the caller sits in; plain for anyone without a colour or a badge. */
export function useNameLook(accountId: string): NameLook {
  const look = useContext(MemberLooksContext).get(accountId);
  const screen = useStore(appliedAppearanceStore, (state) => state.effective.look);
  return useMemo(() => {
    if (look === undefined) return PLAIN_NAME;
    const { color, badge } = nameLookFor(look, screen);
    return {
      style: roleNameStyle(color),
      badge:
        badge === null ? null : (
          <ScopedRoleBadge badge={badge.icon} roleName={badge.roleName} color={color} />
        ),
    };
  }, [look, screen]);
}
