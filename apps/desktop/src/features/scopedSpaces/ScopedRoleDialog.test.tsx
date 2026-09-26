import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { I18nProvider } from "../../i18n/I18nProvider";

import { ScopedRoleDeleteDialog } from "./ScopedRoleDeleteDialog";
import { ScopedRoleDialog, type ScopedRoleDialogTarget } from "./ScopedRoleDialog";

const SPACE_ID = "a".repeat(64);
const MODERATORS: ScopedRoleSummary = {
  roleId: "b".repeat(64),
  name: "Moderators",
  permissions: ["ban", "kick"],
  memberCount: 2,
};

/** A role manager that holds `kick` but not `ban` or `unban`. */
const HELD: readonly ScopedPermission[] = ["kick", "manage_roles", "send_message", "view_channel"];

function render(target: ScopedRoleDialogTarget | null, held: readonly ScopedPermission[] = HELD) {
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedRoleDialog spaceId={SPACE_ID} target={target} held={held} onClose={() => {}} />
    </I18nProvider>,
  );
}

/** The markup of the one permission checkbox labelled `label`, with its hint. */
function permissionRow(html: string, label: string): string {
  const row = html
    .split('class="scoped-role-permission"')
    .find((part) => part.includes(`/>${label}</label>`));
  if (row === undefined) throw new Error(`no checkbox is labelled ${label}`);
  return row;
}

function count(html: string, text: string): number {
  return html.split(text).length - 1;
}

describe("ScopedRoleDialog", () => {
  it("creates a role from a name and thirteen permissions grouped four ways", () => {
    const html = render({ kind: "create" });
    expect(html).toContain("Create a role");
    expect(html).toContain("Role name");
    expect(count(html, 'type="checkbox"')).toBe(13);
    for (const group of ["General", "Voice", "Moderation", "Management"]) {
      expect(html).toContain(`<legend>${group}</legend>`);
    }
    expect(html).toContain(">Create role<");
    expect(html).toContain(">Cancel<");
    // A new role starts with no permission.
    expect(html).not.toContain('checked=""');
  });

  it("disables, with a hint, every permission the local account does not hold", () => {
    const html = render({ kind: "create" });
    const kick = permissionRow(html, "Remove members");
    expect(kick).not.toContain('disabled=""');
    expect(kick).not.toContain("you can&#x27;t grant it");
    const ban = permissionRow(html, "Ban members");
    expect(ban).toContain('disabled=""');
    expect(ban).toContain("You don&#x27;t hold this permission, so you can&#x27;t grant it.");
    // Thirteen permissions, four of them held.
    expect(count(html, "so you can&#x27;t grant it")).toBe(9);
  });

  it("disables nothing for an account holding every permission", () => {
    const html = render({ kind: "create" }, SCOPED_PERMISSIONS);
    expect(html).not.toContain('disabled=""');
    expect(html).not.toContain("you can&#x27;t grant it");
  });

  it("edits a role from its own name and permissions", () => {
    const html = render({ kind: "edit", role: MODERATORS });
    expect(html).toContain("Edit Moderators");
    expect(html).toContain('value="Moderators"');
    expect(permissionRow(html, "Remove members")).toContain('checked=""');
    expect(permissionRow(html, "Unban members")).not.toContain('checked=""');
    expect(html).toContain(">Save<");
  });

  it("lets a permission the role carries be taken out even when the local account lacks it", () => {
    const html = render({ kind: "edit", role: MODERATORS });
    const ban = permissionRow(html, "Ban members");
    expect(ban).toContain('checked=""');
    expect(ban).not.toContain('disabled=""');
    expect(ban).toContain("you can&#x27;t grant it");
    expect(permissionRow(html, "Unban members")).toContain('disabled=""');
  });

  it("holds no form while nothing is chosen", () => {
    const html = render(null);
    expect(html).toContain("<dialog");
    expect(html).not.toContain("<form");
    expect(html).not.toContain("Role name");
  });
});

describe("ScopedRoleDeleteDialog", () => {
  it("names the role a deletion would end, with Cancel beside the confirmation", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedRoleDeleteDialog spaceId={SPACE_ID} role={MODERATORS} onClose={() => {}} />
      </I18nProvider>,
    );
    expect(html).toContain("Delete the Moderators role?");
    expect(html).toContain("Everyone who holds it loses its permissions.");
    expect(html).toContain(">Delete<");
    expect(html).toContain(">Cancel<");
  });

  it("holds no confirmation while no role is chosen", () => {
    const html = renderToStaticMarkup(
      <I18nProvider initialPreference="en" systemLanguages={["en"]}>
        <ScopedRoleDeleteDialog spaceId={SPACE_ID} role={null} onClose={() => {}} />
      </I18nProvider>,
    );
    expect(html).toContain("<dialog");
    expect(html).not.toContain("Delete the");
  });
});
