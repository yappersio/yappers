import { TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState, type RefObject } from "react";

import {
  SCOPED_ROLE_NAME_MAX_BYTES,
  type ScopedPermission,
  type ScopedRoleSummary,
} from "../../bridge/scopedRolesBridge";
import { SCOPED_PERMISSIONS } from "../../bridge/scopedValidation";
import { useI18n } from "../../i18n/I18nProvider";
import { clampUtf8Bytes, utf8ByteLength } from "../../shared/format/textLimits";
import { HubFormDialog } from "../../shared/ui/overlay/HubFormDialog";
import { HubCallout } from "../../shared/ui/primitive/HubCallout";
import { HubCheckbox, HubCheckboxGroup } from "../../shared/ui/primitive/HubCheckbox";
import { HubField } from "../../shared/ui/primitive/HubField";
import { HubSwitch } from "../../shared/ui/primitive/HubSwitch";
import { HubTextField } from "../../shared/ui/primitive/HubTextField";

import { ScopedIconField } from "./ScopedIconField";
import { ScopedRoleBadge, roleNameStyle } from "./ScopedRoleName";
import { useRoleColor } from "./useRoleColor";
import { ScopedRoleColorField } from "./ScopedRoleColorField";
import { readRoleColorDraft, roleColorCss } from "./roleColor";
import {
  EMPTY_ROLE_FORM,
  roleFormAllPermissions,
  roleFormDirty,
  roleFormLook,
  roleFormGrantable,
  roleFormValuesOf,
  roleSync,
  type RoleFormValues,
  type RoleSync,
} from "./roleFormModel";
import { defineScopedRoleAction, updateScopedRoleAction } from "./scopedRoleActions";
import { SCOPED_PERMISSION_GROUPS, scopedPermissionEditable, validateScopedRoleName } from "./scopedRoleModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** What the role dialog is open on: a new role, or an existing one to edit. */
export type ScopedRoleDialogTarget = { kind: "create" } | { kind: "edit"; role: ScopedRoleSummary };

function openedRole(target: ScopedRoleDialogTarget | null): ScopedRoleSummary | null {
  return target?.kind === "edit" ? target.role : null;
}

function valuesOf(role: ScopedRoleSummary | null): RoleFormValues {
  return role === null ? EMPTY_ROLE_FORM : roleFormValuesOf(role);
}

/**
 * Create or edit a Space role (design-system 10.5, ADR 0055 plan slice S36b) in a form dialog,
 * open while `target` is set: the role's name, its look (test round 1, T10 -- a colour, a badge
 * and whether its members get a group of their own in the member list) and its permissions as
 * checkboxes in four groups (`ScopedRoleFields`). The dialog closes only once the backend
 * confirms the write; a typed refusal shows in its feedback line, and dismissing it with changes
 * asks first.
 *
 * `roles` is the Space's live role list, which an open edit keeps watching: a role deleted
 * meanwhile says so and cannot be saved; a role changed elsewhere (another device, another
 * manager) is taken over as it stands while the form has no edits of its own, and otherwise warns
 * that saving replaces those changes. A permission lost while editing remains selected and blocks Save until explicitly removed.
 */
