import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedSpacePresence } from "../../bridge/scopedPresenceBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";
import { enCatalog } from "../../i18n/catalogs/en";
import { trCatalog } from "../../i18n/catalogs/tr";
import type { ExperienceId } from "../../shared/theme/experiences";
import { getThemePack } from "../../shared/theme/packRegistry";

import { MeshFoot, ScopedMemberPanel, memberCountBreakdown } from "./ScopedMemberPanel";
import { ScopedMemberSections } from "./ScopedMemberSections";
import type { ScopedMemberPaging } from "./scopedMemberPaging";

// A static render reads a store's initial state, so the paging the panel reads is set here.
const paging = vi.hoisted(() => ({ current: null as ScopedMemberPaging | null }));
vi.mock("./scopedMemberPaging", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./scopedMemberPaging")>()),
  useScopedMemberPaging: () => paging.current,
}));
import {
  memberItemOffsets,
  memberListItems,
  memberSections,
  memberViews,
  type MemberView,
} from "./memberSections";
import type {
  ScopedSpaceMembersEntry,
  ScopedSpaceModerationEntry,
  ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";

// A static render reads a store's initial state, so the applied experience
// and the Space's presence are stubbed: each test picks the look and the
// presence answer it renders with (Open Sky and no answer by default), and
// whether the Waiting for peers note's five seconds have gone by (a static
// render runs no timer; the delay itself is tested in usePeersPending.test.ts).
const stub = vi.hoisted(() => ({
  experience: "sky" as ExperienceId,
  presence: null as ScopedSpacePresence | null,
  delayElapsed: false,
}));

vi.mock("../../shared/theme/applyAppearance", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../shared/theme/applyAppearance")>();
  const real = actual.appliedAppearanceStore;
  const states = new Map<ExperienceId, ReturnType<typeof real.getState>>();
  const current = () => {
    let state = states.get(stub.experience);
    if (state === undefined) {
      const base = real.getState();
      state = { ...base, effective: { ...base.effective, experience: stub.experience } };
      states.set(stub.experience, state);
    }
    return state;
  };
  return { ...actual, appliedAppearanceStore: { ...real, getState: current, getInitialState: current } };
});

vi.mock("../../app/shell/spacePresence", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../app/shell/spacePresence")>();
  return { ...actual, useSpacePresence: () => stub.presence };
});

vi.mock("./usePeersPending", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./usePeersPending")>();
  const { peersPending } = await import("./memberSections");
  return {
    ...actual,
    usePeersPending: (views: readonly MemberView[]) => stub.delayElapsed && peersPending(views),
  };
});

afterEach(() => {
  stub.experience = "sky";
  stub.presence = null;
  stub.delayElapsed = false;
});

const SPACE_ID = "a".repeat(64);
const OWNER_ACCOUNT_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const OTHER_ACCOUNT_ID = "d".repeat(64);
const ADMIN_ACCOUNT_ID = "7".repeat(64);
const MODERATORS_ROLE_ID = "9".repeat(64);
const HELPERS_ROLE_ID = "8".repeat(64);

const MEMBER_PERMISSIONS: readonly ScopedPermission[] = ["send_message", "view_channel"];

const readyEntry: ScopedSpaceMembersEntry = {
  kind: "members",
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  spaceId: SPACE_ID,
  members: [
    {
      accountId: OWNER_ACCOUNT_ID,
      isOwner: true,
      isLocal: false,
      displayName: null,
      membershipOperationId: "o1".padEnd(64, "0"),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    },
    {
      accountId: LOCAL_ACCOUNT_ID,
      isOwner: false,
      isLocal: true,
      displayName: null,
      membershipOperationId: "o2".padEnd(64, "0"),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    },
    {
      accountId: OTHER_ACCOUNT_ID,
      isOwner: false,
      isLocal: false,
      displayName: null,
      membershipOperationId: "o3".padEnd(64, "0"),
      isAdmin: false,
      roleIds: [],
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    },
  ],
};

/** The same Space as the owner sees it: the owner is the local account. */
const ownerViewEntry: ScopedSpaceMembersEntry = {
  ...readyEntry,
  members: readyEntry.members.map((member) => ({ ...member, isLocal: member.isOwner })),
};

const ownerStanding: ScopedSpaceModeration = {
  canKick: true,
  canBan: true,
  canUnban: true,
  canLeave: false,
  canPurge: false,
  canPrune: false,
  canSetNewMemberWait: false,
  newMemberWaitMinutes: 0,
  canTimeOut: false,
  canSetJoinGuard: false,
  lockdown: false,
  joinMaxJoins: 0,
  joinPerMinutes: 0,
  timedOut: [],
};

