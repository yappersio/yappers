import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import type { ScopedPermission, ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";

import { defineScopedRoleAction, updateScopedRoleAction } from "./scopedRoleActions";
import {
  SCOPED_PERMISSION_GROUPS,
  scopedPermissionEditable,
  validateScopedRoleName,
} from "./scopedRoleModel";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** What the role dialog is open on: a new role, or an existing one to edit. */
export type ScopedRoleDialogTarget = { kind: "create" } | { kind: "edit"; role: ScopedRoleSummary };

const NO_PERMISSIONS: readonly ScopedPermission[] = [];

function initialName(target: ScopedRoleDialogTarget | null): string {
  return target?.kind === "edit" ? target.role.name : "";
}

function initialPermissions(target: ScopedRoleDialogTarget | null): readonly ScopedPermission[] {
  return target?.kind === "edit" ? target.role.permissions : NO_PERMISSIONS;
}

/**
 * Create and edit a Space role in one form (ADR 0055 plan slice S36b): its
 * name, and the twelve permissions as checkboxes grouped General, Voice,
 * Moderation and Management (`SCOPED_PERMISSION_GROUPS`). A permission the
 * local account does not hold (`held`) cannot be put into a role -- the
 * protocol lets an issuer grant only bits it holds -- so its checkbox is
 * disabled with a hint, unless the role being edited already carries it,
 * which can still be taken out (`scopedPermissionEditable`). A native
 * `<dialog>` like `ScopedModerationDialog.tsx`, open while `target` is set;
 * it closes only once the backend confirms the write, and shows the command's
 * typed refusal in place otherwise. Escape does nothing while the write runs.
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
  const idPrefix = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [name, setName] = useState(() => initialName(target));
  const [chosen, setChosen] = useState<readonly ScopedPermission[]>(() =>
    initialPermissions(target),
  );
  const [busy, setBusy] = useState(false);
  const [nameError, setNameError] = useState<string | null>(null);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  useEffect(() => {
    setName(initialName(target));
    setChosen(initialPermissions(target));
    setBusy(false);
    setNameError(null);
    setErrorCode(null);
  }, [target]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    if (target !== null && !dialog.open) dialog.showModal();
    if (target === null && dialog.open) dialog.close();
  }, [target]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    function handleClose() {
      setBusy(false);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  const text = messages.scopedSpaces;
  const initial = initialPermissions(target);

  function toggle(permission: ScopedPermission, checked: boolean) {
    setChosen((current) =>
      checked
        ? current.includes(permission)
          ? current
          : [...current, permission]
        : current.filter((candidate) => candidate !== permission),
    );
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (target === null || busy) return;
    const validation = validateScopedRoleName(name);
    if (!validation.ok) {
      setNameError(validation.reason === "empty" ? text.roleNameRequired : text.roleNameInvalid);
      return;
    }
    setBusy(true);
    setNameError(null);
    setErrorCode(null);
    const result =
      target.kind === "create"
        ? await defineScopedRoleAction(scopedSpaceQueryStore, spaceId, validation.name, chosen)
        : await updateScopedRoleAction(
            scopedSpaceQueryStore,
            spaceId,
            target.role.roleId,
            validation.name,
            chosen,
          );
    setBusy(false);
    if (!result.ok) {
      setErrorCode(result.errorCode);
      return;
    }
    dialogRef.current?.close();
  }

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-role-dialog"
      aria-labelledby={`${idPrefix}-title`}
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      {target !== null && (
        <form onSubmit={(event) => void handleSubmit(event)}>
          <h2 id={`${idPrefix}-title`}>
            {target.kind === "create" ? text.createRoleTitle : text.editRoleTitle(target.role.name)}
          </h2>
          <HubField label={text.roleNameLabel} error={nameError}>
            <input
              type="text"
              value={name}
              maxLength={200}
              disabled={busy}
              autoFocus
              onChange={(event) => setName(event.target.value)}
            />
          </HubField>
          {SCOPED_PERMISSION_GROUPS.map((group) => (
            <fieldset key={group.id} className="scoped-role-permission-group" disabled={busy}>
              <legend>{text.permissionGroupLabel(group.id)}</legend>
              {group.permissions.map((permission) => {
                const hintId = `${idPrefix}-${permission}-hint`;
                const notHeld = !held.includes(permission);
                const editable = scopedPermissionEditable(permission, held, initial);
                return (
                  <div key={permission} className="scoped-role-permission">
                    <label
                      className="scoped-role-permission-option"
                      data-disabled={editable ? undefined : "true"}
                    >
                      <input
                        type="checkbox"
                        checked={chosen.includes(permission)}
                        disabled={!editable}
                        aria-describedby={notHeld ? hintId : undefined}
                        onChange={(event) => toggle(permission, event.target.checked)}
                      />
                      {text.permissionLabel(permission)}
                    </label>
                    {notHeld && (
                      <span id={hintId} className="scoped-role-permission-hint">
                        {text.permissionNotHeldHint}
                      </span>
                    )}
                  </div>
                );
              })}
            </fieldset>
          ))}
          {errorCode !== null && (
            <p className="scoped-role-dialog-error" role="alert">
              {text.errorMessage(errorCode)}
            </p>
          )}
          <div className="scoped-name-dialog-actions">
            <HubButton
              type="button"
              variant="quiet"
              disabled={busy}
              onClick={() => dialogRef.current?.close()}
            >
              {text.cancel}
            </HubButton>
            <HubButton type="submit" variant="primary" busy={busy}>
              {target.kind === "create"
                ? busy
                  ? text.creating
                  : text.createRole
                : busy
                  ? text.editSaving
                  : text.saveEdit}
            </HubButton>
          </div>
        </form>
      )}
    </dialog>
  );
}
