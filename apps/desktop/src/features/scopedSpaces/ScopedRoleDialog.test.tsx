import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";

import { scopedRoleDeleteRequest } from "./ScopedRoleDeleteDialog";
import { ScopedRoleFields } from "./ScopedRoleDialog";

const MODERATORS: ScopedRoleSummary = {
  roleId: "b".repeat(64),
  name: "Moderators",
  permissions: ["ban", "kick"],
  color: null,
  badge: null,
  hoist: false,
  memberCount: 2,
};

/** A role manager that holds `kick` but not `ban` or `unban`. */
const HELD: readonly ScopedPermission[] = ["kick", "manage_roles", "send_message", "view_channel"];

function render(role: ScopedRoleSummary | null, held: readonly ScopedPermission[] = HELD) {
  const permissions = role?.permissions ?? [];
  return renderToStaticMarkup(
    <I18nProvider initialPreference="en" systemLanguages={["en"]}>
      <ScopedRoleFields
        name={role?.name ?? ""}
        onNameChange={() => {}}
        nameError={null}
        chosen={permissions}
        initial={permissions}
        held={held}
        onToggle={() => {}}
      />
    </I18nProvider>,
  );
}

/** The markup of the one permission checkbox labelled `label`, with its hint. */
function permissionRow(html: string, label: string): string {
  const row = html
    .split('data-scope="checkbox" data-part="root"')
    .find((part) => part.includes(`>${label}<`));
  if (row === undefined) throw new Error(`no checkbox is labelled ${label}`);
  return row;
}

function count(html: string, text: string): number {
  return html.split(text).length - 1;
}

describe("ScopedRoleFields", () => {
  it("asks for a name and the thirteen permissions grouped four ways, none checked for a new role", () => {
    const html = render(null);
    expect(html).toContain("Role name");
    expect(count(html, 'type="checkbox"')).toBe(13);
    for (const group of ["General", "Voice", "Moderation", "Management"]) {
      expect(html).toContain(`>${group}</legend>`);
    }
    expect(html).not.toContain('checked=""');
  });

  it("disables, with the reason, every permission the local account does not hold", () => {
    const html = render(null);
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
    const html = render(null, SCOPED_PERMISSIONS);
    expect(html).not.toContain('disabled=""');
    expect(html).not.toContain("you can&#x27;t grant it");
  });

  it("edits a role from its own name and permissions", () => {
    const html = render(MODERATORS);
    expect(html).toContain('value="Moderators"');
    expect(permissionRow(html, "Remove members")).toContain('checked=""');
    expect(permissionRow(html, "Unban members")).not.toContain('checked=""');
  });

  it("lets a permission the role carries be taken out even when the local account lacks it", () => {
    const html = render(MODERATORS);
    const ban = permissionRow(html, "Ban members");
    expect(ban).toContain('checked=""');
    expect(ban).not.toContain('disabled=""');
    expect(ban).toContain("you can&#x27;t grant it");
    expect(permissionRow(html, "Unban members")).toContain('disabled=""');
  });
});

describe("scopedRoleDeleteRequest", () => {
  it("names the role a deletion would end, as a danger confirmation", async () => {
    const request = scopedRoleDeleteRequest(MODERATORS, enCatalog.scopedSpaces, async () => ({ ok: true }));
    expect(request.title).toBe("Delete the Moderators role?");
    expect(request.description).toContain("Everyone who holds it loses its permissions.");
    expect(request.confirmLabel).toBe("Delete");
    expect(request.tone).toBe("danger");
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
  });
});
