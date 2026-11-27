import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMemberPresence, ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { EXPERIENCE_IDS } from "../../shared/theme/experiences";
import { getThemePack } from "../../shared/theme/packRegistry";

import {
  createMemberViewCache,
  filterMemberViews,
  lastSeenAgo,
  memberItemOffsets,
  memberItemSize,
  memberListItems,
  memberNewKeys,
  memberRowShifts,
  memberSections,
  memberStickyHead,
  memberTally,
  memberViews,
  mergeMemberSearch,
  peersPending,
  stableList,
} from "./memberSections";
import { acceptedContactNames, scopedAuthor, type ScopedAuthorNaming } from "./scopedTimelineAdapter";

const LOCAL = "c".repeat(64);
const OWNER = "b".repeat(64);
const FRIEND = "d".repeat(64);
const STRANGER = "e".repeat(64);
const ADMIN = "7".repeat(64);
const HELPERS = "9".repeat(64);

function member(accountId: string, overrides: Partial<ScopedSpaceMember> = {}): ScopedSpaceMember {
  return {
    accountId,
    displayName: null,
    isOwner: false,
    isLocal: false,
    membershipOperationId: accountId.slice(0, 2).padEnd(64, "0"),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
    ...overrides,
  };
}

const MEMBERS: ScopedSpaceMember[] = [
  member(STRANGER),
  member(FRIEND, { roleIds: [HELPERS] }),
  member(LOCAL, { isLocal: true }),
  member(ADMIN, { isAdmin: true }),
  member(OWNER, { isOwner: true }),
];

function role(roleId: string, name: string, look: Partial<ScopedRoleSummary> = {}): ScopedRoleSummary {
  return { roleId, name, permissions: [], color: null, badge: null, hoist: false, memberCount: 1, ...look };
}

const ROLES: ScopedRoleSummary[] = [role(HELPERS, "Helpers")];

function friend(accountId: string, displayName: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, photoHash: null, banner: null, revision: 1, automated: false },
    canAccept: false,
    canIgnore: false,
    canBlock: true,
  };
}

const NAMING: ScopedAuthorNaming = {
  localAccountId: LOCAL,
  localName: null,
  youLabel: "You",
  contacts: [friend(FRIEND, "Aiko Tanaka"), friend(OWNER, "Deniz Aydin")],
  memberNames: new Map(),
};

function row(accountId: string, overrides: Partial<ScopedMemberPresence> = {}): ScopedMemberPresence {
  return { accountId, online: false, lastSeenMs: null, link: null, ...overrides };
}

const PRESENCE: ScopedSpacePresence = {
  sharing: true,
  members: [
    row(LOCAL, { online: true }),
    row(OWNER, { online: true, link: { path: "direct", rttMs: 24 } }),
    row(FRIEND, { online: true, link: { path: "relayed", rttMs: 148 } }),
    row(ADMIN, { online: true }),
    row(STRANGER, { lastSeenMs: 1_000 }),
  ],
};