const memberStanding: ScopedSpaceModeration = {
  canKick: false,
  canBan: false,
  canUnban: false,
  canLeave: true,
  canPurge: false,
  canPrune: false,
  canSetNewMemberWait: false,
  newMemberWaitMinutes: 0,
  canTimeOut: false,
  canSetJoinGuard: false,
  lockdown: false,
  joinMaxJoins: 0,
  joinPerMinutes: 0,
  timedOut: [],
};

function moderationEntry(moderation: ScopedSpaceModeration): ScopedSpaceModerationEntry {
  return {
    kind: "moderation",
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    spaceId: SPACE_ID,
    moderation,
  };
}

function render(
  isOwner: boolean,
  entry: ScopedSpaceMembersEntry | null = readyEntry,
  moderation: ScopedSpaceModerationEntry | null = null,
  permissions: readonly ScopedPermission[] = isOwner ? SCOPED_PERMISSIONS : MEMBER_PERMISSIONS,
  roles: ScopedSpaceRolesEntry | null = null,
  locale: "en" | "tr" = "en",
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedMemberPanel
          spaceId={SPACE_ID}
          isOwner={isOwner}
          isAdmin={entry?.kind === "members" && entry.members.some((member) => member.isLocal && member.isAdmin)}
          permissions={permissions}
          entry={entry}
          moderationEntry={moderation}
          rolesEntry={roles}
          contacts={[]}
          onSnapshot={() => {}}
          onClose={() => {}}
        />
      </I18nProvider>
    </MemoryRouter>,
  );
}

function renderMeshFoot(direct: number, relayed: number, open: boolean) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <MeshFoot direct={direct} relayed={relayed} open={open} onToggle={() => {}} />
    </I18nProvider>,
  );
}

/** The name the panel gives an account: "You" on the reader's own row, else the id prefix (no friends here). */
function nameOf(accountId: string, localAccountId: string) {
  return accountId === localAccountId ? "You" : accountId.slice(0, 12);
}

function memberActionsLabel(accountId: string, localAccountId: string) {
  return `aria-label="Member actions for ${nameOf(accountId, localAccountId)}"`;
}

function manageRolesLabel(accountId: string, localAccountId: string) {
  return `aria-label="Manage roles for ${nameOf(accountId, localAccountId)}"`;
}

/** The markup of the one row naming `name`. */
function rowOf(html: string, name: string): string {
  const row = html.split('data-part="row"').find((part) => part.includes(`>${name}</span>`));
  if (row === undefined) throw new Error(`no row names ${name}`);
  return row;
}

