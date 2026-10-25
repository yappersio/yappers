/** An immutable route visit. A new visit gets a new object, even when slot IDs repeat. */
export interface WorkspaceOperationOwner {
  readonly accountId: string;
  readonly workspaceId: string;
  readonly generation: number;
}

export interface WorkspaceOwnerStoreState {
  accountId: string | null;
  hydrated: boolean;
  activeWorkspaceId: string;
  workspaceExists: boolean;
}

/** Read the store at completion time: React may not yet have observed an account/slot switch. */
export function isWorkspaceOwnerCurrent(
  captured: WorkspaceOperationOwner,
  current: WorkspaceOperationOwner,
  mounted: boolean,
  store: WorkspaceOwnerStoreState,
): boolean {
  return mounted && current === captured && store.hydrated && store.accountId === captured.accountId
    && store.activeWorkspaceId === captured.workspaceId && store.workspaceExists;
}
