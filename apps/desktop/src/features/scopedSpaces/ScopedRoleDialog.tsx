import { useEffect, useRef, useState, type RefObject } from "react";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubCheckbox, HubCheckboxGroup } from "../../shared/ui/primitive/HubCheckbox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { defineScopedRoleAction, updateScopedRoleAction } from "./scopedRoleActions";
import { SCOPED_PERMISSION_GROUPS, scopedPermissionEditable, validateScopedRoleName } from "./scopedRoleModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** What the role dialog is open on: a new role, or an existing one to edit. */
export type ScopedRoleDialogTarget = { kind: "create" } | { kind: "edit"; role: ScopedRoleSummary };

const NO_PERMISSIONS: readonly ScopedPermission[] = [];
const ROLE_NAME_MAX = 200;

function initialName(target: ScopedRoleDialogTarget | null): string {
  return target?.kind === "edit" ? target.role.name : "";
}

function initialPermissions(target: ScopedRoleDialogTarget | null): readonly ScopedPermission[] {
  return target?.kind === "edit" ? target.role.permissions : NO_PERMISSIONS;
}

function samePermissions(a: readonly ScopedPermission[], b: readonly ScopedPermission[]): boolean {
  return a.length === b.length && a.every((permission) => b.includes(permission));
}

/**
 * Create or edit a Space role (design-system 10.5, ADR 0055 plan slice
 * S36b) in a form dialog, open while `target` is set: the role's name and
 * its permissions as checkboxes in four groups, General, Voice, Moderation
 * and Management (`ScopedRoleFields`). The dialog closes only once the
 * backend confirms the write; a typed refusal shows in its feedback line,
 * and dismissing it with changes asks first.
 */
export function ScopedRoleDialog({
  spaceId,
  target,
  held,
  onClose,
}: {
  spaceId: string;
  target: ScopedRoleDialogTarget | null;
  /** The local account's own permissions in this Space. */
  held: readonly ScopedPermission[];
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const nameRef = useRef<HTMLInputElement>(null);
  const [name, setName] = useState(() => initialName(target));
  const [chosen, setChosen] = useState<readonly ScopedPermission[]>(() => initialPermissions(target));
  const [nameError, setNameError] = useState<string | null>(null);
  // The last target stays drawn while the dialog plays its exit.
  const [shown, setShown] = useState(target);

  useEffect(() => {
    if (target === null) return;
    setShown(target);
    setName(initialName(target));
    setChosen(initialPermissions(target));
    setNameError(null);
  }, [target]);

  const initial = initialPermissions(shown);
  const dirty = name !== initialName(shown) || !samePermissions(chosen, initial);

  return (
    <HubFormDialog
      open={target !== null}
      onClose={onClose}
      title={shown?.kind === "edit" ? text.editRoleTitle(shown.role.name) : text.createRoleTitle}
      size="md"
      initialFocus={nameRef}
      dirty={dirty}
      submitLabel={shown?.kind === "edit" ? text.saveEdit : text.createRole}
      feedback={null}
      onSubmit={async () => {
        if (target === null) return;
        const validation = validateScopedRoleName(name);
        if (!validation.ok) {
          setNameError(validation.reason === "empty" ? text.roleNameRequired : text.roleNameInvalid);
          return;
        }
        setNameError(null);
        const result =
          target.kind === "create"
            ? await defineScopedRoleAction(scopedSpaceQueryStore, spaceId, validation.name, chosen)
            : await updateScopedRoleAction(scopedSpaceQueryStore, spaceId, target.role.roleId, validation.name, chosen);
        if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
        onClose();
        return { ok: true };
      }}
    >
      <ScopedRoleFields
        name={name}
        onNameChange={(next) => {
          setName(next);
          if (nameError !== null) setNameError(null);
        }}
        nameError={nameError}
        nameRef={nameRef}
        chosen={chosen}
        initial={initial}
        held={held}
        onToggle={(permission, checked) =>
          setChosen((current) =>
            checked
              ? current.includes(permission)
                ? current
                : [...current, permission]
              : current.filter((candidate) => candidate !== permission),
          )
        }
      />
    </HubFormDialog>
  );
}

/**
 * The role form's fields, presentational (the dialog holds the state): the
 * name, then the twelve permissions in their four groups. A permission the
 * local account does not hold (`held`) cannot be put into a role -- an
 * issuer grants only bits it holds -- so its checkbox is disabled with the
 * reason, unless the role being edited already carries it (`initial`),
 * which can still be taken out (`scopedPermissionEditable`).
 */
export function ScopedRoleFields({
  name,
  onNameChange,
  nameError,
  nameRef,
  chosen,
  initial,
  held,
  onToggle,
}: {
  name: string;
  onNameChange(name: string): void;
  nameError: string | null;
  nameRef?: RefObject<HTMLInputElement | null>;
  chosen: readonly ScopedPermission[];
  initial: readonly ScopedPermission[];
  held: readonly ScopedPermission[];
  onToggle(permission: ScopedPermission, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  return (
    <div data-scope="space-role-form" data-part="fields">
      <HubField label={text.roleNameLabel} error={nameError} required>
        <HubTextField
          ref={nameRef}
          value={name}
          maxLength={ROLE_NAME_MAX}
          onChange={(event) => onNameChange(event.target.value)}
        />
      </HubField>
      {SCOPED_PERMISSION_GROUPS.map((group) => (
        <HubCheckboxGroup key={group.id} legend={text.permissionGroupLabel(group.id)}>
          {group.permissions.map((permission) => {
            const notHeld = !held.includes(permission);
            const editable = scopedPermissionEditable(permission, held, initial);
            return (
              <HubCheckbox
                key={permission}
                checked={chosen.includes(permission)}
                disabled={!editable}
                label={text.permissionLabel(permission)}
                description={notHeld ? text.permissionNotHeldHint : undefined}
                data-permission={permission}
                onCheckedChange={(checked) => onToggle(permission, checked)}
              />
            );
          })}
        </HubCheckboxGroup>
      ))}
    </div>
  );
}
