import { afterEach, describe, expect, it, vi } from "vitest";

import { useSlot } from "../../../test/scopedStorage";

const SLOT_A = "0123456789abcdef";
const SLOT_B = "fedcba9876543210";
const ACCOUNT = "a".repeat(64);

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("workspace storage per account", () => {
  it("does not show account A's workspaces to account B, even under the same account id", async () => {
    const local = useSlot(SLOT_A);
    vi.resetModules();
    const a = await import("./workspaceStore");
    a.workspaceStore.hydrate(ACCOUNT);
    const id = a.workspaceStore.getSnapshot().document.activeWorkspaceId;
    expect(a.workspaceStore.renameWorkspace(id, "Night shift")).toBe(true);
    expect(a.workspaceStore.active().name).toBe("Night shift");

    useSlot(SLOT_B, local);
    vi.resetModules();
    const b = await import("./workspaceStore");
    b.workspaceStore.hydrate(ACCOUNT);
    expect(b.workspaceStore.getSnapshot().error).toBeNull();
    const { createWorkspaceDocument } = await import("./persistence");
    expect(b.workspaceStore.getSnapshot().document).toEqual(createWorkspaceDocument());
  });
});