describe("memberViews", () => {
  it("names friends, the reader and everyone else by their id prefix", () => {
    const views = memberViews(MEMBERS, null, NAMING, ROLES);
    const names = Object.fromEntries(views.map((view) => [view.accountId, [view.name, view.nameKind]]));
    expect(names[FRIEND]).toEqual(["Aiko Tanaka", "contact"]);
    expect(names[LOCAL]).toEqual(["You", "self"]);
    expect(names[STRANGER]).toEqual([STRANGER.slice(0, 12), "id"]);
  });

  it("uses the reader's own profile name on its row", () => {
    const views = memberViews(MEMBERS, null, { ...NAMING, localName: " Emre " }, ROLES);
    expect(views.find((view) => view.isLocal)?.name).toBe("Emre");
  });

  it("claims nothing about presence before it answers", () => {
    for (const view of memberViews(MEMBERS, null, NAMING, ROLES)) {
      expect(view.presence).toBe("unknown");
      expect(view.path).toBeNull();
      expect(view.lastSeenMs).toBeNull();
    }
  });

  it("carries presence, the live path and its round trip, and last seen for who is away", () => {
    const views = new Map(memberViews(MEMBERS, PRESENCE, NAMING, ROLES).map((view) => [view.accountId, view]));
    expect(views.get(OWNER)).toMatchObject({ presence: "online", path: "direct", rttMs: 24 });
    expect(views.get(FRIEND)).toMatchObject({ presence: "online", path: "relayed", rttMs: 148 });
    expect(views.get(ADMIN)).toMatchObject({ presence: "online", path: null, rttMs: null });
    expect(views.get(STRANGER)).toMatchObject({ presence: "offline", lastSeenMs: 1_000, path: null });
    expect(views.get(FRIEND)?.roles.map((role) => role.name)).toEqual(["Helpers"]);
  });

  it("reads the reader from this device's sharing, and a member presence leaves out as offline", () => {
    const presence: ScopedSpacePresence = {
      sharing: true,
      members: [row(OWNER, { online: true }), row(LOCAL, { online: true })],
    };
    const views = new Map(memberViews(MEMBERS, presence, NAMING, ROLES).map((view) => [view.accountId, view]));
    expect(views.get(LOCAL)?.presence).toBe("online");
    expect(views.get(FRIEND)?.presence).toBe("offline");
    expect(views.get(FRIEND)?.lastSeenMs).toBeNull();
    const hidden: ScopedSpacePresence = { sharing: false, members: [row(LOCAL, { online: true })] };
    expect(memberViews(MEMBERS, hidden, NAMING, ROLES).find((view) => view.isLocal)?.presence).toBe("offline");
  });

  it("keeps the reader's own row in Online while this device runs, whatever its network row says", () => {
    // The network restarting: the reader's row says offline, a peer is online over a direct path.
    const restarting: ScopedSpacePresence = {
      sharing: true,
      members: [row(LOCAL), row(OWNER, { online: true, link: { path: "direct", rttMs: 289 } })],
    };
    const views = memberViews(MEMBERS, restarting, NAMING, ROLES);
    expect(views.find((view) => view.isLocal)).toMatchObject({
      presence: "online",
      path: null,
      rttMs: null,
      lastSeenMs: null,
    });
    const idsIn = (grouping: "presence" | "path", section: string) =>
      memberSections(views, grouping, "en", ROLES)
        .find((entry) => entry.id === section)
        ?.rows.map((view) => view.accountId);
    expect(idsIn("presence", "online")).toEqual([OWNER, LOCAL]);
    expect(idsIn("presence", "offline")).not.toContain(LOCAL);
    // Night Transit's path groups: online without a live session, never Offline.
    expect(idsIn("path", "reachable")).toEqual([LOCAL]);
    expect(idsIn("path", "offline")).not.toContain(LOCAL);
    expect(memberTally(views).online).toBe(2);
  });
});

describe("createMemberViewCache", () => {
  it("keeps the views of unchanged members, and remakes them when presence changes", () => {
    const viewsOf = createMemberViewCache();
    const first = viewsOf(MEMBERS, PRESENCE, NAMING, ROLES);
    const changed = MEMBERS.map((entry) => (entry.accountId === ADMIN ? { ...entry, isAdmin: false } : entry));
    const second = viewsOf(changed, PRESENCE, NAMING, ROLES);
    expect(second[0]).toBe(first[0]);
    expect(second[3]).not.toBe(first[3]);
    expect(second[3]?.isAdmin).toBe(false);
    expect(second.map((view) => view.accountId)).toEqual(MEMBERS.map((entry) => entry.accountId));
    const third = viewsOf(changed, null, NAMING, ROLES);
    expect(third[0]).not.toBe(second[0]);
    expect(third[0]?.presence).toBe("unknown");
  });
});

