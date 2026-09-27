import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";

import type { ScopedSpaceModeration } from "../../bridge/scopedModerationBridge";
import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMemberPanel } from "./ScopedMemberPanel";
import type {
  ScopedSpaceMembersEntry,
  ScopedSpaceModerationEntry,
  ScopedSpaceRolesEntry,
} from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const OWNER_ACCOUNT_ID = "b".repeat(64);
const LOCAL_ACCOUNT_ID = "c".repeat(64);
const OTHER_ACCOUNT_ID = "d".repeat(64);
const BANNED_ACCOUNT_ID = "e".repeat(64);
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
    },
    {
      accountId: LOCAL_ACCOUNT_ID,
      isOwner: false,
      isLocal: true,
      displayName: null,
      membershipOperationId: "o2".padEnd(64, "0"),
      isAdmin: false,
      roleIds: [],
    },
    {
      accountId: OTHER_ACCOUNT_ID,
      isOwner: false,
      isLocal: false,
      displayName: null,
      membershipOperationId: "o3".padEnd(64, "0"),
      isAdmin: false,
      roleIds: [],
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
  bans: [{ accountId: BANNED_ACCOUNT_ID, banOperationIds: ["f".repeat(64)] }],
};

const memberStanding: ScopedSpaceModeration = {
  canKick: false,
  canBan: false,
  canUnban: false,
  canLeave: true,
  bans: [],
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
) {
  return renderToStaticMarkup(
    <MemoryRouter>
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberPanel
          spaceId={SPACE_ID}
          isOwner={isOwner}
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

function memberActionsLabel(accountId: string) {
  return `aria-label="Member actions for ${accountId.slice(0, 12)}"`;
}

function manageRolesLabel(accountId: string) {
  return `aria-label="Manage roles for ${accountId.slice(0, 12)}"`;
}

describe("ScopedMemberPanel", () => {
  it("marks the owner and the local account among the member list", () => {
    const html = render(false);
    expect(html).toContain(OWNER_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain(LOCAL_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain(OTHER_ACCOUNT_ID.slice(0, 12));
    expect(html).toContain("Owner");
    expect(html).toContain("This device");
  });

  it("hides the invite-creation surface for a member who is not the owner", () => {
    const html = render(false);
    expect(html).not.toContain("Invite someone");
  });

  it("shows the invite-creation surface for the owner", () => {
    const html = render(true);
    expect(html).toContain("Invite someone");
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
  it("offers no moderation control before the local account's standing is known", () => {
    const html = render(false, readyEntry, null);
    expect(html).not.toContain("Member actions for");
    expect(html).not.toContain("Leave Space");
    expect(html).not.toContain("Banned");
  });

  it("gives an account that may kick or ban a menu on every other member but the owner", () => {
    const html = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(html).toContain(memberActionsLabel(LOCAL_ACCOUNT_ID));
    expect(html).toContain(memberActionsLabel(OTHER_ACCOUNT_ID));
    expect(html).not.toContain(memberActionsLabel(OWNER_ACCOUNT_ID));
    // The owner never leaves its own Space.
    expect(html).not.toContain("Leave Space");
  });

  it("offers a member without kick or ban only Leave Space, on its own row", () => {
    const html = render(false, readyEntry, moderationEntry(memberStanding));
    expect(html).toContain(">Leave Space<");
    expect(html).not.toContain("Member actions for");
  });

  it("shows the Banned section with Unban only to an account that may unban", () => {
    const owner = render(true, ownerViewEntry, moderationEntry(ownerStanding));
    expect(owner).toContain(">Banned<");
    expect(owner).toContain(BANNED_ACCOUNT_ID.slice(0, 12));
    expect(owner).toContain(`aria-label="Unban ${BANNED_ACCOUNT_ID.slice(0, 12)}"`);

    const member = render(false, readyEntry, moderationEntry(memberStanding));
    expect(member).not.toContain(">Banned<");
    expect(member).not.toContain("Unban");
  });

  it("tells an unbanner when no one is banned", () => {
    const html = render(true, ownerViewEntry, moderationEntry({ ...ownerStanding, bans: [] }));
    expect(html).toContain(">Banned<");
    expect(html).toContain("No one is banned.");
  });

  it("shows the standing's own error beside the list when it could not be read", () => {
    const html = render(false, readyEntry, {
      kind: "moderation",
      status: "error",
      requestGeneration: 1,
      errorCode: "scoped_storage_unavailable",
      spaceId: SPACE_ID,
      moderation: null,
    });
    expect(html).toContain("Local storage is unavailable on this device right now.");
    expect(html).not.toContain("Leave Space");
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
    roles: [
      {
        roleId: MODERATORS_ROLE_ID,
        name: "Moderators",
        permissions: ["ban", "kick", "manage_roles"],
        memberCount: 1,
      },
      {
        roleId: HELPERS_ROLE_ID,
        name: "Helpers",
        permissions: ["delete_others_messages"],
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
    bans: [],
  };

  it("badges an Admin and every role a member holds, by the role's name", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(html).toContain("scoped-member-badge-admin");
    expect(html).toContain(">Admin<");
    expect(html).toContain(`aria-label="Roles held by ${LOCAL_ACCOUNT_ID.slice(0, 12)}"`);
    expect(html).toContain(">Moderators<");
    // Nobody holds Helpers, so no row names it.
    expect(html).not.toContain("Helpers");
    expect(html).not.toContain(`Roles held by ${OTHER_ACCOUNT_ID.slice(0, 12)}`);
  });

  it("names no role before the Space's roles are known", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      null,
    );
    expect(html).not.toContain("Roles held by");
    expect(html).toContain(">Admin<");
  });

  it("offers a manage_roles holder Manage roles on every row but its own, the owner's and an Admin's", () => {
    const html = render(
      false,
      membersSeenBy(LOCAL_ACCOUNT_ID),
      moderationEntry(moderatorStanding),
      moderatorPermissions,
      rolesEntry,
    );
    expect(html).toContain(manageRolesLabel(OTHER_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(LOCAL_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(OWNER_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(ADMIN_ACCOUNT_ID));
  });

  it("offers the owner Manage roles on every row but its own and an Admin's", () => {
    const html = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(html).toContain(manageRolesLabel(LOCAL_ACCOUNT_ID));
    expect(html).toContain(manageRolesLabel(OTHER_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(OWNER_ACCOUNT_ID));
    expect(html).not.toContain(manageRolesLabel(ADMIN_ACCOUNT_ID));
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

  it("keeps kick and ban off an Admin's row for anyone but the owner", () => {
    const moderator = render(
      false,
      membersSeenBy(LOCAL_ACCOUNT_ID),
      moderationEntry(moderatorStanding),
      moderatorPermissions,
      rolesEntry,
    );
    expect(moderator).not.toContain(memberActionsLabel(ADMIN_ACCOUNT_ID));
    expect(moderator).toContain(memberActionsLabel(OTHER_ACCOUNT_ID));
    expect(moderator).not.toContain(memberActionsLabel(OWNER_ACCOUNT_ID));

    const owner = render(
      true,
      membersSeenBy(OWNER_ACCOUNT_ID),
      moderationEntry(ownerStanding),
      SCOPED_PERMISSIONS,
      rolesEntry,
    );
    expect(owner).toContain(memberActionsLabel(ADMIN_ACCOUNT_ID));
  });
});
