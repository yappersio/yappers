import { describe, expect, it } from "vitest";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";

import {
  EMPTY_ROLE_FORM,
  roleFormAllPermissions,
  roleFormDirty,
  roleFormLook,
  roleFormGrantable,
  roleFormValuesOf,
  roleSync,
} from "./roleFormModel";

const MODERATORS: ScopedRoleSummary = {
  roleId: "b".repeat(64),
  name: "Moderators",
  permissions: ["ban", "kick"],
  color: 0x3498db,
  badge: "crossed-swords",
  hoist: true,
  memberCount: 2,
};

describe("roleFormValuesOf", () => {
  it("shows a role's colour as the field writes it, and none as empty", () => {
    expect(roleFormValuesOf(MODERATORS)).toEqual({
      name: "Moderators",
      permissions: ["ban", "kick"],
      colorText: "#3498DB",
      badge: "crossed-swords",
      hoist: true,
    });
    expect(roleFormValuesOf({ ...MODERATORS, color: null, badge: null, hoist: false })).toMatchObject({
      colorText: "",
      badge: null,
      hoist: false,
    });
    expect(roleFormValuesOf({ ...MODERATORS, color: 0 }).colorText).toBe("#000000");
  });

  it("starts a new role plain", () => {
    expect(EMPTY_ROLE_FORM).toEqual({ name: "", permissions: [], colorText: "", badge: null, hoist: false });
  });
});

describe("roleFormDirty", () => {
  const baseline = roleFormValuesOf(MODERATORS);

  it("is clean for the values it opened with", () => {
    expect(roleFormDirty(baseline, baseline)).toBe(false);
    expect(roleFormDirty(EMPTY_ROLE_FORM, EMPTY_ROLE_FORM)).toBe(false);
  });

  it("sees a change to any one value", () => {
    expect(roleFormDirty({ ...baseline, name: "Mods" }, baseline)).toBe(true);
    expect(roleFormDirty({ ...baseline, permissions: ["kick"] }, baseline)).toBe(true);
    expect(roleFormDirty({ ...baseline, colorText: "" }, baseline)).toBe(true);
    expect(roleFormDirty({ ...baseline, colorText: "#E74C3C" }, baseline)).toBe(true);
    expect(roleFormDirty({ ...baseline, badge: null }, baseline)).toBe(true);
    expect(roleFormDirty({ ...baseline, hoist: false }, baseline)).toBe(true);
  });

  it("counts the same colour written another way, and permissions ticked in another order, as no change", () => {
    expect(roleFormDirty({ ...baseline, colorText: "3498db" }, baseline)).toBe(false);
    expect(roleFormDirty({ ...baseline, colorText: " #3498db " }, baseline)).toBe(false);
    expect(roleFormDirty({ ...baseline, permissions: ["kick", "ban"] }, baseline)).toBe(false);
    expect(roleFormDirty({ ...EMPTY_ROLE_FORM, colorText: "#" }, EMPTY_ROLE_FORM)).toBe(false);
  });

  it("counts text that is no colour yet as an edit, for it is an unsaved change", () => {
    expect(roleFormDirty({ ...EMPTY_ROLE_FORM, colorText: "#34" }, EMPTY_ROLE_FORM)).toBe(true);
    expect(roleFormDirty({ ...baseline, colorText: "blue" }, baseline)).toBe(true);
  });
});

describe("roleFormLook", () => {
  it("states the whole look a save sends", () => {
    expect(roleFormLook(roleFormValuesOf(MODERATORS))).toEqual({
      ok: true,
      look: { color: 0x3498db, badge: "crossed-swords", hoist: true },
    });
  });

  it("sends a cleared colour and badge as null, and black as a colour", () => {
    expect(roleFormLook({ ...EMPTY_ROLE_FORM, name: "x" })).toEqual({
      ok: true,
      look: { color: null, badge: null, hoist: false },
    });
    expect(roleFormLook({ ...EMPTY_ROLE_FORM, colorText: "#000" })).toEqual({
      ok: true,
      look: { color: 0, badge: null, hoist: false },
    });
  });

  it("refuses colour text that is neither empty nor a colour, and sends nothing then", () => {
    expect(roleFormLook({ ...EMPTY_ROLE_FORM, colorText: "#34" })).toEqual({ ok: false });
    expect(roleFormLook({ ...EMPTY_ROLE_FORM, colorText: "tomato" })).toEqual({ ok: false });
  });
});

describe("the complete resulting role mask", () => {
  it("blocks a cosmetic edit carrying an unheld permission, until explicitly removed", () => {
    expect(roleFormGrantable(["kick", "ban"], ["manage_roles", "kick"])).toBe(false);
    expect(roleFormGrantable(["kick"], ["manage_roles", "kick"])).toBe(true);
    expect(roleFormGrantable([], ["kick"])).toBe(false);
  });
  it("preserves every selected permission when the manager loses authority", () => {
    const ticked = roleFormAllPermissions([], SCOPED_PERMISSIONS, true);
    for (const checked of [true, false]) {
      expect(roleFormAllPermissions(ticked, ["manage_roles"], checked)).toEqual(ticked);
    }
    expect(roleFormGrantable(ticked, ["manage_roles"])).toBe(false);
    expect(roleFormGrantable(ticked, SCOPED_PERMISSIONS)).toBe(true);
    expect(roleFormAllPermissions(ticked, SCOPED_PERMISSIONS, false)).toEqual([]);
  });
});

describe("roleSync", () => {
  it("is same for the role as it opened, whoever joined or left it meanwhile", () => {
    expect(roleSync(MODERATORS, { ...MODERATORS })).toBe("same");
    expect(roleSync(MODERATORS, { ...MODERATORS, memberCount: 9 })).toBe("same");
  });

  it("is deleted once the live list no longer holds the role", () => {
    expect(roleSync(MODERATORS, undefined)).toBe("deleted");
  });

  it("is changed when anything the form edits differs: a rename, a permission, the look", () => {
    for (const live of [
      { ...MODERATORS, name: "Mods" },
      { ...MODERATORS, permissions: ["kick" as const] },
      { ...MODERATORS, color: 0xe74c3c },
      { ...MODERATORS, color: null },
      { ...MODERATORS, badge: "crown" },
      { ...MODERATORS, hoist: false },
    ]) {
      expect(roleSync(MODERATORS, live)).toBe("changed");
    }
  });
});