describe("ScopedMemberPanel", () => {
  it.each(["en","tr"] as const)("Pixel's unlinked %s footer keeps actual link state without a storage caption or empty paragraph", (locale) => {
    stub.experience="pixel";
    stub.presence={sharing:true,members:readyEntry.members.map(member=>({accountId:member.accountId,online:false,lastSeenMs:null,link:null}))};
    const html=render(false,readyEntry,null,MEMBER_PERMISSIONS,null,locale);
    expect(html).toContain(locale==="en"?">No live links right now<":">Şu an canlı bağlantı yok<");
    expect(html).not.toContain('data-part="sync-line"');
    expect(html).not.toContain(locale==="en"?"Messages live on members":"Mesajlar üyelerin cihazlarında");
  });
  it.each(["en","tr"] as const)("Pixel's linked %s footer preserves direct/relay numbers without delivery promises", (locale) => {
    stub.experience="pixel";
    stub.presence={sharing:true,members:[
      {accountId:OWNER_ACCOUNT_ID,online:true,lastSeenMs:null,link:{path:"direct",rttMs:12}},
      {accountId:LOCAL_ACCOUNT_ID,online:true,lastSeenMs:null,link:null},
      {accountId:OTHER_ACCOUNT_ID,online:true,lastSeenMs:null,link:{path:"relayed",rttMs:30}},
    ]};
    const html=render(false,readyEntry,null,MEMBER_PERMISSIONS,null,locale);
    expect(html).toContain(locale==="en"?">Connected to 2 people<":">2 kişiye bağlı<");
    expect(html).toContain(locale==="en"?"1 direct, 1 through a relay.":"1 doğrudan, 1 sunucu üzerinden.");
    expect(html).not.toContain(locale==="en"?"Messages live on members":"Mesajlar üyelerin cihazlarında");
  });
  it.each(["en","tr"] as const)("unknown Pixel %s presence never becomes an observed no-link state", (locale) => {
    stub.experience="pixel";stub.presence=null;
    const html=render(false,readyEntry,null,MEMBER_PERMISSIONS,null,locale);
    expect(html).not.toContain('data-part="sync-card"');
    expect(html).not.toContain(locale==="en"?"No live links right now":"Şu an canlı bağlantı yok");
  });
  it("names every member, marks the owner, and adds no (you) or This device to the reader's row", () => {
    const html = render(false);
    expect(html).toContain(OWNER_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain(OTHER_ACCOUNT_ID.slice(0, 12));
    expect(html).not.toContain(`>${LOCAL_ACCOUNT_ID.slice(0, 12)}<`);
    expect(rowOf(html, OWNER_ACCOUNT_ID.slice(0, 12))).toMatch(/<span(?=[^>]*data-role="owner")[^>]*>Owner<\/span>/);
    const own = rowOf(html, "You");
    expect(own).not.toContain("(you)");
    expect(own).not.toContain("This device");
  });

  it("claims no one online before presence answers: one Members group, no presence dots", () => {
    const html = render(false);
    expect(html).toContain('data-section="all"');
    expect(html).not.toContain('data-section="online"');
    expect(html).not.toContain('data-part="presence"');
    expect(html).not.toContain(">Online<");
  });

  // A static render reads the applied experience's initial state: Open Sky.
  it("gives the owner the invite in the header where the concept draws it, and nobody else", () => {
    expect(render(true)).toContain('aria-label="Invite people"');
    const member = render(false);
    expect(member).not.toContain('aria-label="Invite people"');
    expect(member).toContain('aria-label="Close panel"');
  });

  // Test round 1, T29c: the header's invite follows the `invite` permission, not being the owner.
  it("gives the invite to whoever holds the invite permission, an Admin included", () => {
    // An Admin is no owner and holds every permission.
    expect(render(false, readyEntry, null, SCOPED_PERMISSIONS)).toContain('aria-label="Invite people"');
    // A member whose role grants invite alone.
    expect(render(false, readyEntry, null, [...MEMBER_PERMISSIONS, "invite"])).toContain(
      'aria-label="Invite people"',
    );
    // The other management permissions do not.
    const others = render(false, readyEntry, null, [...MEMBER_PERMISSIONS, "manage_channels", "manage_space"]);
    expect(others).not.toContain('aria-label="Invite people"');
    expect(others).toContain('aria-label="Close panel"');
  });

  it("draws a Peers panel in Night Transit and Relay, a Members panel elsewhere", () => {
    expect(getThemePack("night").memberPanel).toMatchObject({ kind: "peers", grouping: "path", foot: "service" });
    expect(getThemePack("relay").memberPanel).toMatchObject({ kind: "peers", grouping: "presence", foot: "none" });
    for (const experience of ["sky", "lens", "horizon", "pixel"] as const) {
      expect(getThemePack(experience).memberPanel.kind).toBe("members");
    }
    expect(getThemePack("sky").memberPanel.collapsible).toBe(true);
  });

  it("shows the loading state before any members entry is cached", () => {
    const html = render(false, null);
    expect(html).toContain("Loading members");
    expect(html).not.toContain(OWNER_ACCOUNT_ID.slice(0, 12));
  });

  it("shows the empty state once a successful fetch returned no members", () => {
    const html = render(false, {
      ...readyEntry,
      members: [],
    });
    expect(html).toContain("No members yet");
  });
});

// ADR 0055 plan slice S36a: kick, ban, unban and leave.
describe("ScopedMemberPanel moderation", () => {
  it("offers only the person actions on other rows before the local account's standing is known", () => {
    const html = render(false, readyEntry, null);
    // Message, Add friend, Block: every reader's, whatever the standing.
    expect(html).toContain(memberActionsLabel(OTHER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    // No Leave Space on the reader's own row yet.
    expect(html).not.toContain(memberActionsLabel(LOCAL_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).not.toContain(">Banned<");
  });

  it("gives an account that may kick or ban a menu on every other member but the owner", () => {
    const html = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(html).toContain(memberActionsLabel(LOCAL_ACCOUNT_ID, OWNER_ACCOUNT_ID));
    expect(html).toContain(memberActionsLabel(OTHER_ACCOUNT_ID, OWNER_ACCOUNT_ID));
    // The owner's own row: nothing, since the owner never leaves its own Space.
    expect(html).not.toContain(memberActionsLabel(OWNER_ACCOUNT_ID, OWNER_ACCOUNT_ID));
  });

  it("offers a member without kick or ban Leave Space on its own row and the person actions on every other", () => {
    const html = render(false, readyEntry, moderationEntry(memberStanding));
    expect(html).toContain(memberActionsLabel(LOCAL_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).toContain(memberActionsLabel(OTHER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).toContain(memberActionsLabel(OWNER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
  });

  it("keeps the banned list out of the member list, whoever the reader is (0.0.1 test #93)", () => {
    const owner = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(owner).not.toContain(">Banned<");
    expect(owner).not.toContain("Unban");
  });

  it("shows the standing's own error in the panel's notice when it could not be read", () => {
    const html = render(false, readyEntry, {
      kind: "moderation",
      status: "error",
      requestGeneration: 1,
      errorCode: "scoped_storage_unavailable",
      spaceId: SPACE_ID,
      moderation: null,
    });
    expect(html).toContain("Member actions are unavailable");
    expect(html).toContain("Local storage is unavailable on this device right now.");
    // The person actions stay; no Leave Space without the standing.
    expect(html).not.toContain(memberActionsLabel(LOCAL_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
  });
});

// ADR 0055 plan slice S36b: roles and the Admin class.
describe("ScopedMemberPanel roles and Admins", () => {
  const rolesEntry: ScopedSpaceRolesEntry = {
    kind: "roles",
    status: "ready",
    requestGeneration: 1,
    errorCode: null,
    spaceId: SPACE_ID,
    offers: [],
    roles: [
      {
        roleId: MODERATORS_ROLE_ID,
        name: "Moderators",
        permissions: ["ban", "kick", "manage_roles"],
        color: null,
        badge: null,
        hoist: false,
        memberCount: 1,
      },
      {
        roleId: HELPERS_ROLE_ID,
        name: "Helpers",
        permissions: ["delete_others_messages"],
        color: null,
        badge: null,
        hoist: false,
        memberCount: 0,
      },
    ],
  };

  /** The owner, an Admin, a Moderators holder and a member with no role, as `localAccountId` sees them. */
  function membersSeenBy(localAccountId: string): ScopedSpaceMembersEntry {
    const row = (accountId: string, isAdmin: boolean, roleIds: string[]) => ({
      accountId,
      isOwner: accountId === OWNER_ACCOUNT_ID,
      isLocal: accountId === localAccountId,
      displayName: null,
      membershipOperationId: accountId,
      isAdmin,
      roleIds,
      hasAvatar: false,
      photoHash: null,
      profileRevision: null,
      automated: false,
    });
    return {
      ...readyEntry,
      members: [
        row(OWNER_ACCOUNT_ID, false, []),
        row(ADMIN_ACCOUNT_ID, true, []),
        row(LOCAL_ACCOUNT_ID, false, [MODERATORS_ROLE_ID]),
        row(OTHER_ACCOUNT_ID, false, []),
      ],
    };
  }

  /** The Moderators holder's own standing: its role gives it `manage_roles`, `kick` and `ban`. */
  const moderatorPermissions: readonly ScopedPermission[] = [
    "ban",
    "kick",
    "manage_roles",
    "send_message",
    "view_channel",
  ];
  const moderatorStanding: ScopedSpaceModeration = {
    canKick: true,
    canBan: true,
    canUnban: false,
    canLeave: true,
    canPurge: false,
    canPrune: false,
    canSetNewMemberWait: false,
    newMemberWaitMinutes: 0,
    canTimeOut: false,
    canSetJoinGuard: false,
    lockdown: false,
    joinMaxJoins: 0,
    joinPerMinutes: 0,
    timedOut: [],
  };

  it("tags an Admin, and a member by the first role they hold", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(rowOf(html, ADMIN_ACCOUNT_ID.slice(0, 12))).toMatch(/<span(?=[^>]*data-role="admin")[^>]*>Admin<\/span>/);
    expect(rowOf(html, LOCAL_ACCOUNT_ID.slice(0, 12))).toContain(">Moderators<");
    // Nobody holds Helpers, so no row names it.
    expect(html).not.toContain(">Helpers<");
    expect(rowOf(html, OTHER_ACCOUNT_ID.slice(0, 12))).not.toContain('data-part="role"');
  });

  it("names no role before the Space's roles are known", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      null,
    );
    expect(html).not.toContain(">Moderators<");
    expect(html).toContain(">Admin<");
  });

  it("offers a manage_roles holder Manage roles on its own and other regular rows", () => {
    const html = render(
      false,
      membersSeenBy(LOCAL_ACCOUNT_ID),
      moderationEntry(moderatorStanding),
      moderatorPermissions,
      rolesEntry,
    );
    expect(html).toContain(manageRolesLabel(OTHER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(LOCAL_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(OWNER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(ADMIN_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
  });

  it("offers the owner Manage roles on its own and Admin rows too", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(html).toContain(manageRolesLabel(LOCAL_ACCOUNT_ID, OWNER_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(OTHER_ACCOUNT_ID, OWNER_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(OWNER_ACCOUNT_ID, OWNER_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(ADMIN_ACCOUNT_ID, OWNER_ACCOUNT_ID));
  });

  it("offers an Admin roles on Admin rows while keeping the owner protected", () => {
    const html = render(
      false,
      membersSeenBy(ADMIN_ACCOUNT_ID),
      moderationEntry(moderatorStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(html).toContain(manageRolesLabel(ADMIN_ACCOUNT_ID, ADMIN_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(OTHER_ACCOUNT_ID, ADMIN_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(OWNER_ACCOUNT_ID, ADMIN_ACCOUNT_ID));
  });

  it("offers no role control to a member without manage_roles", () => {
    const html = render(
      false,
      membersSeenBy(OTHER_ACCOUNT_ID),
      moderationEntry(memberStanding),
      MEMBER_PERMISSIONS,
      rolesEntry,
    );
    expect(html).not.toContain("Manage roles for");
    expect(html).toContain(">Moderators<");
  });

  it("gives every other row the person actions, whoever reads it", () => {
    const moderator = render(
      false,
      membersSeenBy(LOCAL_ACCOUNT_ID),
      moderationEntry(moderatorStanding),
      moderatorPermissions,
      rolesEntry,
    );
    // Every row has the person actions; which gated ones an Admin's row offers is
    // `scopedMemberMenuActions`'s rule (scopedRoleModel.test.ts, ScopedMemberRow.test.tsx).
    expect(moderator).toContain(memberActionsLabel(ADMIN_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(moderator).toContain(memberActionsLabel(OTHER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(moderator).toContain(memberActionsLabel(OWNER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));

    const owner = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(owner).toContain(memberActionsLabel(ADMIN_ACCOUNT_ID, OWNER_ACCOUNT_ID));
  });
});

// The per-look paths, with presence answered: owner direct, the other member through a relay.
describe("ScopedMemberPanel in each concept", () => {
  const presence: ScopedSpacePresence = {
    sharing: true,
    members: [
      { accountId: OWNER_ACCOUNT_ID, online: true, lastSeenMs: null, link: { path: "direct", rttMs: 24 } },
      { accountId: LOCAL_ACCOUNT_ID, online: true, lastSeenMs: null, link: null },
      { accountId: OTHER_ACCOUNT_ID, online: true, lastSeenMs: null, link: { path: "relayed", rttMs: 148 } },
    ],
  };

  it("leaves the avatar corner clear when sharing an activity on Threshold", () => {
    stub.experience = "terminal";
    stub.presence = presence;
    expect(render(false)).toContain('data-part="presence"');
    stub.presence = {
      ...presence,
      members: presence.members.map((member) => ({
        ...member,
        activity: { kind: "using", name: "Google Chrome", startedAtMs: null },
      })),
    };
    const html = render(false);
    expect(html).toContain("In Google Chrome");
    expect(html).not.toContain('data-part="presence"');
  });

  it("draws Night Transit's Peers panel: the link map, the path groups and the service foot", () => {
    stub.experience = "night";
    stub.presence = presence;
    const html = render(false);
    expect(html).toContain('data-kind="peers"');
    expect(html).toContain(">Connections<");
    expect(html).toContain('data-part="map"');
    expect(html).toContain('data-section="direct"');
    expect(html).toContain('data-section="relayed"');
    expect(html).toContain('data-section="reachable"');
    expect(html).toContain('data-foot="service"');
    expect(html).toContain("24 ms");
  });

  it("draws Relay's Peers panel: the link map and the online count, no path column, no foot", () => {
    stub.experience = "relay";
    stub.presence = presence;
    const html = render(false);
    expect(html).toContain('data-kind="peers"');
    expect(html).toContain('data-part="map"');
    expect(html).toContain('data-section="online"');
    expect(html).not.toContain('data-part="foot"');
    expect(html).toMatch(/data-part="count"[^>]*>3 online · 3 total</);
    expect(html).not.toContain('data-part="kicker"');
    expect(html).not.toContain("<b>Direct</b>");
    expect(html).not.toContain("<b>Relay</b>");
  });

  it("draws a Members panel elsewhere: no map, grouped by presence, the concept's foot", () => {
    stub.experience = "horizon";
    stub.presence = presence;
    const html = render(false);
    expect(html).toContain('data-kind="members"');
    expect(html).not.toContain('data-part="map"');
    expect(html).toContain('data-section="online"');
    expect(html).toContain('data-foot="mesh"');
    expect(html).toContain("Connected to 2 people");
  });

  it("draws at most twelve sessions on Horizon's open mesh card and counts the rest as +N", () => {
    const card = (direct: number, relayed: number) =>
      renderMeshFoot(direct, relayed, true).split('data-part="sync-card"')[1] ?? "";
    const html = card(12, 3);
    expect(html.split('data-part="mesh-node"').length - 1).toBe(12);
    expect(html).toMatch(/data-part="mesh-more"[^>]*>\+3</);
    // A few sessions draw them all and no +N; the row's glyph never counts past its drawing.
    const few = card(1, 1);
    expect(few.split('data-part="mesh-node"').length - 1).toBe(2);
    expect(few).not.toContain('data-part="mesh-more"');
    expect(renderMeshFoot(12, 3, false)).not.toContain('data-part="mesh-more"');
  });

  it("folds Horizon's sync foot to one closed row that says every session, the card left out", () => {
    stub.experience = "horizon";
    const others = Array.from({ length: 15 }, (_unused, index) => (index + 1).toString(16).padStart(64, "5"));
    const entry: ScopedSpaceMembersEntry = {
      ...readyEntry,
      members: [
        readyEntry.members[1],
        ...others.map((accountId) => ({ ...readyEntry.members[2], accountId, membershipOperationId: accountId })),
      ],
    };
    stub.presence = {
      sharing: true,
      members: [
        { accountId: LOCAL_ACCOUNT_ID, online: true, lastSeenMs: null, link: null },
        ...others.map((accountId, index) => ({
          accountId,
          online: true,
          lastSeenMs: null,
          link: { path: index < 12 ? ("direct" as const) : ("relayed" as const), rttMs: 20 + index },
        })),
      ],
    };
    const html = render(false, entry);
    const foot = html.split('data-foot="mesh"')[1] ?? "";
    expect(foot).toMatch(/<button type="button"[^>]*data-part="mesh-summary"[^>]*aria-expanded="false"/);
    expect(foot).not.toContain("aria-controls");
    expect(foot).toContain(">Connected to 15 people<");
    expect(foot).toContain(">12 direct<");
    expect(foot).toContain(">3 through a relay<");
    expect(foot).not.toContain("End-to-end encrypted");
    expect(foot).not.toContain('data-part="sync-card"');
    // The row's glyph draws the same capped mesh, small.
    expect(foot).toContain('data-size="glyph"');
    expect(foot.split('data-part="mesh-node"').length - 1).toBe(12);
  });

  it("keeps the row to its links, and opens the card it controls", () => {
    const closed = renderMeshFoot(1, 0, false);
    expect(closed).toContain(">Connected to 1 person<");
    expect(closed).toContain(">1 direct<");
    expect(closed).not.toContain("End-to-end encrypted");
    expect(closed).not.toContain("data-open");
    // With nothing linked the row says so, without a "0 direct".
    const alone = renderMeshFoot(0, 0, false);
    expect(alone).toContain(">No live links right now<");
    expect(alone).not.toContain("0 direct");
    const open = renderMeshFoot(1, 0, true);
    expect(open).toContain("data-open");
    const controls = open.match(/aria-expanded="true" aria-controls="([^"]+)"/)?.[1];
    expect(controls).toBeDefined();
    expect(open).toContain(`<section id="${controls}" data-scope="space-members" data-part="sync-card"`);
    expect(open).not.toContain("End-to-end encrypted");
  });

  it("collapses Open Sky's card to who is here once presence answers, with Show all", () => {
    stub.presence = presence;
    const html = render(false);
    expect(html).toContain("data-collapsed");
    expect(html).toContain(">Here now<");
    expect(html).not.toContain('data-part="head"');
    expect(html).toContain("Show all 3 members");
  });
});

// Relay's "Waiting for peers" note, and the reader's own row while its network row reads offline
// (as while a network restarts) beside a peer that is online over a direct path.
describe("ScopedMemberPanel's Waiting for peers note", () => {
  const NOTE = "Waiting for members.";

  /** The reader's own network row reads `own`; the owner is online over a direct path when `peer`. */
  function answer(own: boolean, peer: boolean): ScopedSpacePresence {
    return {
      sharing: true,
      members: [
        { accountId: LOCAL_ACCOUNT_ID, online: own, lastSeenMs: null, link: null },
        {
          accountId: OWNER_ACCOUNT_ID,
          online: peer,
          lastSeenMs: peer ? null : 5,
          link: peer ? { path: "direct", rttMs: 289 } : null,
        },
        { accountId: OTHER_ACCOUNT_ID, online: false, lastSeenMs: null, link: null },
      ],
    };
  }

  it("shows in Relay once nobody but the reader has been online for the whole delay", () => {
    stub.experience = "relay";
    stub.presence = answer(true, false);
    stub.delayElapsed = true;
    const html = render(false);
    expect(html).toContain(NOTE);
    expect(html).toContain("is reachable right now.");
    expect(html).toContain('data-part="note"');
  });
  it.each(["en","tr"] as const)("Relay's %s delayed detail concerns current reachability without a future-sync promise", (locale) => {
    stub.experience="relay";stub.presence=answer(true,false);stub.delayElapsed=true;
    const html=render(false,readyEntry,null,MEMBER_PERMISSIONS,null,locale);
    expect(html).toContain(locale==="en"?"Waiting for members.":"Üyeler bekleniyor.");
    expect(html).toContain(locale==="en"?"No one is reachable right now.":"Şu an kimseye ulaşılamıyor.");
    expect(html).not.toContain(locale==="en"?"Everything you write":"Yazdığın her şey");
  });

  it("stays away before the delay has gone by, and before presence answers", () => {
    stub.experience = "relay";
    stub.presence = answer(true, false);
    expect(render(false)).not.toContain(NOTE);
    stub.presence = null;
    stub.delayElapsed = true;
    expect(render(false)).not.toContain(NOTE);
  });

  it("stays away while a peer is online, whatever the reader's own network row reads", () => {
    stub.experience = "relay";
    stub.delayElapsed = true;
    for (const own of [true, false]) {
      stub.presence = answer(own, true);
      const html = render(false);
      expect(html).not.toContain(NOTE);
      expect(html).toContain("289 ms");
    }
  });

  it("is Relay's alone", () => {
    stub.presence = answer(true, false);
    stub.delayElapsed = true;
    for (const experience of ["sky", "lens", "horizon", "pixel", "night"] as const) {
      stub.experience = experience;
      expect(render(false)).not.toContain(NOTE);
    }
  });

  it("keeps the reader's own row in Online, above the Offline heading, while its network row reads offline", () => {
    stub.experience = "relay";
    stub.presence = answer(false, true);
    const html = render(false);
    const own = html.indexOf(`data-account-id="${LOCAL_ACCOUNT_ID}"`);
    expect(html).toContain(`data-account-id="${LOCAL_ACCOUNT_ID}" data-presence="online"`);
    expect(html.indexOf('data-section="online"')).toBeLessThan(own);
    expect(own).toBeLessThan(html.indexOf('data-section="offline"'));
    // The owner and the reader are online; the third member is not.
    expect(html).toMatch(/data-part="count"[^>]*>2 online · 3 total</);
  });
});

describe("ScopedMemberSections windowing", () => {
  const members: ScopedSpaceMember[] = Array.from({ length: 200 }, (_unused, index) => ({
    accountId: index.toString(16).padStart(64, "0"),
    displayName: null,
    isOwner: index === 0,
    isLocal: false,
    membershipOperationId: index.toString(16).padStart(64, "1"),
    isAdmin: false,
    roleIds: [],
    hasAvatar: false,
    photoHash: null,
    profileRevision: null,
    automated: false,
  }));
  const naming = {
    localAccountId: LOCAL_ACCOUNT_ID,
    localName: null,
    youLabel: "You",
    contacts: [],
    memberNames: new Map(),
  };
  const metrics = getThemePack("lens").memberPanel.metrics;

  /** The 200 members' list under `presence`, and its markup as the windowed list renders it. */
  function renderWindowed(presence: ScopedSpacePresence | null) {
    const items = memberListItems(
      memberSections(memberViews(members, presence, naming, []), "presence", "en", []),
    );
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberSections
          items={items}
          metrics={metrics}
          experience="lens"
          reducedMotion={false}
          label="Members"
          headLabel={(head) => `${head.section} ${head.count}`}
          context={{
            spaceId: SPACE_ID,
            standing: { isOwner: false, permissions: MEMBER_PERMISSIONS },
            moderation: null,
            rolesEntry: null,
            held: MEMBER_PERMISSIONS,
            hidingSelf: false,
            onModerate: () => {},
            onTransfer: () => {},
            relationOf: () => null,
            onRelation: () => {},
            sendingFriendRequests: new Set(),
          }}
        />
      </I18nProvider>,
    );
    return { items, html };
  }

  it("windows 200 members: a first window of rows in a list as tall as all of them", () => {
    const { items, html } = renderWindowed(null);
    expect(items).toHaveLength(201);
    expect(html).toContain("data-windowed");
    expect(html).toContain(`height:${metrics.head + 200 * metrics.row}px`);
    const rows = html.split('data-part="row"').length - 1;
    expect(rows).toBeGreaterThan(10);
    expect(rows).toBeLessThan(40);
    // Placed by transform from the model's offsets, not in flow.
    expect(html).toContain(`transform:translateY(${metrics.head}px)`);
  });

  it("places every rendered item at the model's offset, none over another, once a group changes", () => {
    // Five members online, the other 195 Offline: a second heading inside the first window.
    const answer = (online: number): ScopedSpacePresence => ({
      sharing: true,
      members: members.slice(0, online).map((member) => ({
        accountId: member.accountId,
        online: true,
        lastSeenMs: null,
        link: null,
      })),
    });
    for (const online of [5, 12, 30]) {
      const { items, html } = renderWindowed(answer(online));
      const offsets = memberItemOffsets(items, metrics);
      expect(items.map((item) => item.kind === "head" && item.section)).toContain("offline");
      // The first heading is the pinned one and sits in flow; every other item carries its offset.
      const placed = [
        ...html.matchAll(/data-part="(?:row|head)"[^>]*style="[^"]*transform:translateY\((\d+(?:\.\d+)?)px\)/g),
      ].map((match) => Number(match[1]));
      expect(placed.length).toBeGreaterThan(10);
      expect(placed).toEqual(offsets.slice(1, 1 + placed.length));
      placed.forEach((offset, index) => {
        if (index > 0) expect(offset).toBeGreaterThan(placed[index - 1] ?? Infinity);
      });
    }
  });
});

describe("bots in the member list (docs/design/bot-accounts.md)", () => {
  afterEach(() => {
    paging.current = null;
  });

  /** The ready list with the owner's account declared automated. */
  const withBot: ScopedSpaceMembersEntry = {
    ...readyEntry,
    members: readyEntry.members.map((row) =>
      row.accountId === OWNER_ACCOUNT_ID ? { ...row, automated: true } : row,
    ),
  };

  it("draws the BOT badge in the bot's row alone, on its name line", () => {
    const html = render(false, withBot);
    const bot = rowOf(html, nameOf(OWNER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(bot).toContain('data-scope="bot-badge"');
    const name = bot.indexOf('data-part="name"');
    expect(name).toBeGreaterThan(-1);
    expect(bot.indexOf('data-scope="bot-badge"')).toBeGreaterThan(name);
    for (const row of withBot.members.filter((one) => one.accountId !== OWNER_ACCOUNT_ID)) {
      expect(rowOf(html, nameOf(row.accountId, LOCAL_ACCOUNT_ID))).not.toContain('data-scope="bot-badge"');
    }
    expect(render(false)).not.toContain('data-scope="bot-badge"');
    expect(bot).not.toContain('data-scope="ai-badge"');
  });

  it("draws the AI badge after the BOT badge for a bot an AI model operates (docs/design/bot-mcp.md 5.8)", () => {
    const operated: ScopedSpaceMembersEntry = {
      ...withBot,
      members: withBot.members.map((row) =>
        row.accountId === OWNER_ACCOUNT_ID ? { ...row, aiOperated: true } : row,
      ),
    };
    const bot = rowOf(render(false, operated), nameOf(OWNER_ACCOUNT_ID, LOCAL_ACCOUNT_ID));
    expect(bot.indexOf('data-scope="ai-badge"')).toBeGreaterThan(bot.indexOf('data-scope="bot-badge"'));
  });

  it("puts the people and bot breakdown on the count's hover tip, and draws no bots row", () => {
    paging.current = { next: null, total: withBot.members.length, bots: 1 };
    const html = render(false, withBot);
    const header = html.slice(html.indexOf('data-part="header"'), html.indexOf("</header>"));
    const countStart = header.indexOf('data-part="count"');
    const count = header.slice(countStart, header.indexOf(">", countStart) + 1);
    expect(count).toContain('data-tooltip="description"');
    expect(count).toContain('tabindex="0"');
    expect(header).not.toContain('data-part="bots-row"');
    expect(html).not.toContain('data-part="bots-row"');
    expect(html).not.toContain('data-part="bots"');
    // The tip's copy, opened by hover or focus through HubTooltip, names both kinds of member.
    expect(memberCountBreakdown(withBot.members.length, 1, enCatalog.spaceAdmin)).toBe(
      "3 members (2 people · 1 bot)",
    );
    expect(memberCountBreakdown(withBot.members.length, 1, trCatalog.spaceAdmin)).toBe(
      "3 üye (2 kişi · 1 bot)",
    );
    // With no bots the tip would only repeat the count, so the count stays a plain readout.
    expect(memberCountBreakdown(withBot.members.length, 0, enCatalog.spaceAdmin)).toBeNull();
    paging.current = { next: null, total: readyEntry.members.length, bots: 0 };
    const plain = render(false);
    const plainStart = plain.indexOf('data-part="count"');
    expect(plain.slice(plainStart, plain.indexOf(">", plainStart) + 1)).not.toContain("data-tooltip");
    expect(plain).not.toContain('data-part="bots-row"');
  });
});
