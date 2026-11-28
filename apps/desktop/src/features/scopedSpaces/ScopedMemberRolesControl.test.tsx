import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import type { ScopedSpaceMember } from "../../bridge/scopedSpacesBridge";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedMemberHeldRoles, ScopedMemberRolesControl, ScopedMemberRolesList } from "./ScopedMemberRolesControl";
import type { ScopedQueryEntry, ScopedSpaceRolesEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);
const MODERATORS_ROLE_ID = "1".repeat(64);
const HELPERS_ROLE_ID = "2".repeat(64);
const KEEPERS_ROLE_ID = "3".repeat(64);

const MEMBER: ScopedSpaceMember = {
  accountId: "d".repeat(64),
  isOwner: false,
  isLocal: false,
  displayName: null,
  membershipOperationId: "e".repeat(64),
  isAdmin: false,
  roleIds: [MODERATORS_ROLE_ID],
  hasAvatar: false,
  photoHash: null,
  profileRevision: null,
  automated: false,
};

/** The local account holds `manage_roles` and the moderation bits, but not `manage_channels`. */
const HELD: readonly ScopedPermission[] = [
  "ban",
  "delete_others_messages",
  "kick",
  "manage_roles",
  "send_message",
  "view_channel",
];

const ROLES: ScopedSpaceRolesEntry = {
  kind: "roles",
  spaceId: SPACE_ID,
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  offers: [],
  roles: [
    {
      roleId: MODERATORS_ROLE_ID,
      name: "Moderators",
      permissions: ["ban", "kick"],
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
    {
      roleId: KEEPERS_ROLE_ID,
      name: "Keepers",
      permissions: ["manage_channels"],
      color: null,
      badge: null,
      hoist: false,
      memberCount: 0,
    },
  ],
};

it("shows every held role in rank order without offering assignments", () => {
  const html = renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedMemberHeldRoles roles={ROLES.roles} />
    </I18nProvider>,
  );
  expect(html.indexOf(">Moderators<")).toBeLessThan(html.indexOf(">Helpers<"));
  expect(html.indexOf(">Helpers<")).toBeLessThan(html.indexOf(">Keepers<"));
  expect(html).not.toContain("<input");
  expect(html).not.toContain("<button");
});

function renderList({
  member = MEMBER,
  rolesEntry = ROLES,
  pendingRoleId = null,
  errorCode = null,
}: {
  member?: ScopedSpaceMember;
  rolesEntry?: ScopedQueryEntry | null;
  pendingRoleId?: string | null;
  errorCode?: string | null;
} = {}) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedMemberRolesList
        member={member}
        rolesEntry={rolesEntry}
        held={HELD}
        pendingRoleId={pendingRoleId}
        errorCode={errorCode}
        onToggle={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of the one role row naming `name`. */
function roleRow(html: string, name: string): string {
  const row = html.split("<li").find((part) => part.includes(`>${name}<`));
  if (row === undefined) throw new Error(`no row names ${name}`);
  return row;
}

describe("ScopedMemberRolesList", () => {
  it("checks the roles the member holds and leaves the others unchecked", () => {
    const html = renderList();
    expect(roleRow(html, "Moderators")).toContain('checked=""');
    expect(roleRow(html, "Helpers")).not.toContain('checked=""');
    expect(roleRow(html, "Moderators")).not.toContain('disabled=""');
    expect(roleRow(html, "Helpers")).not.toContain('disabled=""');
  });

  it("disables giving a role that carries a permission the local account lacks, with a hint", () => {
    const keepers = roleRow(renderList(), "Keepers");
    expect(keepers).toContain('disabled=""');
    expect(keepers).toContain('data-disabled="true"');
    expect(keepers).toContain("It has a permission you don&#x27;t hold.");
    expect(keepers).toContain("aria-describedby=");
  });

  it("still lets a role the local account could not give be taken off", () => {
    const keeper = { ...MEMBER, roleIds: [KEEPERS_ROLE_ID] };
    const keepers = roleRow(renderList({ member: keeper }), "Keepers");
    expect(keepers).toContain('checked=""');
    expect(keepers).not.toContain('disabled=""');
    expect(keepers).not.toContain("you don&#x27;t hold");
  });

  it("disables every other role while one toggle runs, and marks the one running busy", () => {
    const html = renderList({ pendingRoleId: HELPERS_ROLE_ID });
    expect(roleRow(html, "Moderators")).toContain('disabled=""');
    const helpers = roleRow(html, "Helpers");
    expect(helpers).toContain('aria-disabled="true"');
    expect(helpers).toContain('aria-busy="true"');
    expect(helpers).toContain("Saving…");
    expect(roleRow(html, "Moderators")).not.toContain("Saving…");
  });

  it("shows the backend's typed refusal in place", () => {
    const html = renderList({ errorCode: "scoped_rejected" });
    expect(html).toContain('role="alert"');
    expect(html).toContain("The Space rejected this action.");
  });

  it("shows loading before the roles are known, and a pointer to settings when there are none", () => {
    expect(renderList({ rolesEntry: null })).toContain("Loading roles…");
    expect(renderList({ rolesEntry: { ...ROLES, roles: [] } })).toContain(
      "No roles yet. Create one in Space settings.",
    );
  });

  it("shows the roles' own error when they could not be read", () => {
    const html = renderList({
      rolesEntry: { ...ROLES, status: "error", roles: [], errorCode: "scoped_not_member" },
    });
    expect(html).toContain("You are not a member of this Space.");
  });
});

describe("ScopedMemberRolesControl", () => {
  it("renders a closed Manage roles trigger naming the member", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedMemberRolesControl
          spaceId={SPACE_ID}
          member={MEMBER}
          name="Aiko Tanaka"
          rolesEntry={ROLES}
          held={HELD}
          tabIndex={0}
        />
      </I18nProvider>,
    );
    expect(html).toContain('aria-label="Manage roles for Aiko Tanaka"');
    expect(html).toContain('aria-haspopup="dialog"');
    expect(html).toContain('aria-expanded="false"');
    // Closed: no role is listed until it opens.
    expect(html).not.toContain("Moderators");
  });
});
