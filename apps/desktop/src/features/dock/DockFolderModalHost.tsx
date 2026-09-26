// Renaming a switcher group (design-system 9.5, 7.4): the Dock document's
// `dock-folder-rename` modal on the one-field prompt dialog. The name is
// checked on submit; saving runs as the Utility Layer modal's async
// operation, so the dialog stays locked until the write settles. A failed
// write shows in the dialog's feedback slot, and submitting the same name
// again retries that write through its retry token.

import { useEffect, useRef } from "react";

import { useI18n } from "../../i18n/I18nProvider";
import { HubPromptDialog } from "../../shared/ui/overlay/HubPromptDialog";
import type { FormSubmitResult } from "../../shared/ui/overlay/HubFormDialog";
import { beginModalAsyncOperation } from "../../shared/utility/modalAsyncOperation";
import { normalizeDockFolderLabel } from "../../state/layout/dockMutations";
import { uiLayoutStore, useUiLayoutStore } from "../../state/layout/uiLayoutStore";
import type { ModalDescriptor } from "../../state/utility/utilityStore";
import { settleDockFolderRename, type DockFolderRenameRetryAttempt } from "./dockFolderRenameCompletion";

type DockFolderRenameDescriptor = Extract<ModalDescriptor, { kind: "dock-folder-rename" }>;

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
  const failed = useRef<DockFolderRenameRetryAttempt | null>(null);
  const target = descriptor.target;
  const isReady =
    accountId === target.accountId &&
    hydration === "ready" &&
    document !== null &&
    document.accountId === target.accountId;
  const folder = isReady ? document?.dock.folders[target.folderId] : undefined;

  useEffect(() => {
    if (hydration === "loading") return;
    if (!isReady || folder === undefined) onInvalidTarget();
  }, [folder, hydration, isReady, onInvalidTarget]);

  if (!isReady || folder === undefined) return null;

  async function submit(value: string): Promise<FormSubmitResult> {
    const label = normalizeDockFolderLabel(value);
    if (label === null) return { ok: false, message: messages.dock.groupNameInvalid };
    const operation = beginModalAsyncOperation(sessionId);
    if (operation === null) return;
    const attempt = { accountId: target.accountId, folderId: target.folderId, label };
    const retry = failed.current !== null && failed.current.label === label ? failed.current : null;
    try {
      const store = uiLayoutStore.getState();
      const result =
        retry === null ? await store.renameFolder(attempt.folderId, label) : await store.retryWrite(retry.retryToken);
      const settlement = settleDockFolderRename(result, uiLayoutStore.getState(), attempt);
      if (settlement === "completed") {
        operation.complete();
        return;
      }
      if (settlement === "retry" && result.status === "failed" && result.retryToken !== undefined) {
        failed.current = { ...attempt, retryToken: result.retryToken };
        operation.release();
        return { ok: false, message: messages.dock.groupRenameFailed };
      }
      operation.invalidate();
      return;
    } catch {
      operation.release();
      return { ok: false, message: messages.dock.groupRenameFailed };
    }
  }

  return (
    <HubPromptDialog
      open
      onClose={onClose}
      title={messages.dock.renameGroupTitle}
      titleId="dock-folder-rename-modal-title"
      fieldLabel={messages.dock.groupName}
      value={folder.label}
      maxLength={64}
      validate={(value) => (normalizeDockFolderLabel(value) === null ? messages.dock.groupNameInvalid : null)}
      submitLabel={messages.dock.saveGroupName}
      onSubmit={submit}
    />
  );
}
