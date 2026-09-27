import { describe, expect, it } from "vitest";

import type { ContactSnapshot } from "../../bridge/backend";
import type { ScopedMemberPresence, ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";

import {
  createMemberViewCache,
  filterMemberViews,
  lastSeenAgo,
  MEMBER_METRICS,
  memberItemOffsets,
  memberListItems,
  memberRowShifts,
  memberSections,
  memberStickyHead,
  memberTally,
  memberViews,
} from "./memberSections";
import type { ScopedAuthorNaming } from "./scopedTimelineAdapter";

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

const ROLES: ScopedRoleSummary[] = [
  { roleId: HELPERS, name: "Helpers", permissions: [], memberCount: 1 } as unknown as ScopedRoleSummary,
];

function friend(accountId: string, displayName: string): ContactSnapshot {
  return {
    accountId,
    state: "accepted",
    requestId: null,
    profile: { displayName, about: null, status: null, hasAvatar: false, revision: 1 },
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

  it("reads the reader from its own row, and a member presence leaves out as offline", () => {
    const presence: ScopedSpacePresence = {
      sharing: true,
      members: [row(OWNER, { online: true }), row(LOCAL, { online: true })],
    };
    const views = new Map(memberViews(MEMBERS, presence, NAMING, ROLES).map((view) => [view.accountId, view]));
    expect(views.get(LOCAL)?.presence).toBe("online");
    expect(views.get(FRIEND)?.presence).toBe("offline");
    expect(views.get(FRIEND)?.lastSeenMs).toBeNull();
    const hidden: ScopedSpacePresence = { sharing: false, members: [row(LOCAL)] };
    expect(memberViews(MEMBERS, hidden, NAMING, ROLES).find((view) => view.isLocal)?.presence).toBe("offline");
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

describe("memberSections", () => {
  it("is one Members group, owner then Admins then role holders, before presence answers", () => {
    const sections = memberSections(memberViews(MEMBERS, null, NAMING, ROLES), "presence", "en");
    expect(sections.map((section) => section.id)).toEqual(["all"]);
    expect(sections[0]?.rows.map((view) => view.accountId)).toEqual([OWNER, ADMIN, FRIEND, STRANGER, LOCAL]);
  });

  it("splits online from offline by presence", () => {
    const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "presence", "en");
    expect(sections.map((section) => [section.id, section.rows.length])).toEqual([
      ["online", 4],
      ["offline", 1],
    ]);
    expect(sections[0]?.rows[0]?.accountId).toBe(OWNER);
  });

  it("splits the online by path for a Peers panel, leaving out empty groups", () => {
    const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "path", "en");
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
    const offline = memberSections(memberViews(MEMBERS, presence, NAMING, ROLES), "presence", "en").find(
      (section) => section.id === "offline",
    );
    expect(offline?.rows.map((view) => view.accountId).slice(0, 3)).toEqual([FRIEND, OWNER, ADMIN]);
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

describe("the list geometry", () => {
  const sky = MEMBER_METRICS.sky;
  const sections = memberSections(memberViews(MEMBERS, PRESENCE, NAMING, ROLES), "presence", "en");

  it("places headings and rows at the concept's fixed heights, with the gap above later headings", () => {
    const items = memberListItems(sections);
    expect(items.map((item) => item.kind)).toEqual(["head", "row", "row", "row", "row", "head", "row"]);
    expect(memberItemOffsets(items, sky)).toEqual([0, 24, 68, 112, 156, 200, 238]);
  });

  it("drops the headings when asked", () => {
    expect(memberListItems(sections, false).every((item) => item.kind === "row")).toBe(true);
  });

  it("finds how far each staying row moved, from offsets alone", () => {
    const before = memberListItems(sections);
    const beforeOffsets = new Map(before.map((item, index) => [item.key, memberItemOffsets(before, sky)[index] ?? 0]));
    const presence: ScopedSpacePresence = { ...PRESENCE, members: PRESENCE.members.map((entry) => ({ ...entry, online: true })) };
    const after = memberListItems(memberSections(memberViews(MEMBERS, presence, NAMING, ROLES), "presence", "en"));
    const shifts = memberRowShifts(beforeOffsets, after, memberItemOffsets(after, sky));
    // The stranger came online: from the offline group (238) into the online one by name (156);
    // the reader, sorted after it, moves down a row.
    expect(shifts.get(`row:${STRANGER}`)).toBe(82);
    expect(shifts.get(`row:${LOCAL}`)).toBe(-44);
    expect(shifts.has(`row:${OWNER}`)).toBe(false);
  });

  it("pins the heading an index sits under", () => {
    const items = memberListItems(sections);
    expect(memberStickyHead(items, 3)).toBe(0);
    expect(memberStickyHead(items, 6)).toBe(5);
    expect(memberStickyHead(memberListItems(sections, false), 2)).toBe(-1);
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