describe("a presence refresh (R4-D-02)", () => {
  it("keeps every view whose own presence is the same, and moves only the member that changed", () => {
    const viewsOf = createMemberViewCache();
    const first = viewsOf(MEMBERS, PRESENCE, NAMING, ROLES);
    // A new snapshot object, the same facts but one: the stranger comes online over a relay.
    const refreshed: ScopedSpacePresence = {
      ...PRESENCE,
      members: PRESENCE.members.map((entry) =>
        entry.accountId === STRANGER
          ? row(STRANGER, { online: true, link: { path: "relayed", rttMs: 90 } })
          : { ...entry, link: entry.link === null ? null : { ...entry.link } },
      ),
    };
    const second = viewsOf(MEMBERS, refreshed, NAMING, ROLES);
    for (let index = 1; index < MEMBERS.length; index += 1) expect(second[index]).toBe(first[index]);
    expect(second[0]).not.toBe(first[0]);
    expect(second[0]).toMatchObject({ name: first[0]?.name, presence: "online", path: "relayed", rttMs: 90, lastSeenMs: null });
    expect(second[0]?.roles).toBe(first[0]?.roles);
    expect(second[0]?.look).toBe(first[0]?.look);
    expect(second).toEqual(memberViews(MEMBERS, refreshed, NAMING, ROLES));
  });

  it("keeps the list itself when the refresh changed no row, so nothing regroups", () => {
    const viewsOf = createMemberViewCache();
    const first = viewsOf(MEMBERS, PRESENCE, NAMING, ROLES);
    const same = viewsOf(MEMBERS, { ...PRESENCE, members: PRESENCE.members.map((entry) => ({ ...entry })) }, NAMING, ROLES);
    expect(same).toBe(first);
    const moved = viewsOf(MEMBERS, { ...PRESENCE, sharing: false }, NAMING, ROLES);
    expect(moved).not.toBe(first);
    expect(stableList(first, [...first])).toBe(first);
    expect(stableList(first, first.slice(1))).not.toBe(first);
    expect(stableList(null, first)).toBe(first);
  });

  it("drops a mirror flag the refreshed row no longer carries", () => {
    const viewsOf = createMemberViewCache();
    const mirrored: ScopedSpacePresence = {
      ...PRESENCE,
      members: PRESENCE.members.map((entry) => (entry.accountId === ADMIN ? { ...entry, mirror: true } : entry)),
    };
    expect(viewsOf(MEMBERS, mirrored, NAMING, ROLES)[3]?.mirror).toBe(true);
    const plain = viewsOf(MEMBERS, { ...PRESENCE }, NAMING, ROLES);
    expect(plain[3]).not.toHaveProperty("mirror");
    expect(plain).toEqual(memberViews(MEMBERS, PRESENCE, NAMING, ROLES));
  });

  it("names from one contact map per contacts list, the first accepted entry winning", () => {
    const contacts = [
      { ...friend(STRANGER, "  "), state: "accepted" as const },
      friend(STRANGER, "Later"),
      { ...friend(ADMIN, "Pending"), state: "pending" as const },
      friend(FRIEND, " Aiko "),
    ];
    const names = acceptedContactNames(contacts);
    expect(acceptedContactNames(contacts)).toBe(names);
    expect([...names]).toEqual([[FRIEND, "Aiko"]]);
    const naming = { ...NAMING, contacts, memberNames: new Map([[STRANGER, "Space name"]]) };
    expect(scopedAuthor(STRANGER, naming)).toEqual({ name: "Space name", kind: "member" });
    expect(scopedAuthor(ADMIN, naming).kind).toBe("id");
    expect(scopedAuthor(FRIEND, naming)).toEqual({ name: "Aiko", kind: "contact" });
  });
});

describe("memberSections", () => {
  it("is one Members group, owner then Admins then role holders, before presence answers", () => {
    const sections = memberSections(memberViews(MEMBERS, null, NAMING, ROLES), "presence", "en", ROLES);
    expect(sections.map((section) => section.id)).toEqual(["all"]);
    expect(sections[0]?.rows.map((view) => view.accountId)).toEqual([OWNER, ADMIN, FRIEND, STRANGER, LOCAL]);
  });

  it("splits online from offline by presence", () => {
    const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "presence", "en", ROLES);
    expect(sections.map((section) => [section.id, section.rows.length])).toEqual([
      ["online", 4],
      ["offline", 1],
    ]);
    expect(sections[0]?.rows[0]?.accountId).toBe(OWNER);
  });

  it("splits the online by path for a Peers panel, leaving out empty groups", () => {
    const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "path", "en", ROLES);
    expect(sections.map((section) => [section.id, section.rows.map((view) => view.accountId)])).toEqual([
      ["direct", [OWNER]],
      ["relayed", [FRIEND]],
      ["reachable", [ADMIN, LOCAL]],
      ["offline", [STRANGER]],
    ]);
  });

  it("orders who is offline by who was seen last, the hidden ones after", () => {
    const presence: ScopedSpacePresence = {
      sharing: true,
      members: [row(OWNER, { lastSeenMs: 5 }), row(FRIEND, { lastSeenMs: 9 }), row(ADMIN)],
    };
    const offline = memberSections(memberViews(MEMBERS, presence, NAMING, ROLES), "presence", "en", ROLES).find(
      (section) => section.id === "offline",
    );
    expect(offline?.rows.map((view) => view.accountId).slice(0, 3)).toEqual([FRIEND, OWNER, ADMIN]);
  });
});

