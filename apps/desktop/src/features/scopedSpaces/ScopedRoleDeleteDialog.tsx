import { useEffect, useRef, useState } from "react";

import type { ScopedRoleSummary } from "../../bridge/scopedRolesBridge";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { deleteScopedRoleAction } from "./scopedRoleActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * The confirmation a role's deletion needs before it runs (ADR 0055 plan
 * slice S36b): it names the role, says a deletion ends every assignment of it
 * for good, and shows the command's typed refusal in place -- the same native
 * `<dialog>` shape as `ScopedModerationDialog.tsx`, open while `role` is set
 * and closed once the backend confirms the deletion. Escape does nothing
 * while the deletion runs.
 */
export function ScopedRoleDeleteDialog({
  spaceId,
  role,
  onClose,
}: {
  spaceId: string;
  role: ScopedRoleSummary | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    if (role !== null && !dialog.open) dialog.showModal();
    if (role === null && dialog.open) dialog.close();
  }, [role]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    function handleClose() {
      setBusy(false);
      setErrorCode(null);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  async function handleConfirm() {
    if (role === null || busy) return;
    setBusy(true);
    setErrorCode(null);
    const result = await deleteScopedRoleAction(scopedSpaceQueryStore, spaceId, role.roleId);
    setBusy(false);
    if (!result.ok) {
      setErrorCode(result.errorCode);
      return;
    }
    dialogRef.current?.close();
  }

  const text = messages.scopedSpaces;

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-moderation-dialog"
      aria-labelledby="scoped-role-delete-dialog-title"
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      {role !== null && (
        <>
          <h2 id="scoped-role-delete-dialog-title">{text.deleteRoleTitle(role.name)}</h2>
          <p className="scoped-moderation-dialog-detail">{text.deleteRoleDetail}</p>
          {errorCode !== null && (
            <p className="scoped-moderation-dialog-error" role="alert">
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
            <HubButton
              type="button"
              variant="danger"
              busy={busy}
              onClick={() => void handleConfirm()}
            >
              {busy ? text.deleting : text.deleteRole}
            </HubButton>
          </div>
        </>
      )}
    </dialog>
  );
}
