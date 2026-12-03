import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedRolesSection } from "./ScopedRolesSection";
import { canOpenSpaceSettings, spaceSettingsSections } from "./ScopedSpaceSettingsSections";
import type { ScopedQueryEntry, ScopedSpaceRolesEntry } from "./scopedSpaceQueryStore";

const SPACE_ID = "a".repeat(64);

const ROLES: ScopedSpaceRolesEntry = {
  kind: "roles",
  spaceId: SPACE_ID,
  status: "ready",
  requestGeneration: 1,
  errorCode: null,
  offers: [],
  roles: [
    {
      roleId: "1".repeat(64),
      name: "Moderators",
      permissions: ["ban", "kick", "unban"],
      color: null,
      badge: null,
      hoist: false,
      memberCount: 2,
    },
    {
      roleId: "2".repeat(64),
      name: "Greeters",
      permissions: [],
      color: null,
      badge: null,
      hoist: false,
      memberCount: 1,
    },
  ],
};

function renderSection(entry: ScopedQueryEntry | null) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedRolesSection spaceId={SPACE_ID} entry={entry} held={SCOPED_PERMISSIONS} />
    </I18nProvider>,
  );
}

describe("ScopedRolesSection", () => {
  it("lists every role with a short permission summary and its member count", () => {
    const html = renderSection(ROLES);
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
    expect(html).not.toContain("Role name");
  });

  it("shows loading, empty and error states", () => {
    expect(renderSection(null)).toContain('aria-label="Loading roles…"');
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

describe("spaceSettingsSections", () => {
  it("gives the owner every section", () => {
    expect(spaceSettingsSections(true, SCOPED_PERMISSIONS)).toEqual([
      "space",
      "categories",
      "joining",
      "safety",
      "onboarding",
      "requests",
      "history",
      "expressions",
      "roles",
      "moderation",
      "sounds",
      "members",
    ]);
  });

  it("gives a moderate_messages holder Moderation and nothing else of the manager's", () => {
    expect(spaceSettingsSections(false, ["moderate_messages", "send_message"])).toEqual([
      "space",
      "moderation",
      "members",
    ]);
    // These permissions now open the log; the section still withholds the word filter.
    expect(spaceSettingsSections(false, ["delete_others_messages", "kick"])).toEqual(["space", "moderation", "members"]);
  });

  it("gives a member holding manage_roles only the Space's backdrop, Roles and Members", () => {
    expect(spaceSettingsSections(false, ["manage_roles", "send_message", "view_channel"])).toEqual([
      "space",
      "roles",
      "members",
    ]);
  });

  it("gives a manage_space holder Joining and the history switch, and no Roles without manage_roles", () => {
    expect(spaceSettingsSections(false, ["manage_space", "send_message"])).toEqual([
      "space",
      "joining",
      "safety",
      "onboarding",
      "history",
      "expressions",
      "members",
    ]);
    expect(spaceSettingsSections(false, ["send_message", "view_channel"])).toEqual(["space", "members"]);
  });

  it("gives a manage_channels holder Categories, and nothing about joining", () => {
    expect(spaceSettingsSections(false, ["manage_channels", "send_message"])).toEqual([
      "space",
      "categories",
      "members",
    ]);
  });

  it("gives an invite holder the join requests, and not Categories or Joining", () => {
    expect(spaceSettingsSections(false, ["invite"])).toEqual(["space", "requests", "members"]);
    expect(spaceSettingsSections(false, ["invite", "manage_roles", "manage_space"])).toEqual([
      "space",
      "joining",
      "safety",
      "onboarding",
      "requests",
      "history",
      "expressions",
      "roles",
      "members",
    ]);
  });

  it("gives an Admin, who holds every permission but is not the owner, every section", () => {
    expect(spaceSettingsSections(false, SCOPED_PERMISSIONS)).toEqual(
      spaceSettingsSections(true, SCOPED_PERMISSIONS),
    );
  });

  it("gives a plain member with the default permissions none of the manager's sections", () => {
    expect(
      spaceSettingsSections(false, ["add_reactions", "join_voice", "send_message", "speak", "view_channel"]),
    ).toEqual(["space", "members"]);
  });
});

describe("canOpenSpaceSettings", () => {
  it("opens for management permissions or any moderation permission", () => {
    expect(canOpenSpaceSettings(true, SCOPED_PERMISSIONS)).toBe(true);
    const openers = ["manage_channels", "invite", "manage_space", "manage_roles", "moderate_messages", "delete_others_messages", "kick", "ban", "unban"] as const;
    for (const permission of openers) {
      expect(canOpenSpaceSettings(false, [permission, "send_message"])).toBe(true);
    }
  });

  it("stays shut for a member holding none of them", () => {
    expect(canOpenSpaceSettings(false, [])).toBe(false);
    expect(canOpenSpaceSettings(false, ["send_message", "view_channel"])).toBe(false);
  });
});