describe("a hoisted role's group", () => {
  const MODS = "8".repeat(64);
  const CREW = "6".repeat(64);
  const KENJI = "1".repeat(64);
  const ELIF = "2".repeat(64);
  const MERT = "3".repeat(64);
  const SOFIA = "4".repeat(64);
  /** Helpers plain, then Moderators and Crew hoisted, top role first. */
  const roles = [
    role(HELPERS, "Helpers"),
    role(MODS, "Moderators", { color: 0x3498db, badge: "crossed-swords", hoist: true }),
    role(CREW, "Crew", { hoist: true }),
  ];
  const members = [
    member(OWNER, { isOwner: true }),
    member(LOCAL, { isLocal: true }),
    member(KENJI, { roleIds: [MODS, CREW] }),
    member(ELIF, { roleIds: [CREW] }),
    member(MERT, { roleIds: [HELPERS] }),
    member(SOFIA, { roleIds: [MODS] }),
  ];
  const presence: ScopedSpacePresence = {
    sharing: true,
    members: [
      row(OWNER, { online: true, link: { path: "direct", rttMs: 20 } }),
      row(LOCAL, { online: true }),
      row(KENJI, { online: true, link: { path: "relayed", rttMs: 90 } }),
      row(ELIF, { online: true }),
      row(MERT, { online: true, link: { path: "direct", rttMs: 30 } }),
      row(SOFIA, { lastSeenMs: 7 }),
    ],
  };
  const sectionsOf = (
    list: readonly ScopedSpaceMember[],
    answer: ScopedSpacePresence | null,
    grouping: "presence" | "path" = "presence",
    available: readonly ScopedRoleSummary[] = roles,
  ) =>
    memberSections(memberViews(list, answer, NAMING, available), grouping, "en", available).map(
      (section) => [section.id, section.rows.map((view) => view.accountId)] as const,
    );

  it("resolves a member's look from its top roles, the badge's role by name", () => {
    const views = new Map(memberViews(members, presence, NAMING, roles).map((view) => [view.accountId, view]));
    expect(views.get(KENJI)?.look).toEqual({
      color: 0x3498db,
      badge: "crossed-swords",
      badgeRoleName: "Moderators",
      hoistRoleId: MODS,
    });
    expect(views.get(ELIF)?.look).toMatchObject({ color: null, badge: null, hoistRoleId: CREW });
    expect(views.get(MERT)?.look).toMatchObject({ color: null, hoistRoleId: null });
    expect(views.get(OWNER)?.look.hoistRoleId).toBeNull();
  });

  it("puts each online holder above Online, in role order, once, in its first hoisted role", () => {
    expect(sectionsOf(members, presence)).toEqual([
      ["role", [KENJI]],
      ["role", [ELIF]],
      ["online", [OWNER, MERT, LOCAL]],
      ["offline", [SOFIA]],
    ]);
    const sections = memberSections(memberViews(members, presence, NAMING, roles), "presence", "en", roles);
    expect(sections.flatMap((section) => (section.id === "role" ? [section.role.name] : []))).toEqual([
      "Moderators",
      "Crew",
    ]);
  });

  it("leaves an offline holder among the offline, as Discord does", () => {
    const offlineMods = sectionsOf(members, presence).find(([id]) => id === "offline");
    expect(offlineMods?.[1]).toEqual([SOFIA]);
    expect(sectionsOf(members, presence).flatMap(([, ids]) => ids).filter((id) => id === SOFIA)).toHaveLength(1);
  });

  it("goes above the path groups of a Peers panel too, which keep the rest", () => {
    expect(sectionsOf(members, presence, "path")).toEqual([
      ["role", [KENJI]],
      ["role", [ELIF]],
      ["direct", [OWNER, MERT]],
      ["reachable", [LOCAL]],
      ["offline", [SOFIA]],
    ]);
  });

  it("claims nothing about who is here before presence answers", () => {
    expect(sectionsOf(members, null).map(([id]) => id)).toEqual(["all"]);
  });

  it("shows no group for a hoisted role nobody online holds", () => {
    const quiet: ScopedSpacePresence = { sharing: true, members: [row(OWNER, { online: true })] };
    expect(sectionsOf(members, quiet).map(([id]) => id)).toEqual(["online", "offline"]);
  });

  it("moves a member back to Online when it loses the hoisted role", () => {
    const demoted = members.map((entry) => (entry.accountId === ELIF ? { ...entry, roleIds: [] } : entry));
    expect(sectionsOf(demoted, presence).map(([id]) => id)).toEqual(["role", "online", "offline"]);
    expect(sectionsOf(demoted, presence)[1]?.[1]).toContain(ELIF);
  });

  it("passes over a role deleted since, or not loaded yet, and groups nobody by it", () => {
    const withoutMods = roles.filter((entry) => entry.roleId !== MODS);
    const remaining = sectionsOf(members, presence, "presence", withoutMods);
    expect(remaining.map(([id]) => id)).toEqual(["role", "online", "offline"]);
    // Kenji's Moderators role is gone; Crew, its next hoisted role, now holds it.
    expect(remaining[0]?.[1]).toEqual([KENJI, ELIF]);
    expect(sectionsOf(members, presence, "presence", []).map(([id]) => id)).toEqual(["online", "offline"]);
  });

  it("keeps the views while the role list is the same, and remakes them when it changes", () => {
    const viewsOf = createMemberViewCache();
    const first = viewsOf(members, presence, NAMING, roles);
    const again = viewsOf(members, presence, NAMING, roles);
    expect(again[2]).toBe(first[2]);
    const restyled = roles.map((entry) => (entry.roleId === CREW ? { ...entry, hoist: false } : entry));
    const third = viewsOf(members, presence, NAMING, restyled);
    expect(third[3]).not.toBe(first[3]);
    expect(third[3]?.look.hoistRoleId).toBeNull();
  });

  it("heads a role's group with its own key and the role", () => {
    const sections = memberSections(memberViews(members, presence, NAMING, roles), "presence", "en", roles);
    const heads = memberListItems(sections).flatMap((item) => (item.kind === "head" ? [item] : []));
    expect(heads.map((head) => [head.key, head.section, head.role?.name ?? null, head.count])).toEqual([
      [`head:role:${MODS}`, "role", "Moderators", 1],
      [`head:role:${CREW}`, "role", "Crew", 1],
      ["head:online", "online", null, 3],
      ["head:offline", "offline", null, 1],
    ]);
    expect(heads[0]?.first).toBe(true);
  });
});

