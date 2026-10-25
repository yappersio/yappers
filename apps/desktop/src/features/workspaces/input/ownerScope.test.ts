import { describe, expect, it } from "vitest";
import { isWorkspaceOwnerCurrent, type WorkspaceOperationOwner, type WorkspaceOwnerStoreState } from "./ownerScope";

/** Represents an Undo/confirmation continuation; observations are read when it completes. */
function pendingWrite() {
  const captured: WorkspaceOperationOwner = { accountId: "account-a", workspaceId: "workspace-1", generation: 0 };
  const live: { current: WorkspaceOperationOwner; mounted: boolean; store: WorkspaceOwnerStoreState } = {
    current: captured,
    mounted: true,
    store: { accountId: "account-a", hydrated: true, activeWorkspaceId: "workspace-1", workspaceExists: true },
  };
  const writes: string[] = [];
  const complete = () => {
    if (isWorkspaceOwnerCurrent(captured, live.current, live.mounted, live.store)) {
      writes.push(`${captured.accountId}/${captured.workspaceId}/private-source-a`);
    }
  };
  return { captured, live, writes, complete };
}

describe("Workspace deferred-action owner", () => {
  it("allows a completion during the same mounted account and workspace visit", () => {
    const pending = pendingWrite();
    pending.complete();
    expect(pending.writes).toEqual(["account-a/workspace-1/private-source-a"]);
  });

  it("does not write account A's captured source into account B's identically named slot", () => {
    const pending = pendingWrite();
    // The store switched first; the rendered owner is intentionally still A.
    pending.live.store.accountId = "account-b";
    pending.complete();
    expect(pending.writes).toEqual([]);
  });

  it("rejects a slot switch before React has rendered the new slot", () => {
    const pending = pendingWrite();
    pending.live.store.activeWorkspaceId = "workspace-2";
    pending.complete();
    expect(pending.writes).toEqual([]);
  });

  it("rejects a completion after leaving and returning to the same slot", () => {
    const pending = pendingWrite();
    pending.live.current = { ...pending.captured, generation: 2 };
    // Account and active slot have both returned to their original values.
    pending.complete();
    expect(pending.writes).toEqual([]);
  });

  it("does not revive an old route visit when its component has unmounted", () => {
    const pending = pendingWrite();
    pending.live.mounted = false;
    pending.complete();
    expect(pending.writes).toEqual([]);
  });

  it("rejects a reset store or a workspace that no longer exists", () => {
    const pending = pendingWrite();
    pending.live.store.hydrated = false;
    pending.complete();
    pending.live.store.hydrated = true;
    pending.live.store.workspaceExists = false;
    pending.complete();
    expect(pending.writes).toEqual([]);
  });

  it("does not confuse a different route instance with the same generation and IDs", () => {
    const pending = pendingWrite();
    pending.live.current = { ...pending.captured };
    pending.complete();
    expect(pending.writes).toEqual([]);
  });
});
