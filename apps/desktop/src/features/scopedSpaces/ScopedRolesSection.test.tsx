import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedRolesSection } from "./ScopedRolesSection";
import { ScopedSpaceSettingsPanel } from "./ScopedSpaceSettingsPanel";
import type { ScopedQueryEntry, ScopedSpaceRolesEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);

const ROLES: ScopedSpaceRolesEntry = {
  kind: "roles",
  spaceId: SPACE_ID,
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  roles: [
    {
      roleId: "1".repeat(64),
      name: "Moderators",
      permissions: ["ban", "kick", "unban"],
      memberCount: 2,
    },
    { roleId: "2".repeat(64), name: "Greeters", permissions: [], memberCount: 1 },
  ],
};

function renderSection(entry: ScopedQueryEntry | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedRolesSection spaceId={SPACE_ID} entry={entry} held={SCOPED_PERMISSIONS} />
    </I18nProvider>,
  );
}

function renderSettings(isOwner: boolean, permissions: readonly ScopedPermission[]) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedSpaceSettingsPanel
        spaceId={SPACE_ID}
        spaceName="Design"
        avatar={null}
        isOwner={isOwner}
        permissions={permissions}
        channels={[]}
        categories={[]}
        requestsEntry={null}
        rolesEntry={ROLES}
        onClose={() => {}}
      />
    </I18nProvider>,
  );
}

describe("ScopedRolesSection", () => {
  it("lists every role with a short permission summary and its member count", () => {
    const html = renderSection(ROLES);
    expect(html).toContain(">Roles<");
    expect(html).toContain(">Moderators<");
    // Display order: kick, ban, unban -- two named, the rest counted.
    expect(html).toContain("Remove members, Ban members +1 more");
    expect(html).toContain("2 members");
    expect(html).toContain(">Greeters<");
    expect(html).toContain("No permissions");
    expect(html).toContain("1 member");
  });

  it("offers Create role, and Edit and Delete naming each role", () => {
    const html = renderSection(ROLES);
    expect(html).toContain("Create role");
    expect(html).toContain('aria-label="Edit Moderators"');
    expect(html).toContain('aria-label="Delete Moderators"');
    expect(html).toContain('aria-label="Delete Greeters"');
    // No confirmation or form is open until one is chosen.
    expect(html).not.toContain("Delete the Moderators role?");
    expect(html).not.toContain("Create a role");
  });

  it("shows loading, empty and error states", () => {
    expect(renderSection(null)).toContain("Loading roles…");
    expect(renderSection({ ...ROLES, roles: [] })).toContain("No roles yet.");
    const failed = renderSection({
      ...ROLES,
      status: "error",
      roles: [],
      errorCode: "scoped_storage_unavailable",
    });
    expect(failed).toContain("Local storage is unavailable on this device right now.");
    expect(failed).toContain(">Retry<");
  });
});

describe("ScopedSpaceSettingsPanel roles gating", () => {
  it("gives the owner its own sections and the Roles section", () => {
    const html = renderSettings(true, SCOPED_PERMISSIONS);
    expect(html).toContain("Manage categories");
    expect(html).toContain("Who can join");
    expect(html).toContain(">Roles<");
  });

  it("gives a member holding manage_roles only the Roles section", () => {
    const html = renderSettings(false, ["manage_roles", "send_message", "view_channel"]);
    expect(html).toContain(">Roles<");
    expect(html).toContain(">Moderators<");
    expect(html).not.toContain("Manage categories");
    expect(html).not.toContain("Who can join");
    expect(html).not.toContain("Pending requests");
  });

  it("shows no Roles section to an account without manage_roles", () => {
    const html = renderSettings(false, ["send_message", "view_channel"]);
    expect(html).not.toContain(">Roles<");
    expect(html).not.toContain("Moderators");
  });
});
