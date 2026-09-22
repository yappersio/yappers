import { useEffect, useRef, useState, type FormEvent } from "react";
import { useNavigate } from "react-router";

import { buildScopedSpaceRoute, productLocationState } from "../../app/router/routeDescriptors";
import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";

import { redeemScopedLinkAction } from "./scopedMemberActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";

/**
 * "Join with a link" (ADR 0055 plan slice S7b2c, brief item 2's "for
 * anyone" flow): accepts either an invite or a join link and redeems it
 * through `redeemScopedLinkAction`, which itself routes by the link's own
 * prefix. A native `<dialog>`, the same self-contained platform-modal
 * choice `ScopedNameDialog.tsx` already documents, so this does not need a
 * second registration in the Utility Layer or the compact-surface
 * inventory.
 */
export function ScopedJoinWithLinkDialog({
  accountId,
  open,
  onClose,
}: {
  accountId: string;
  open: boolean;
  onClose(): void;
}) {
  const { messages } = useI18n();
  const navigate = useNavigate();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [linkText, setLinkText] = useState("");
  const [displayName, setDisplayName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  }, [open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (dialog === null) return;
    function handleClose() {
      setLinkText("");
      setDisplayName("");
      setBusy(false);
      setError(null);
      setPending(false);
      onClose();
    }
    dialog.addEventListener("close", handleClose);
    return () => dialog.removeEventListener("close", handleClose);
  }, [onClose]);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = linkText.trim();
    if (trimmed.length === 0) {
      setError(messages.scopedSpaces.joinLinkRequired);
      return;
    }
    setBusy(true);
    setError(null);
    setPending(false);
    const trimmedName = displayName.trim();
    const result = await redeemScopedLinkAction(
      scopedSpaceQueryStore,
      trimmed,
      trimmedName.length > 0 ? trimmedName : null,
    );
    setBusy(false);
    if (result.outcome === "error") {
      setError(messages.scopedSpaces.errorMessage(result.errorCode));
      return;
    }
    if (result.outcome === "requestPending") {
      setPending(true);
      return;
    }
    dialogRef.current?.close();
    void navigate(buildScopedSpaceRoute(result.spaceId), {
      state: productLocationState(accountId),
    });
  }

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-join-link-dialog"
      aria-labelledby="scoped-join-link-dialog-title"
    >
      <form onSubmit={(event) => void handleSubmit(event)}>
        <h2 id="scoped-join-link-dialog-title">{messages.scopedSpaces.joinWithLinkTitle}</h2>
        {pending ? (
          <p role="status" className="scoped-join-link-pending">
            {messages.scopedSpaces.joinRequestPending}
          </p>
        ) : (
          <>
            <HubField label={messages.scopedSpaces.joinLinkLabel} error={error}>
              <textarea
                value={linkText}
                disabled={busy}
                autoFocus
                rows={3}
                onChange={(event) => setLinkText(event.target.value)}
              />
            </HubField>
            <HubField
              label={messages.scopedSpaces.joinDisplayNameLabel}
              hint={messages.scopedSpaces.joinDisplayNameHint}
            >
              <input
                type="text"
                value={displayName}
                disabled={busy}
                maxLength={200}
                onChange={(event) => setDisplayName(event.target.value)}
              />
            </HubField>
          </>
        )}
        <div className="scoped-name-dialog-actions">
          <HubButton
            type="button"
            variant="quiet"
            disabled={busy}
            onClick={() => dialogRef.current?.close()}
          >
            {pending ? messages.scopedSpaces.close : messages.scopedSpaces.cancel}
          </HubButton>
          {!pending && (
            <HubButton type="submit" variant="primary" busy={busy}>
              {busy ? messages.scopedSpaces.joining : messages.scopedSpaces.join}
            </HubButton>
          )}
        </div>
      </form>
    </dialog>
  );
}
