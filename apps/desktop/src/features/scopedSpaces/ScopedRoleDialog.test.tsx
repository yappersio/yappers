import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { enCatalog } from "../../i18n/catalogs/en";
import { I18nProvider } from "../../i18n/I18nProvider";
import type { LookId } from "../../shared/theme/experiences";
import { loadGameIcons } from "../../shared/ui/icons/game/registry";
import { byRole, countRole, describedBy, isChecked, parseMarkup, textContent } from "../../test/markup";

import { scopedRoleDeleteRequest, scopedRoleListed } from "./ScopedRoleDeleteDialog";
import { ScopedRoleDialog, ScopedRoleFields, ScopedRoleSyncNotice } from "./ScopedRoleDialog";
import { roleColorCss } from "./roleColor";
import { scopedRolesKey } from "./scopedSpaceQueryRuntime";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

// A static render reads a store's initial state, so the look on screen is stubbed: each test picks
// the look its role colours are made readable in (Open Sky, a light look, by default).
const stub = vi.hoisted(() => ({ look: "sky-light" as LookId }));

vi.mock("../../shared/theme/applyAppearance", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../shared/theme/applyAppearance")>();
  const real = actual.appliedAppearanceStore;
  const states = new Map<LookId, ReturnType<typeof real.getState>>();
  const current = () => {
    let state = states.get(stub.look);
    if (state === undefined) {
      const base = real.getState();
      state = { ...base, effective: { ...base.effective, look: stub.look } };
      states.set(stub.look, state);
    }
    return state;
  };
  return { ...actual, appliedAppearanceStore: { ...real, getState: current, getInitialState: current } };
});

afterEach(() => {
  stub.look = "sky-light";
});

beforeAll(async () => {
  await loadGameIcons();
});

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

interface FieldsOverrides {
  name?: string;
  nameError?: string | null;
  colorText?: string;
  colorErrorShown?: boolean;
  badge?: string | null;
  hoist?: boolean;
}