export function ScopedRoleDialog({
  spaceId,
  target,
  held,
  roles,
  onClose,
}: {
  spaceId: string;
  target: ScopedRoleDialogTarget | null;
  /** The local account's own permissions in this Space. */
  held: readonly ScopedPermission[];
  /** The Space's roles as they stand now. */
  roles: readonly ScopedRoleSummary[];
  onClose(): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const nameRef = useRef<HTMLInputElement>(null);
  // The last target stays drawn while the dialog plays its exit.
  const [shown, setShown] = useState(target);
  // The role the form's values came from: the one the dialog opened on, then the live one it took over.
  const [opened, setOpened] = useState(() => openedRole(target));
  const [baseline, setBaseline] = useState(() => valuesOf(openedRole(target)));
  const [values, setValues] = useState(baseline);
  const [nameError, setNameError] = useState<string | null>(null);
  const [colorShown, setColorShown] = useState(false);

  useEffect(() => {
    if (target === null) return;
    const role = openedRole(target);
    const initial = valuesOf(role);
    setShown(target);
    setOpened(role);
    setBaseline(initial);
    setValues(initial);
    setNameError(null);
    setColorShown(false);
  }, [target]);

  const live = opened === null ? undefined : roles.find((role) => role.roleId === opened.roleId);
  // A dialog on its way out, its own save included, has nothing to warn about.
  const sync = target === null || opened === null ? "same" : roleSync(opened, live);
  const dirty = roleFormDirty(values, baseline);

  // A role changed elsewhere, with no edits of ours yet: show it as it is now.
  useEffect(() => {
    if (live === undefined || sync !== "changed" || dirty) return;
    const next = roleFormValuesOf(live);
    setOpened(live);
    setBaseline(next);
    setValues(next);
  }, [dirty, live, sync]);

  const permissions = values.permissions;
  const grantable = roleFormGrantable(permissions, held);
  const editing = shown?.kind === "edit";

  return (
    <HubFormDialog
      open={target !== null}
      onClose={onClose}
      title={shown?.kind === "edit" ? text.editRoleTitle(shown.role.name) : text.createRoleTitle}
      size="md"
      mobilePresentation="page"
      initialFocus={nameRef}
      dirty={dirty}
      submitLabel={editing ? text.saveEdit : text.createRole}
      submitDisabled={sync === "deleted" || !grantable}
      feedback={<>
        <ScopedRoleSyncNotice sync={sync} />
        {!grantable && <HubCallout tone="warning" title={text.roleMaskRestrictedTitle}>{text.roleMaskRestricted}</HubCallout>}
      </>}
      onSubmit={async () => {
        if (target === null || sync === "deleted" || !grantable) return;
        const validation = validateScopedRoleName(values.name);
        if (!validation.ok) {
          setNameError(validation.reason === "empty" ? text.roleNameRequired : text.roleNameInvalid);
          return;
        }
        const look = roleFormLook(values);
        if (!look.ok) {
          setColorShown(true);
          return;
        }
        setNameError(null);
        const result =
          target.kind === "create"
            ? await defineScopedRoleAction(
                scopedSpaceQueryStore,
                spaceId,
                validation.name,
                permissions,
                look.look,
              )
            : await updateScopedRoleAction(
                scopedSpaceQueryStore,
                spaceId,
                target.role.roleId,
                validation.name,
                permissions,
                look.look,
              );
        if (!result.ok) return { ok: false, message: text.errorMessage(result.errorCode) };
        onClose();
        return { ok: true };
      }}
    >
      <ScopedRoleFields
        name={values.name}
        onNameChange={(next) => {
          setValues((current) => ({ ...current, name: next }));
          if (nameError !== null) setNameError(null);
        }}
        nameError={nameError}
        nameRef={nameRef}
        colorText={values.colorText}
        onColorTextChange={(next) => setValues((current) => ({ ...current, colorText: next }))}
        colorErrorShown={colorShown}
        onColorBlur={() => setColorShown(true)}
        badge={values.badge}
        onBadgeChange={(next) => setValues((current) => ({ ...current, badge: next }))}
        hoist={values.hoist}
        onHoistChange={(next) => setValues((current) => ({ ...current, hoist: next }))}
        chosen={permissions}
        initial={permissions}
        held={held}
        onAllPermissionsChange={(checked) =>
          setValues((current) => ({
            ...current,
            permissions: roleFormAllPermissions(current.permissions, held, checked),
          }))
        }
        onToggle={(permission, checked) =>
          setValues((current) => {
            const ticked = current.permissions;
            return {
              ...current,
              permissions: checked
                ? ticked.includes(permission)
                  ? ticked
                  : [...ticked, permission]
                : ticked.filter((candidate) => candidate !== permission),
            };
          })
        }
      />
    </HubFormDialog>
  );
}

/**
 * What the role form says about the role it is open on when that role changes underneath it:
 * a deleted one cannot be saved, one changed elsewhere would have those changes replaced by
 * the form's. Nothing while the role is as the form opened it.
 */
export function ScopedRoleSyncNotice({ sync }: { sync: RoleSync }) {
  const { messages } = useI18n();
  const looks = messages.roleLooks;
  if (sync === "same") return null;
  return sync === "deleted" ? (
    <HubCallout tone="danger" icon={<TriangleAlert size={16} />} title={looks.roleDeletedTitle}>
      {looks.roleDeletedDetail}
    </HubCallout>
  ) : (
    <HubCallout tone="warning" icon={<TriangleAlert size={16} />} title={looks.roleChangedTitle}>
      {looks.roleChangedDetail}
    </HubCallout>
  );
}

/**
 * The role form's fields, presentational (the dialog holds the state): the name; the look -- a
 * colour (`ScopedRoleColorField`), a badge (`ScopedIconField`), the switch that gives the role's
 * holders a group of their own in the member list, and a preview of the name as chat draws it;
 * then the twelve permissions in their four groups. A permission the local account does not hold
 * (`held`) cannot be put into a role -- an issuer grants only bits it holds -- so its checkbox is
 * disabled with the reason, unless the role being edited already carries it (`initial`), which
 * can still be taken out (`scopedPermissionEditable`).
 */
export function ScopedRoleFields({
  name,
  onNameChange,
  nameError,
  nameRef,
  colorText,
  onColorTextChange,
  colorErrorShown,
  onColorBlur,
  badge,
  onBadgeChange,
  hoist,
  onHoistChange,
  chosen,
  initial,
  held,
  onAllPermissionsChange,
  onToggle,
}: {
  name: string;
  onNameChange(name: string): void;
  nameError: string | null;
  nameRef?: RefObject<HTMLInputElement | null>;
  /** The custom colour field's text (`readRoleColorDraft`); empty for no colour. */
  colorText: string;
  onColorTextChange(text: string): void;
  /** Whether text that is not a colour shows its error. */
  colorErrorShown: boolean;
  onColorBlur(): void;
  badge: string | null;
  onBadgeChange(badge: string | null): void;
  hoist: boolean;
  onHoistChange(hoist: boolean): void;
  chosen: readonly ScopedPermission[];
  initial: readonly ScopedPermission[];
  held: readonly ScopedPermission[];
  onAllPermissionsChange(checked: boolean): void;
  onToggle(permission: ScopedPermission, checked: boolean): void;
}) {
  const { messages } = useI18n();
  const text = messages.scopedSpaces;
  const looks = messages.roleLooks;
  const colorInvalid = readRoleColorDraft(colorText).kind === "invalid";
  const canSelectAll = SCOPED_PERMISSIONS.every((permission) => held.includes(permission));
  return (
    <div data-scope="space-role-form" data-part="fields"
      className="hub-has-scope hub-scope-space-role-form hub-has-part hub-part-fields"
    >
      <HubField
        label={text.roleNameLabel}
        error={nameError}
        required
        counter={`${utf8ByteLength(name)}/${SCOPED_ROLE_NAME_MAX_BYTES}`}
      >
        <HubTextField
          ref={nameRef}
          value={name}
          maxLength={SCOPED_ROLE_NAME_MAX_BYTES}
          onChange={(event) => onNameChange(clampUtf8Bytes(event.target.value, SCOPED_ROLE_NAME_MAX_BYTES))}
        />
      </HubField>
      <HubField
        label={looks.colorLabel}
        description={looks.colorDescription}
        error={colorInvalid && colorErrorShown ? looks.colorInvalid : null}
      >
        <ScopedRoleColorField
          text={colorText}
          onTextChange={onColorTextChange}
          onBlur={onColorBlur}
        />
      </HubField>
      <HubField label={looks.badgeLabel} description={looks.badgeDescription}>
        <ScopedIconField
          value={badge}
          onValueChange={onBadgeChange}
          words={{
            none: looks.badgeNone,
            choose: looks.badgeChoose,
            change: looks.badgeChange,
            remove: looks.badgeRemove,
            missing: looks.badgeMissing,
          }}
        />
      </HubField>
      <HubSwitch
        checked={hoist}
        onCheckedChange={onHoistChange}
        label={looks.hoistLabel}
        description={looks.hoistDescription}
      />
      <ScopedRolePreview name={name} colorText={colorText} badge={badge} />
      <HubSwitch
        checked={SCOPED_PERMISSIONS.every((permission) => chosen.includes(permission))}
        disabled={!canSelectAll}
        onCheckedChange={onAllPermissionsChange}
        label={text.roleAllPermissions}
        description={
          canSelectAll
            ? text.roleAllPermissionsDetail
            : text.roleAllPermissionsNotHeld
        }
      />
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
                description={
                  notHeld
                    ? text.permissionNotHeldHint
                    : permission === "mirror_space"
                      ? text.mirrorSpacePermissionDescription
                      : undefined
                }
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

/**
 * The role's name as chat draws it -- in the role's colour as it reads in the look on screen,
 * with its badge -- so the owner sees what a colour they picked does here. It says when the
 * colour had to shift to stay readable (`readableRoleColor`).
 */
function ScopedRolePreview({
  name,
  colorText,
  badge,
}: {
  name: string;
  colorText: string;
  badge: string | null;
}) {
  const { messages } = useI18n();
  const draft = readRoleColorDraft(colorText);
  const color = draft.kind === "color" ? draft.color : null;
  const readable = useRoleColor(color);
  const adjusted = color !== null && readable !== roleColorCss(color);
  const shownName = name.trim() === "" ? messages.scopedSpaces.roleNameLabel : name.trim();
  return (
    <div data-scope="role-preview" data-part="root"
      className="hub-has-scope hub-scope-role-preview hub-has-part hub-part-root"
    >
      <span data-scope="role-preview" data-part="label" data-type="caption"
        className="hub-has-scope hub-scope-role-preview hub-has-part hub-part-label"
      >
        {messages.roleLooks.previewLabel}
      </span>
      <span data-scope="role-preview" data-part="sample" data-type="author"
        className="hub-has-scope hub-scope-role-preview hub-has-part hub-part-sample"
      >
        <span data-user-text="" style={roleNameStyle(readable)}>
          {shownName}
        </span>
        {badge !== null && (
          <ScopedRoleBadge badge={badge} roleName={shownName} color={readable} />
        )}
      </span>
      {adjusted && (
        <p data-scope="role-preview" data-part="note" data-type="caption"
          className="hub-has-scope hub-scope-role-preview hub-has-part hub-part-note"
        >
          {messages.roleLooks.previewAdjusted}
        </p>
      )}
    </div>
  );
}
