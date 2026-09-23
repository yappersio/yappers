import { useEffect, useRef, useState } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";

import { runScopedModerationAction, type ScopedModerationTarget } from "./scopedModerationActions";
import { scopedSpaceQueryStore } from "./scopedSpaceQueryStore";
import { scopedAccountIdPrefix } from "./scopedSpaceViewModel";

/** One confirmation's text: its title, what the action means, its button's idle and busy labels, and the button's tone -- `danger` for everything that takes something away. */
interface ScopedModerationCopy {
  title: string;
  detail: string;
  confirm: string;
  busy: string;
  tone: "danger" | "primary";
}

/**
 * The confirmation a kick, ban or leave needs before it runs (ADR 0055 plan
 * slice S36a): it names the member a kick or ban would remove, or asks the
 * local account to confirm its own leave, and shows the command's typed error
 * in place the way `ScopedNameDialog.tsx` shows its own. A native `<dialog>`,
 * the same self-contained platform-modal choice that file documents, open
 * while `target` is set; closing it -- Cancel, Escape, or a confirmed action
 * that succeeded -- calls `onClose`, which clears `target`. Escape does
 * nothing while the action runs, so its result always lands in the open
 * dialog. ADR 0055 plan slice S36b: the owner's "Make Admin" and "Remove
 * Admin" confirm here too, naming the member.
 */
export function ScopedModerationDialog({
  spaceId,
  target,
  onClose,
}: {
  spaceId: string;
  target: ScopedModerationTarget | null;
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
    const result = await runScopedModerationAction(scopedSpaceQueryStore, spaceId, target);
    setBusy(false);
    if (!result.ok) {
      setErrorCode(result.errorCode);
      return;
    }
    dialogRef.current?.close();
  }

  const text = messages.scopedSpaces;

  function copyFor(chosen: ScopedModerationTarget): ScopedModerationCopy {
    switch (chosen.kind) {
      case "kick":
        return {
          title: text.removeMemberTitle(scopedAccountIdPrefix(chosen.accountId)),
          detail: text.removeMemberDetail,
          confirm: text.removeMember,
          busy: text.removingMember,
          tone: "danger",
        };
      case "ban":
        return {
          title: text.banMemberTitle(scopedAccountIdPrefix(chosen.accountId)),
          detail: text.banMemberDetail,
          confirm: text.banMember,
          busy: text.banningMember,
          tone: "danger",
        };
      case "leave":
        return {
          title: text.leaveSpaceTitle,
          detail: text.leaveSpaceDetail,
          confirm: text.leaveSpace,
          busy: text.leavingSpace,
          tone: "danger",
        };
      case "appointAdmin":
        return {
          title: text.makeAdminTitle(scopedAccountIdPrefix(chosen.accountId)),
          detail: text.makeAdminDetail,
          confirm: text.makeAdmin,
          busy: text.makingAdmin,
          tone: "primary",
        };
      case "removeAdmin":
        return {
          title: text.removeAdminTitle(scopedAccountIdPrefix(chosen.accountId)),
          detail: text.removeAdminDetail,
          confirm: text.removeAdmin,
          busy: text.removingAdmin,
          tone: "danger",
        };
    }
  }

  const copy = target === null ? null : copyFor(target);

  return (
    <dialog
      ref={dialogRef}
      className="scoped-name-dialog scoped-moderation-dialog"
      aria-labelledby="scoped-moderation-dialog-title"
      onCancel={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      {copy !== null && (
        <>
          <h2 id="scoped-moderation-dialog-title">{copy.title}</h2>
          <p className="scoped-moderation-dialog-detail">{copy.detail}</p>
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
              variant={copy.tone}
              busy={busy}
              onClick={() => void handleConfirm()}
            >
              {busy ? copy.busy : copy.confirm}
            </HubButton>
          </div>
        </>
      )}
    </dialog>
  );
}