describe("filterMemberViews and memberTally", () => {
  it("finds members by a folded part of their name", () => {
    const views = memberViews(MEMBERS, null, NAMING, ROLES);
    expect(filterMemberViews(views, "aik").map((view) => view.accountId)).toEqual([FRIEND]);
    expect(filterMemberViews(views, "AYDIN").map((view) => view.accountId)).toEqual([OWNER]);
    expect(filterMemberViews(views, "  ")).toHaveLength(views.length);
  });

  it("counts online and paths only once presence answers", () => {
    expect(memberTally(memberViews(MEMBERS, null, NAMING, ROLES))).toEqual({
      total: 5,
      online: null,
      direct: 0,
      relayed: 0,
    });
    expect(memberTally(memberViews(MEMBERS, PRESENCE, NAMING, ROLES))).toEqual({
      total: 5,
      online: 4,
      direct: 1,
      relayed: 1,
    });
  });
});

describe("peersPending", () => {
  const viewsOf = (presence: ScopedSpacePresence | null) => memberViews(MEMBERS, presence, NAMING, ROLES);

  it("claims nothing before presence answers, or for no members", () => {
    expect(peersPending(viewsOf(null))).toBe(false);
    expect(peersPending([])).toBe(false);
  });

  it("holds while no member but the reader is online, the reader's own row never counting", () => {
    const alone: ScopedSpacePresence = {
      sharing: true,
      members: [row(LOCAL, { online: true }), row(OWNER, { lastSeenMs: 5 })],
    };
    expect(peersPending(viewsOf(alone))).toBe(true);
    // A reader who hides its status is no company either.
    expect(peersPending(viewsOf({ ...alone, sharing: false }))).toBe(true);
    // Nor is a Space of one member.
    const lone = memberViews([member(LOCAL, { isLocal: true })], alone, NAMING, ROLES);
    expect(peersPending(lone)).toBe(true);
  });

  it("does not hold while another member is online, over any path, and whatever the reader's row says", () => {
    const links = [
      { path: "direct" as const, rttMs: 289 },
      { path: "relayed" as const, rttMs: 148 },
      { path: "unknown" as const, rttMs: null },
      null,
    ];
    for (const link of links) {
      // The reader's own row reads offline, as while its network restarts.
      const presence: ScopedSpacePresence = {
        sharing: true,
        members: [row(LOCAL), row(FRIEND, { online: true, link })],
      };
      expect(peersPending(viewsOf(presence))).toBe(false);
    }
  });

  it("follows the rows: it never holds while the list has an online row other than the reader's", () => {
    for (const presence of [PRESENCE, { ...PRESENCE, sharing: false }]) {
      const views = viewsOf(presence);
      const others = views.filter((view) => !view.isLocal && view.presence === "online");
      expect(others.length).toBeGreaterThan(0);
      expect(peersPending(views)).toBe(false);
    }
  });
});

