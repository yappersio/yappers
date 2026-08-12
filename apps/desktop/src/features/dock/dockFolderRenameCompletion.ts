import type {
  UiLayoutCommitResult,
  UiLayoutRetryToken,
  UiLayoutState,
} from "../../state/layout/uiLayoutStore";

export type DockFolderRenameAttempt = {
  accountId: string;
  folderId: string;
  label: string;
};

export type DockFolderRenameRetryAttempt = DockFolderRenameAttempt & {
  retryToken: UiLayoutRetryToken;
};

export type DockFolderRenameSettlement =
  "completed" | "retry" | "invalid-target-or-system";

export function isDockFolderRenameCommitted(
  state: Pick<UiLayoutState, "accountId" | "document" | "hydration">,
  attempt: DockFolderRenameAttempt,
): boolean {
  return (
    state.accountId === attempt.accountId &&
    state.hydration === "ready" &&
    state.document?.accountId === attempt.accountId &&
    state.document.dock.folders[attempt.folderId]?.label === attempt.label
  );
}

export function settleDockFolderRename(
  result: UiLayoutCommitResult,
  state: Pick<UiLayoutState, "accountId" | "document" | "hydration">,
  attempt: DockFolderRenameAttempt,
): DockFolderRenameSettlement {
  if (
    isDockFolderRenameCommitted(state, attempt) &&
    (result.status === "committed" || result.status === "noop")
  ) {
    return "completed";
  }
  return result.status === "failed" && result.retryToken !== undefined
    ? "retry"
    : "invalid-target-or-system";
}
