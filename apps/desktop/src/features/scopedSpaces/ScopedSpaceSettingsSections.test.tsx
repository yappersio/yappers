import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPermission } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";
import { byRole, hasPart } from "../../test/markup";

import { ScopedSpaceSettingsSections } from "./ScopedSpaceSettingsSections";

const SPACE_ID = "a".repeat(64);
const MEMBER_DEFAULTS: ScopedPermission[] = ["add_reactions", "join_voice", "send_message", "speak", "view_channel"];

function render(isOwner: boolean, permissions: readonly ScopedPermission[], locale: "en" | "tr" = "en") {
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedSpaceSettingsSections
        spaceId={SPACE_ID}
        spaceName="Tokyo Crew"
        avatar={null}
        ownerAccountId={null}
        isOwner={isOwner}
        permissions={permissions}
        channels={[]}
        categories={[]}
        requestsEntry={null}
        rolesEntry={null}
        membersEntry={null}
      />
    </I18nProvider>,
  );
}

describe("ScopedSpaceSettingsSections: the Space section", () => {
  it("gives the owner the name field, Delete this Space at the foot, and every manager's section", () => {
    const html = render(true, SCOPED_PERMISSIONS);
    expect(html).toContain('value="Tokyo Crew"');
    expect(byRole(html, "button", "Save name")).not.toBeNull();
    expect(hasPart(html, "space-settings", "danger-zone")).toBe(true);
    expect(byRole(html, "button", "Delete Space")).not.toBeNull();
    for (const title of ["Categories", "Joining", "Join requests", "History", "Roles", "Moderation", "Members"]) {
      expect(html).toContain(title);
    }
    // #170: the mirror control carries the waker switch and its privacy tip.
    expect(html).toContain("Wake sleeping members");
    expect(html).toContain("What does waking sleeping members do?");
  });

  it("gives an Admin the name field and the manager's sections, but not the deletion of the Space", () => {
    const html = render(false, SCOPED_PERMISSIONS);
    expect(html).toContain('value="Tokyo Crew"');
    expect(byRole(html, "button", "Save name")).not.toBeNull();
    expect(hasPart(html, "space-settings", "danger-zone")).toBe(false);
    expect(byRole(html, "button", "Delete Space")).toBeNull();
    for (const title of ["Categories", "Joining", "History", "Moderation"]) {
      expect(html).toContain(title);
    }
  });

  it("gives a member holding only moderate_messages the Moderation section and none of the other managers'", () => {
    const html = render(false, [...MEMBER_DEFAULTS, "moderate_messages"]);
    expect(html).toContain("Moderation");
    expect(html).not.toContain("Categories");
    expect(html).not.toContain("Joining");
    expect(html).not.toContain("Roles");
    expect(html).not.toContain('value="Tokyo Crew"');
    expect(byRole(html, "button", "Save name")).toBeNull();
  });

  it("gives a member holding only manage_channels the Categories section and not the name field", () => {
    const html = render(false, [...MEMBER_DEFAULTS, "manage_channels"]);
    expect(html).toContain("Categories");
    expect(html).not.toContain("Joining");
    expect(html).not.toContain('value="Tokyo Crew"');
    expect(byRole(html, "button", "Save name")).toBeNull();
  });

  it("gives a member holding only manage_space the name field and Joining, and not Categories", () => {
    const html = render(false, [...MEMBER_DEFAULTS, "manage_space"]);
    expect(html).toContain('value="Tokyo Crew"');
    expect(html).toContain("Joining");
    expect(html).not.toContain("Categories");
    expect(hasPart(html, "space-settings", "danger-zone")).toBe(false);
  });

  it("gives a plain member the backdrop and Members only", () => {
    const html = render(false, MEMBER_DEFAULTS);
    expect(html).not.toContain('value="Tokyo Crew"');
    expect(byRole(html, "button", "Save name")).toBeNull();
    expect(hasPart(html, "space-settings", "danger-zone")).toBe(false);
    expect(html).not.toContain("Categories");
    expect(html).not.toContain("Joining");
    expect(html).not.toContain("Moderation");
    expect(html).toContain("Change backdrop");
    expect(html).toContain("Members");
  });

  it("speaks Turkish", () => {
    const html = render(true, SCOPED_PERMISSIONS, "tr");
    expect(byRole(html, "button", "Adı kaydet")).not.toBeNull();
    expect(byRole(html, "button", "Space'i sil")).not.toBeNull();
    expect(html).toContain("Moderasyon");
    expect(html).not.toContain("Moderation");
    expect(html).toContain("Uyuyanları uyandır");
    expect(html).toContain("Uyuyan üyeleri uyandırmak ne yapar?");
  });

  it("leads the Space section with the icon as the hero, the name as its inline title, then the rows", () => {
    const html = render(true, SCOPED_PERMISSIONS);
    expect(hasPart(html, "space-identity", "root")).toBe(true);
    expect(html).toContain('data-layout="hero"');
    expect(byRole(html, "button", "Change icon")).not.toBeNull();
    // Order: the hero (icon, then the name), then the banner row, the rest after.
    const hero = html.indexOf('data-scope="space-identity"');
    const name = html.indexOf('data-scope="space-name"');
    const banner = html.indexOf("Space banner");
    const backdrop = html.indexOf("Change backdrop");
    expect(hero).toBeGreaterThan(-1);
    expect(name).toBeGreaterThan(hero);
    expect(banner).toBeGreaterThan(name);
    expect(backdrop).toBeGreaterThan(banner);
    // The name keeps its accessible label while the title shows no visible one.
    expect(html).toContain('data-variant="title"');
    expect(html).toContain('value="Tokyo Crew"');
  });

  it("gives no hero to anyone without manage_space", () => {
    for (const permissions of [MEMBER_DEFAULTS, [...MEMBER_DEFAULTS, "manage_channels" as const], [...MEMBER_DEFAULTS, "moderate_messages" as const]]) {
      const html = render(false, permissions);
      expect(hasPart(html, "space-identity", "root")).toBe(false);
      expect(html).not.toContain('data-layout="hero"');
      expect(byRole(html, "button", "Change icon")).toBeNull();
    }
  });
});