describe("the list geometry", () => {
  const sky = getThemePack("sky").memberPanel.metrics;
  const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "presence", "en", ROLES);

  it("places headings and rows at the concept's fixed heights, with the gap above later headings", () => {
    const items = memberListItems(sections);
    expect(items.map((item) => item.kind)).toEqual(["head", "row", "row", "row", "row", "head", "row"]);
    expect(memberItemOffsets(items, sky)).toEqual([0, 24, 70, 116, 162, 208, 246]);
  });

  it("drops the headings when asked", () => {
    expect(memberListItems(sections, false).every((item) => item.kind === "row")).toBe(true);
  });

  it("finds how far each staying row moved, from offsets alone", () => {
    const before = memberListItems(sections);
    const beforeOffsets = new Map(before.map((item, index) => [item.key, memberItemOffsets(before, sky)[index] ?? 0]));
    const presence: ScopedSpacePresence = { ...PRESENCE, members: PRESENCE.members.map((entry) => ({ ...entry, online: true })) };
    const after = memberListItems(memberSections(memberViews(MEMBERS, presence, NAMING, ROLES), "presence", "en", ROLES));
    const shifts = memberRowShifts(beforeOffsets, after, memberItemOffsets(after, sky));
    // The stranger came online: from the offline group (246) into the online one by name (162);
    // the reader, sorted after it, moves down a row.
    expect(shifts.get(`row:${STRANGER}`)).toBe(84);
    expect(shifts.get(`row:${LOCAL}`)).toBe(-sky.row);
    expect(shifts.has(`row:${OWNER}`)).toBe(false);
  });

  it("pins the heading an index sits under", () => {
    const items = memberListItems(sections);
    expect(memberStickyHead(items, 3)).toBe(0);
    expect(memberStickyHead(items, 6)).toBe(5);
    expect(memberStickyHead(memberListItems(sections, false), 2)).toBe(-1);
  });

  /** The list a presence answer draws in `grouping`, with its offsets. */
  function listOf(presence: ScopedSpacePresence | null, grouping: "presence" | "path", look = sky) {
    const items = memberListItems(memberSections(memberViews(MEMBERS, presence, NAMING, ROLES), grouping, "en", ROLES));
    return { items, offsets: memberItemOffsets(items, look) };
  }

  it("keeps the offsets strictly increasing, each item clear of the last, as the groups change", () => {
    const everyone = PRESENCE.members.map((entry) => ({ ...entry, online: true }));
    const answers: Array<ScopedSpacePresence | null> = [
      null,
      { sharing: true, members: [row(LOCAL)] },
      { sharing: true, members: [row(LOCAL), row(OWNER, { online: true, link: { path: "direct", rttMs: 289 } })] },
      PRESENCE,
      { ...PRESENCE, sharing: false },
      { sharing: true, members: everyone },
    ];
    for (const experience of EXPERIENCE_IDS) {
      const look = getThemePack(experience).memberPanel.metrics;
      for (const grouping of ["presence", "path"] as const) {
        for (const answer of answers) {
          const { items, offsets } = listOf(answer, grouping, look);
          expect(offsets).toHaveLength(items.length);
          let clear = 0;
          items.forEach((item, index) => {
            expect(offsets[index]).toBe(clear);
            if (index > 0) expect(offsets[index]).toBeGreaterThan(offsets[index - 1] ?? Infinity);
            clear += memberItemSize(item, look);
          });
        }
      }
    }
  });

  it("fades in what is new, a heading that appears with the rows that join, and nothing that stays", () => {
    // Everyone online: one group. The reader hides its status: an Offline group appears under it.
    const everyone: ScopedSpacePresence = {
      sharing: true,
      members: PRESENCE.members.map((entry) => ({ ...entry, online: true })),
    };
    const before = listOf(everyone, "presence");
    const places = new Map(before.items.map((item, index) => [item.key, before.offsets[index] ?? 0]));
    const hidden = listOf({ ...everyone, sharing: false }, "presence");
    expect(memberNewKeys(places, hidden.items)).toEqual(["head:offline"]);
    expect(memberNewKeys(places, before.items)).toEqual([]);
    // The first list has nothing before it: everything is new.
    expect(memberNewKeys(new Map(), before.items)).toEqual(before.items.map((item) => item.key));
    // A new heading has no place to glide from, and the group above it stays put.
    const shifts = memberRowShifts(places, hidden.items, hidden.offsets);
    expect(shifts.has("head:online")).toBe(false);
    expect(shifts.has("head:offline")).toBe(false);
  });

  it("moves a group's heading with its rows when the group above grows", () => {
    const offlineFriend: ScopedSpacePresence = {
      sharing: true,
      members: [
        row(LOCAL, { online: true }),
        row(OWNER, { online: true }),
        row(ADMIN, { online: true }),
        row(FRIEND, { lastSeenMs: 9 }),
        row(STRANGER, { lastSeenMs: 1_000 }),
      ],
    };
    const friendOnline: ScopedSpacePresence = {
      ...offlineFriend,
      members: offlineFriend.members.map((entry) =>
        entry.accountId === FRIEND ? { ...entry, online: true } : entry,
      ),
    };
    const before = listOf(offlineFriend, "presence");
    const after = listOf(friendOnline, "presence");
    const places = new Map(before.items.map((item, index) => [item.key, before.offsets[index] ?? 0]));
    const shifts = memberRowShifts(places, after.items, after.offsets);
    // One row more above: the Offline heading and the row under it both glide down that row's height.
    expect(shifts.get("head:offline")).toBe(-sky.row);
    expect(shifts.get(`row:${STRANGER}`)).toBe(-sky.row);
    expect(shifts.has("head:online")).toBe(false);
    expect(shifts.has(`row:${OWNER}`)).toBe(false);
    // Strictly increasing after the change, so nothing the glide starts from overlaps.
    after.offsets.forEach((offset, index) => {
      if (index > 0) expect(offset).toBeGreaterThan(after.offsets[index - 1] ?? Infinity);
    });
  });
});

