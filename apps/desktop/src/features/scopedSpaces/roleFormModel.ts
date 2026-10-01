// The role form's values and the rules around them (test round 1, T10): what the form holds, what
// a role it opened on is worth once the role changes underneath it, and what it may send. Pure:
// the dialog holds the state and calls the actions; nothing here reads the store or the bridge.

import type {
  ScopedPermission,
  ScopedRoleLook,
  ScopedRoleSummary,
} from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";

import { readRoleColorDraft, roleColorText } from "./roleColor";

/** Everything the role form edits. */
export interface RoleFormValues {
  name: string;
  permissions: readonly ScopedPermission[];
  /** The custom colour field's text; empty for no colour (`readRoleColorDraft` says what it means). */
  colorText: string;
  badge: string | null;
  hoist: boolean;
}

export const EMPTY_ROLE_FORM: RoleFormValues = {
  name: "",
  permissions: [],
  colorText: "",
  badge: null,
  hoist: false,
};

/** The form's values for `role`, as the form would show them on opening. */
export function roleFormValuesOf(role: ScopedRoleSummary): RoleFormValues {
  return {
    name: role.name,
    permissions: role.permissions,
    colorText: role.color === null ? "" : roleColorText(role.color),
    badge: role.badge,
    hoist: role.hoist,
  };
}

function samePermissions(a: readonly ScopedPermission[], b: readonly ScopedPermission[]): boolean {
  return a.length === b.length && a.every((permission) => b.includes(permission));
}

/** The colour a form's text stands for: `null` for none, and for text that is no colour. */
function colorOfText(text: string): number | null {
  const draft = readRoleColorDraft(text);
  return draft.kind === "color" ? draft.color : null;
}

/**
 * Whether `values` differ from `baseline` in anything a save would send. Two texts that name the
 * same colour are the same value (`#3498db` and `3498DB`), and the order permissions were ticked in
 * does not matter.
 */
export function roleFormDirty(values: RoleFormValues, baseline: RoleFormValues): boolean {
  const draft = readRoleColorDraft(values.colorText);
  const sameColor =
    draft.kind === "invalid"
      ? false
      : colorOfText(values.colorText) === colorOfText(baseline.colorText);
  return (
    values.name !== baseline.name ||
    !samePermissions(values.permissions, baseline.permissions) ||
    !sameColor ||
    values.badge !== baseline.badge ||
    values.hoist !== baseline.hoist
  );
}

/**
 * The permissions the form may send: the ticked ones the account still holds, or that the role
 * already carried. A permission ticked while the account held it, and lost since, unticks itself:
 * its box is disabled by then and would otherwise be a tick nobody can take back, on a save the
 * Space would refuse.
 */
export function roleFormPermissions(
  ticked: readonly ScopedPermission[],
  held: readonly ScopedPermission[],
  carried: readonly ScopedPermission[],
): ScopedPermission[] {
  return ticked.filter((permission) => held.includes(permission) || carried.includes(permission));
}

/** The full-mask shortcut is available only while every bit is still held. */
export function roleFormAllPermissions(
  ticked: readonly ScopedPermission[],
  held: readonly ScopedPermission[],
  carried: readonly ScopedPermission[],
  checked: boolean,
): ScopedPermission[] {
  if (!SCOPED_PERMISSIONS.every((permission) => held.includes(permission))) {
    return roleFormPermissions(ticked, held, carried);
  }
  return checked ? [...SCOPED_PERMISSIONS] : [];
}

/** What the colour text says about the look a save would send. */
export type RoleFormLook = { ok: true; look: ScopedRoleLook } | { ok: false };

/** The look `values` stand for; not ok while the colour text is neither empty nor a colour. */
export function roleFormLook(values: RoleFormValues): RoleFormLook {
  const draft = readRoleColorDraft(values.colorText);
  if (draft.kind === "invalid") return { ok: false };
  return {
    ok: true,
    look: {
      color: draft.kind === "color" ? draft.color : null,
      badge: values.badge,
      hoist: values.hoist,
    },
  };
}

/**
 * How the role an edit form opened on stands now, in the Space's live role list: `same`,
 * `changed` (renamed, re-permitted or restyled on another device or by another manager) or
 * `deleted`. Only what the form edits counts, so a member joining the role changes nothing.
 */
export type RoleSync = "same" | "changed" | "deleted";

export function roleSync(opened: ScopedRoleSummary, live: ScopedRoleSummary | undefined): RoleSync {
  if (live === undefined) return "deleted";
  return roleFormDirty(roleFormValuesOf(live), roleFormValuesOf(opened)) ? "changed" : "same";
}
