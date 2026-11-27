import { describe, expect, it } from "vitest";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { LOOK_IDS } from "../../shared/theme/experiences";
import { BUILT_IN_THEMES } from "../../shared/theme/builtInThemes";
import { parseColor, contrastRatio } from "../../shared/theme/contrastPairs";

import { readableRoleColor, roleSurfacesForTheme } from "./roleColor";
import { PLAIN_MEMBER_LOOK, memberLookIndex, nameLookFor, resolveMemberLook } from "./roleLookModel";

const ADMINS = "a".repeat(64);
const MODS = "b".repeat(64);
const CREW = "c".repeat(64);
const GONE = "d".repeat(64);

function role(roleId: string, name: string, look: Partial<ScopedRoleSummary> = {}): ScopedRoleSummary {
  return { roleId, name, permissions: [], color: null, badge: null, hoist: false, memberCount: 1, ...look };
}

function member(accountId: string, roleIds: string[]): ScopedSpaceMember {
  return {
    accountId,
    isOwner: false,
    isLocal: false,
    displayName: null,
    membershipOperationId: "e".repeat(64),
    isAdmin: false,
    roleIds,
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
  };
}

/** Top role first, as the Space lists them. */
const ROLES = [
  role(ADMINS, "Keepers", { badge: "crown" }),
  role(MODS, "Moderators", { color: 0x3498db, badge: "crossed-swords", hoist: true }),
  role(CREW, "Crew", { color: 0xe74c3c }),
];

describe("resolveMemberLook", () => {
  it("takes the colour and the badge from the first role that has each, and says which role the badge is", () => {
    expect(resolveMemberLook([ADMINS, MODS, CREW], ROLES)).toEqual({
      color: 0x3498db,
      badge: "crown",
      badgeRoleName: "Keepers",
      hoistRoleId: MODS,
    });
    expect(resolveMemberLook([MODS, CREW], ROLES)).toEqual({
      color: 0x3498db,
      badge: "crossed-swords",
      badgeRoleName: "Moderators",
      hoistRoleId: MODS,
    });
  });

  it("names the role that supplied the badge even when a later role shares the icon", () => {
    const shared = [role(MODS, "Moderators", { badge: "crown" }), role(CREW, "Crew", { badge: "crown" })];
    expect(resolveMemberLook([CREW, MODS], shared).badgeRoleName).toBe("Crew");
  });

  it("is a plain look for no roles, for roles without one, and for none the list holds", () => {
    expect(resolveMemberLook([], ROLES)).toBe(PLAIN_MEMBER_LOOK);
    expect(resolveMemberLook([CREW, GONE], [role(CREW, "Crew")])).toBe(PLAIN_MEMBER_LOOK);
    expect(resolveMemberLook([MODS], [])).toBe(PLAIN_MEMBER_LOOK);
  });

  it("passes over a role that is not in the list, as one deleted since or not loaded yet", () => {
    expect(resolveMemberLook([GONE, CREW], ROLES)).toEqual({
      color: 0xe74c3c,
      badge: null,
      badgeRoleName: null,
      hoistRoleId: null,
    });
  });

  it("groups a member by a hoisted role that has no colour or badge", () => {
    const look = resolveMemberLook([CREW], [role(CREW, "Crew", { hoist: true })]);
    expect(look).toEqual({ color: null, badge: null, badgeRoleName: null, hoistRoleId: CREW });
  });

  it("keeps a colour of black, which is a colour and not none", () => {
    expect(resolveMemberLook([CREW], [role(CREW, "Crew", { color: 0 })]).color).toBe(0);
  });
});

describe("memberLookIndex", () => {
  const A = "1".repeat(64);
  const B = "2".repeat(64);
  const C = "3".repeat(64);
  const D = "4".repeat(64);

  it("lists the members whose name wears a colour or a badge", () => {
    const index = memberLookIndex(
      [member(A, [MODS]), member(B, []), member(C, [CREW]), member(D, [GONE])],
      ROLES,
    );
    expect([...index.keys()]).toEqual([A, C]);
    expect(index.get(A)?.badgeRoleName).toBe("Moderators");
    expect(index.get(C)?.color).toBe(0xe74c3c);
  });

  it("leaves out a member whose only mark is a hoisted role: its name looks as any other", () => {
    const index = memberLookIndex([member(A, [CREW])], [role(CREW, "Crew", { hoist: true })]);
    expect(index.size).toBe(0);
  });

  it("has nobody until both the members and the roles are loaded", () => {
    expect(memberLookIndex(null, ROLES).size).toBe(0);
    expect(memberLookIndex([member(A, [MODS])], null).size).toBe(0);
    expect(memberLookIndex(null, null).size).toBe(0);
  });

  it("follows a role change: the same member looks different after its role is restyled", () => {
    const members = [member(A, [CREW])];
    expect(memberLookIndex(members, ROLES).get(A)?.color).toBe(0xe74c3c);
    const restyled = ROLES.map((entry) => (entry.roleId === CREW ? { ...entry, color: null } : entry));
    expect(memberLookIndex(members, restyled).has(A)).toBe(false);
  });
});

describe("nameLookFor", () => {
  it("uses the same actual surfaces for timeline and member names in either polarity", () => {
    const role = { ...PLAIN_MEMBER_LOOK, color: 0x3498db };
    for (const { theme } of BUILT_IN_THEMES) {
      const backgrounds = roleSurfacesForTheme("terminal-dark", theme)!;
      expect(roleSurfacesForTheme("terminal-dark", theme)).toEqual(backgrounds);
      const { color } = nameLookFor(role, "terminal-dark", backgrounds);
      for (const background of backgrounds)
        expect(contrastRatio(parseColor(color!)!, parseColor(background)!))
          .toBeGreaterThanOrEqual(4.5);
    }
    expect(roleSurfacesForTheme("relay-dark", BUILT_IN_THEMES[1].theme)).toBeUndefined();
  });

  const look = resolveMemberLook([MODS, CREW], ROLES);

  it("draws a name in its role's colour as it reads in the look on screen, with the badge and its role", () => {
    for (const screen of LOOK_IDS) {
      expect(nameLookFor(look, screen)).toEqual({
        color: readableRoleColor(0x3498db, screen),
        badge: { icon: "crossed-swords", roleName: "Moderators" },
      });
    }
  });

  it("takes the colour from one role and the badge from another, each with its own", () => {
    const split = resolveMemberLook(
      [ADMINS, CREW],
      [role(ADMINS, "Keepers", { badge: "crown" }), role(CREW, "Crew", { color: 0xe74c3c })],
    );
    expect(nameLookFor(split, "relay-dark")).toEqual({
      color: readableRoleColor(0xe74c3c, "relay-dark"),
      badge: { icon: "crown", roleName: "Keepers" },
    });
  });

  it("draws nothing extra for a name without a look, or with only a group", () => {
    expect(nameLookFor(undefined, "sky-light")).toEqual({ color: undefined, badge: null });
    expect(nameLookFor(PLAIN_MEMBER_LOOK, "sky-light")).toEqual({ color: undefined, badge: null });
    const grouped = resolveMemberLook([CREW], [role(CREW, "Crew", { hoist: true })]);
    expect(nameLookFor(grouped, "sky-light")).toEqual({ color: undefined, badge: null });
  });

  it("keeps a black role colour a colour: it is moved, not dropped", () => {
    const black = resolveMemberLook([CREW], [role(CREW, "Crew", { color: 0 })]);
    expect(nameLookFor(black, "relay-dark").color).toBe(readableRoleColor(0, "relay-dark"));
    expect(nameLookFor(black, "sky-light").color).toBe("#000000");
  });
});
