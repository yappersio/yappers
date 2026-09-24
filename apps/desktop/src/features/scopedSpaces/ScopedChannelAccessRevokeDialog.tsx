import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { revokeScopedChannelAccessAction } from "./scopedChannelAccessActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/** The grant a revocation would end, with its grantee's display name. */
export interface ScopedChannelAccessRevokeTarget {
  grantId: string;
  name: string;
}

/**
 * The confirmation a grant's revocation needs before it runs (ADR 0055 plan
 * slice S36c): it names the grantee, says it stops reading the channel unless
 * something else still lets it, and shows the command's typed refusal in
 * place -- the same native `<dialog>` shape as `ScopedRoleDeleteDialog.tsx`,
 * open while `target` is set and closed once the backend confirms the
 * revocation. Escape does nothing while the revocation runs.
 */
export function ScopedChannelAccessRevokeDialog({
  spaceId,
  channelId,
  target,
  onClose,
}: {
  spaceId: string;
  channelId: string;
  target: ScopedChannelAccessRevokeTarget | null;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [busy, setBusy] = useState(false);
  const [errorCode, setErrorCode] = useState<string | null>(null);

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
      setErrorCode(null);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  async function handleConfirm() {
    if (target === null || busy) return;
    setBusy(true);
    setErrorCode(null);
    const result = await revokeScopedChannelAccessAction(
      scopedSpaceQueryStore,
      spaceId,
      channelId,
      target.grantId,
    );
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
      aria-labelledby="scoped-channel-access-revoke-dialog-title"
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      {target !== null && (
        <>
          <h2 id="scoped-channel-access-revoke-dialog-title">
            {text.revokeAccessTitle(target.name)}
          </h2>
          <p className="scoped-moderation-dialog-detail">{text.revokeAccessDetail}</p>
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
              {busy ? text.revokingAccess : text.revokeAccess}
            </HubButton>
          </div>
        </>
      )}
    </dialog>
  );
}