describe("lastSeenAgo", () => {
  it("is now under a minute, then minutes, hours and days", () => {
    const now = 10 * 24 * 3_600_000;
    expect(lastSeenAgo(now, now - 30_000)).toBe("now");
    expect(lastSeenAgo(now, now + 5_000)).toBe("now");
    expect(lastSeenAgo(now, now - 20 * 60_000)).toEqual({ value: 20, unit: "minute" });
    expect(lastSeenAgo(now, now - 2 * 3_600_000)).toEqual({ value: 2, unit: "hour" });
    expect(lastSeenAgo(now, now - 3 * 24 * 3_600_000)).toEqual({ value: 3, unit: "day" });
  });
});


describe("member search merge", () => {
  it("keeps shown-name substring, accents and Turkish i matches alongside deduplicated indexed pages", () => {
    const naming = { ...NAMING, contacts: [friend(FRIEND, "Joanne Aydın İlker")] };
    const loaded = memberViews(MEMBERS, null, naming, ROLES);
    const local = loaded.find(view => view.accountId === FRIEND)!;
    const remote = { ...local, accountId: "f".repeat(64), name: "Remote card" };
    for (const query of ["ann", "aydin", "ilker", "İLK"]) {
      const results = mergeMemberSearch(loaded, [remote, remote, { ...local, name: "card alias" }], query);
      expect(results.map(view => view.accountId)).toEqual([remote.accountId, FRIEND]);
      expect(results.find(view => view.accountId === FRIEND)?.name).toBe("Joanne Aydın İlker");
    }
    expect(mergeMemberSearch(loaded, [], "absent")).toEqual([]);
  });
});
