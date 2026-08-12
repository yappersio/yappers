import { useEffect, useState, type FormEvent } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubButton } from "../../shared/ui/primitive/HubButton";
import { HubField } from "../../shared/ui/primitive/HubField";
import { ModalFrame } from "../../shared/ui/utility/ModalFrame";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { normalizeDockFolderLabel } from "../../state/layout/dockMutations";
import {
  uiLayoutStore,
  useUiLayoutStore,
  type UiLayoutCommitResult,
} from "../../state/layout/uiLayoutStore";
import type { ModalDescriptor } from "../../state/utility/utilityStore";
import {
  settleDockFolderRename,
  type DockFolderRenameAttempt,
  type DockFolderRenameRetryAttempt,
} from "./dockFolderRenameCompletion";

type DockFolderRenameDescriptor = Extract<
  ModalDescriptor,
  { kind: "dock-folder-rename" }
>;

export function DockFolderModalHost({
  sessionId,
  descriptor,
  onClose,
  onInvalidTarget,
}: {
  sessionId: number;
  descriptor: DockFolderRenameDescriptor;
  onClose(): void;
  onInvalidTarget(): void;
}) {
  const { messages } = useI18n();
  const accountId = useUiLayoutStore((state) => state.accountId);
  const hydration = useUiLayoutStore((state) => state.hydration);
  const document = useUiLayoutStore((state) => state.document);
  const target = descriptor.target;
  const isReady =
    accountId === target.accountId &&
    hydration === "ready" &&
    document !== null &&
    document.accountId === target.accountId;
  const folder = isReady ? document?.dock.folders[target.folderId] : undefined;
  const [draft, setDraft] = useState(folder?.label ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<"invalid-name" | "write-failed" | null>(
    null,
  );
  const [failedAttempt, setFailedAttempt] =
    useState<DockFolderRenameRetryAttempt | null>(null);

  useEffect(() => {
    if (hydration === "loading") return;
    if (!isReady || folder === undefined) onInvalidTarget();
  }, [folder, hydration, isReady, onInvalidTarget]);

  if (!isReady || folder === undefined) return null;

  async function finish(
    operation: NonNullable<ReturnType<typeof beginModalAsyncOperation>>,
    result: UiLayoutCommitResult,
    attempt: DockFolderRenameAttempt,
  ) {
    const settlement = settleDockFolderRename(
      result,
      uiLayoutStore.getState(),
      attempt,
    );
    if (settlement === "completed") {
      operation.complete();
      return;
    }
    if (settlement === "retry") {
      if (result.status !== "failed" || result.retryToken === undefined) {
        operation.invalidate();
        return;
      }
      setBusy(false);
      setFailedAttempt({ ...attempt, retryToken: result.retryToken });
      setError("write-failed");
      return;
    }
    operation.invalidate();
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    const label = normalizeDockFolderLabel(draft);
    if (label === null) {
      setError("invalid-name");
      return;
    }
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    const attempt = {
      accountId: target.accountId,
      folderId: target.folderId,
      label,
    };
    setBusy(true);
    setError(null);
    setFailedAttempt(null);
    try {
      await finish(
        operation,
        await uiLayoutStore
          .getState()
          .renameFolder(attempt.folderId, attempt.label),
        attempt,
      );
    } catch {
      setBusy(false);
      setError("write-failed");
    } finally {
      operation.release();
    }
  }

  async function retry() {
    if (busy || failedAttempt === null) return;
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    setBusy(true);
    setError(null);
    try {
      await finish(
        operation,
        await uiLayoutStore.getState().retryWrite(failedAttempt.retryToken),
        failedAttempt,
      );
    } catch {
      setBusy(false);
      setError("write-failed");
    } finally {
      operation.release();
    }
  }

  return (
    <ModalFrame
      titleId="dock-folder-rename-modal-title"
      title={messages.dock.renameGroupTitle}
      closeLabel={messages.common.close}
      busy={busy}
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <form
        className="dock-folder-rename-modal"
        onSubmit={(event) => void submit(event)}
      >
        <HubField
          label={messages.dock.groupName}
          error={
            error === "invalid-name" ? messages.dock.groupNameInvalid : null
          }
        >
          <input
            data-hub-initial-focus=""
            value={draft}
            maxLength={64}
            disabled={busy}
            onChange={(event) => {
              setDraft(event.currentTarget.value);
              setError(null);
              setFailedAttempt(null);
            }}
          />
        </HubField>
        {error === "write-failed" && (
          <p className="form-error" role="alert">
            {messages.dock.groupRenameFailed}
          </p>
        )}
        <div className="dock-folder-rename-modal-actions">
          <HubButton type="submit" variant="primary" busy={busy}>
            {messages.dock.saveGroupName}
          </HubButton>
          <HubButton
            type="button"
            variant="quiet"
            disabled={busy}
            onClick={onClose}
          >
            {messages.common.cancel}
          </HubButton>
          {failedAttempt !== null && (
            <HubButton
              type="button"
              variant="secondary"
              disabled={busy}
              onClick={() => void retry()}
            >
              {messages.common.retry}
            </HubButton>
          )}
        </div>
      </form>
    </ModalFrame>
  );
}