function render(
  role: ScopedRoleSummary | null,
  held: readonly ScopedPermission[] = HELD,
  overrides: FieldsOverrides = {},
  locale: "en" | "tr" = "en",
) {
  const permissions = role?.permissions ?? [];
  return renderToStaticMarkup(
    <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
      <ScopedRoleFields
        name={overrides.name ?? role?.name ?? ""}
        onNameChange={() => {}}
        nameError={overrides.nameError ?? null}
        colorText={overrides.colorText ?? ""}
        onColorTextChange={() => {}}
        colorErrorShown={overrides.colorErrorShown ?? false}
        onColorBlur={() => {}}
        badge={overrides.badge ?? role?.badge ?? null}
        onBadgeChange={() => {}}
        hoist={overrides.hoist ?? role?.hoist ?? false}
        onHoistChange={() => {}}
        chosen={permissions}
        initial={permissions}
        held={held}
        onAllPermissionsChange={() => {}}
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
  it.each(["sky-light", "night-dark", "lens-light", "horizon-dark", "pixel-light", "relay-dark"] as const)(
    "offers the full-mask shortcut only to an issuer holding every bit in %s",
    (look) => {
      stub.look = look;
      const partial = render(null);
      expect(byRole(partial, "switch", "All permissions")?.attrs.disabled).toBe("");
      expect(describedBy(partial, "switch", "All permissions")).toBe(
        "You need every permission to use this shortcut.",
      );
      const full = render(null, SCOPED_PERMISSIONS);
      expect(byRole(full, "switch", "All permissions")?.attrs.disabled).toBeUndefined();
      expect(isChecked(full, "All permissions")).toBe(false);
      expect(isChecked(render({ ...MODERATORS, permissions: [...SCOPED_PERMISSIONS] }, SCOPED_PERMISSIONS), "All permissions")).toBe(true);
    },
  );

  it("names the full-mask shortcut and its missing-authority reason in Turkish", () => {
    const html = render(null, HELD, {}, "tr");
    expect(byRole(html, "switch", "Tüm izinler")?.attrs.disabled).toBe("");
    expect(describedBy(html, "switch", "Tüm izinler")).toBe(
      "Bu kısayolu kullanmak için tüm izinlere sahip olmalısın.",
    );
  });

  it("asks for a name and the seventeen permissions grouped four ways, none checked for a new role", () => {
    const html = render(null);
    expect(html).toContain("Role name");
    expect(count(html, 'data-permission="')).toBe(17);
    for (const group of ["General", "Voice", "Moderation", "Management"]) {
      expect(html).toContain(`>${group}</legend>`);
    }
    for (const permission of SCOPED_PERMISSIONS) {
      expect(html).toContain(`data-permission="${permission}"`);
    }
    expect(html).not.toContain('data-permission="kick" checked=""');
    expect(isChecked(html, "Remove members")).toBe(false);
  });

  it("disables, with the reason, every permission the local account does not hold", () => {
    const html = render(null);
    const kick = permissionRow(html, "Remove members");
    expect(kick).not.toContain('disabled=""');
    expect(kick).not.toContain("you can&#x27;t grant it");
    const ban = permissionRow(html, "Ban members");
    expect(ban).toContain('disabled=""');
    expect(ban).toContain("You don&#x27;t hold this permission, so you can&#x27;t grant it.");
    // Seventeen permissions, four of them held.
    expect(count(html, "so you can&#x27;t grant it")).toBe(13);
  });

  it("disables nothing about permissions for an account holding every one", () => {
    const html = render(null, SCOPED_PERMISSIONS);
    expect(count(html, "so you can&#x27;t grant it")).toBe(0);
    expect(permissionRow(html, "Ban members")).not.toContain('disabled=""');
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

describe("the role form's look", () => {
  it("offers a colour as no colour and sixteen swatches, no colour chosen for a new role", () => {
    const html = render(null);
    expect(html).toContain(">Colour</span>");
    expect(byRole(html, "radiogroup", "Colour")).not.toBeNull();
    expect(countRole(html, "radio")).toBe(17);
    expect(isChecked(html, "No colour")).toBe(true);
    expect(isChecked(html, "Blue")).toBe(false);
    expect(byRole(html, "textbox", "Custom colour")?.attrs.value).toBe("");
    expect(byRole(html, "textbox", "Custom colour")?.attrs.placeholder).toBe("#3498DB");
  });

  it("checks the swatch whose colour the text names, and shows the text", () => {
    const html = render(MODERATORS, HELD, { colorText: "#3498DB" });
    expect(isChecked(html, "Blue")).toBe(true);
    expect(isChecked(html, "No colour")).toBe(false);
    expect(isChecked(html, "Deep blue")).toBe(false);
    expect(byRole(html, "textbox", "Custom colour")?.attrs.value).toBe("#3498DB");
  });

  it("checks the swatch for the same colour written another way", () => {
    expect(isChecked(render(null, HELD, { colorText: "3498db" }), "Blue")).toBe(true);
    expect(isChecked(render(null, HELD, { colorText: "#e74c3c" }), "Red")).toBe(true);
  });

  it("checks no swatch for a custom colour, and shows it in the field", () => {
    const html = render(null, HELD, { colorText: "#123456" });
    expect(countRole(html, "radio")).toBe(17);
    for (const name of ["No colour", "Blue", "Teal", "Deep red"]) expect(isChecked(html, name), name).toBe(false);
    expect(byRole(html, "textbox", "Custom colour")?.attrs.value).toBe("#123456");
  });

  it("says text that is no colour is one, only once the field was left", () => {
    const quiet = render(null, HELD, { colorText: "#34", colorErrorShown: false });
    expect(quiet).not.toContain("Enter a colour like #3498DB.");
    expect(byRole(quiet, "textbox", "Custom colour")?.attrs["aria-invalid"]).toBeUndefined();
    const shown = render(null, HELD, { colorText: "#34", colorErrorShown: true });
    expect(shown).toContain("Enter a colour like #3498DB.");
    expect(byRole(shown, "textbox", "Custom colour")?.attrs["aria-invalid"]).toBe("true");
    // A valid colour, or none, has nothing to say even after the field was left.
    for (const colorText of ["", "#3498DB"]) {
      expect(render(null, HELD, { colorText, colorErrorShown: true })).not.toContain(
        "Enter a colour like #3498DB.",
      );
    }
  });

  it("offers a badge as an icon to choose, and shows the one the role has by its name", () => {
    const empty = render(null);
    expect(empty).toContain(">Badge</span>");
    expect(empty).toContain("No badge");
    expect(byRole(empty, "button", "Choose badge")).not.toBeNull();
    expect(byRole(empty, "button", "Remove badge")).toBeNull();
    const crowned = render(null, HELD, { badge: "crown" });
    expect(byRole(crowned, "button", "Change badge")).not.toBeNull();
    expect(byRole(crowned, "button", "Remove badge")).not.toBeNull();
    expect(crowned).toContain('data-icon="crown"');
    expect(crowned).not.toContain("isn&#x27;t in the icon library");
  });

  it("keeps a badge the library no longer has, and says so", () => {
    const html = render(null, HELD, { badge: "retired-icon" });
    expect(html).toContain("This badge isn&#x27;t in the icon library any more.");
    expect(html).toContain("retired-icon");
    expect(byRole(html, "button", "Remove badge")).not.toBeNull();
  });

  it("offers the separate group as a switch, off unless the role has it", () => {
    expect(isChecked(render(null), "Show members separately")).toBe(false);
    expect(isChecked(render(null, HELD, { hoist: true }), "Show members separately")).toBe(true);
    expect(describedBy(render(null), "switch", "Show members separately")).toBe(
      "People with this role get a group of their own in the member list.",
    );
  });

  it("previews the name in its colour with its badge, and the role's name when the field is empty", () => {
    const html = render(null, HELD, { name: "Moderators", colorText: "#3498DB", badge: "crown" });
    const preview = html.slice(html.indexOf('data-scope="role-preview"'));
    expect(preview).toContain(">Preview<");
    expect(preview).toContain(">Moderators<");
    expect(preview).toContain('data-scope="role-badge"');
    expect(byRole(preview, "img", "Moderators")).not.toBeNull();
    expect(render(null, HELD, { name: "  " })).toContain(">Role name<");
  });

  it("draws the preview in the colour as it reads in the look, and says when it moved it", () => {
    stub.look = "relay-dark";
    const reads = render(null, HELD, { name: "Mods", colorText: "#3498DB" });
    expect(reads).toContain(`style="color:${roleColorCss(0x3498db)}"`);
    expect(reads).not.toContain("Adjusted a little in this look");

    stub.look = "sky-light";
    const moved = render(null, HELD, { name: "Mods", colorText: "#3498DB" });
    expect(moved).not.toContain(`style="color:${roleColorCss(0x3498db)}"`);
    expect(moved).toContain("Adjusted a little in this look so it stays readable.");
  });

  it("previews nothing coloured for no colour or for text that is no colour", () => {
    for (const colorText of ["", "#34"]) {
      const html = render(null, HELD, { name: "Mods", colorText });
      const preview = html.slice(html.indexOf('data-scope="role-preview"'));
      expect(preview).not.toContain("style=");
      expect(preview).not.toContain("Adjusted a little");
    }
  });

  it("speaks Turkish", () => {
    const html = render(null, HELD, { colorText: "#3498DB", badge: "crown" }, "tr");
    expect(html).toContain(">Renk</span>");
    expect(isChecked(html, "Mavi")).toBe(true);
    expect(html).toContain(">Rozet</span>");
    expect(byRole(html, "button", "Rozeti değiştir")).not.toBeNull();
    expect(byRole(html, "switch", "Üyeleri ayrı göster")).not.toBeNull();
    expect(html).toContain(">Önizleme<");
    expect(html).not.toContain("Custom colour");
  });
});

describe("ScopedRoleSyncNotice", () => {
  function notice(sync: "same" | "changed" | "deleted", locale: "en" | "tr" = "en") {
    return renderToStaticMarkup(
      <I18nProvider initialPreference={locale} systemLanguages={[locale]}>
        <ScopedRoleSyncNotice sync={sync} />
      </I18nProvider>,
    );
  }

  it("says nothing while the role is as the form opened it", () => {
    expect(notice("same")).toBe("");
  });

  it("says a deleted role has nothing left to save", () => {
    const html = notice("deleted");
    expect(html).toContain("This role was deleted");
    expect(html).toContain("there is nothing left to save");
  });

  it("warns that saving a role changed elsewhere replaces those changes", () => {
    const html = notice("changed");
    expect(html).toContain("This role changed elsewhere");
    expect(html).toContain("Saving replaces those changes");
  });

  it("speaks Turkish", () => {
    expect(notice("deleted", "tr")).toContain("Bu rol silindi");
    expect(notice("changed", "tr")).toContain("Bu rol başka yerde değişti");
  });
});

describe("ScopedRoleDialog", () => {
  it("is a Yappers dialog, and renders nothing while no role is chosen", () => {
    const html = renderToStaticMarkup(
      <MemoryRouter>
        <I18nProvider initialPreference="en" systemLanguages={["en"]}>
          <ScopedRoleDialog spaceId={"a".repeat(64)} target={null} held={HELD} roles={[]} onClose={() => {}} />
        </I18nProvider>
      </MemoryRouter>,
    );
    expect(html).not.toContain("<dialog");
    expect(html).not.toContain("Role name");
    expect(parseMarkup(html).children).toHaveLength(0);
    expect(textContent(parseMarkup(html))).toBe("");
  });
});

describe("scopedRoleDeleteRequest", () => {
  const target = { key: "scoped-role:b", isCurrent: () => true, invalidatedMessage: "gone" };

  it("names the role a deletion would end, as a danger confirmation", async () => {
    const request = scopedRoleDeleteRequest(MODERATORS, enCatalog.scopedSpaces, async () => ({ ok: true }), target);
    expect(request.title).toBe("Delete the Moderators role?");
    expect(request.description).toContain("Everyone who holds it loses its permissions.");
    expect(request.confirmLabel).toBe("Delete");
    expect(request.tone).toBe("danger");
    await expect(request.action?.(new AbortController().signal)).resolves.toEqual({ ok: true });
  });

  it("carries the stale-target guard, so a role deleted meanwhile closes the question", () => {
    const request = scopedRoleDeleteRequest(MODERATORS, enCatalog.scopedSpaces, async () => ({ ok: true }), target);
    expect(request.target).toBe(target);
  });
});

describe("scopedRoleListed", () => {
  const SPACE_ID = "a".repeat(64);

  beforeEach(() => {
    scopedSpaceQueryStore.getState().reset();
  });

  it("holds while the cached role list names the role, and ends once a refetch drops it", () => {
    const entry = (roles: ScopedRoleSummary[]) => ({
      kind: "roles" as const,
      spaceId: SPACE_ID,
      status: "ready" as const,
      requestGeneration: 1,
      errorCode: null,
      roles,
    });
    scopedSpaceQueryStore.getState().replace(scopedRolesKey(SPACE_ID), entry([MODERATORS]));
    expect(scopedRoleListed(SPACE_ID, MODERATORS.roleId)).toBe(true);
    scopedSpaceQueryStore.getState().replace(scopedRolesKey(SPACE_ID), entry([]));
    expect(scopedRoleListed(SPACE_ID, MODERATORS.roleId)).toBe(false);
  });

  it("says nothing against a role while the list is not loaded", () => {
    expect(scopedRoleListed(SPACE_ID, MODERATORS.roleId)).toBe(true);
  });
});
