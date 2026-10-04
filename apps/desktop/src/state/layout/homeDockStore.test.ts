import { describe, expect, it, vi } from "vitest";
import { createDefaultUiLayout } from "./schema";
import { createUiLayoutStore } from "./uiLayoutStore";
import { createHomeReorderScope } from "../../features/home/homeReorderScope";
const account = "a".repeat(64);
function setup() { const document = createDefaultUiLayout(account); document.dock.order = [{ kind: "space", spaceId: "b" }]; const replace = vi.fn(async (_accountId: string, _value: string) => {}); const store = createUiLayoutStore({ read: async () => null, replace, remove: async () => {} }); store.setState({ accountId: account, document, hydration: "ready" }); return { store, replace, document }; }
describe("Home reorder commits", () => {
  it("writes the shared Dock document once, retaining its existing format", async () => {
    const { store, replace } = setup();
    expect((await store.getState().dropHomeSpace(account, "new", "b", "before", () => true)).status).toBe("committed");
    expect(replace).toHaveBeenCalledOnce();
    expect(JSON.parse(replace.mock.calls[0][1]).dock.order).toEqual([{ kind: "space", spaceId: "new" }, { kind: "space", spaceId: "b" }]);
  });
  it("does not write after route/permission loss or an account mismatch", async () => {
    const { store, replace, document } = setup();
    await store.getState().dropHomeSpace(account, "new", "b", "before", () => false);
    await store.getState().dropHomeSpace("other", "new", "b", "before", () => true);
    expect(replace).not.toHaveBeenCalled(); expect(store.getState().document).toBe(document);
  });
});

describe("queued Home owner retirement", () => {
  it("refuses an old A request queued behind a write after A to B to A, while a fresh A request commits", async () => {
    const { store, replace } = setup();
    let release!: () => void;
    const barrier = new Promise<void>((resolve) => { release = resolve; });
    replace.mockImplementationOnce(async () => barrier);
    const blocking = store.getState().dropHomeSpace(account, "blocker", "b", "before", () => true);
    await Promise.resolve();
    expect(replace).toHaveBeenCalledOnce();
    const owners = createHomeReorderScope();
    const firstA = owners.activate(account);
    const old = store.getState().dropHomeSpace(account, "stale", "b", "before", () => owners.isCurrent(firstA, account));
    owners.activate("b".repeat(64));
    const currentA = owners.activate(account);
    release();
    expect((await blocking).status).toBe("committed");
    expect((await old).status).toBe("noop");
    expect(replace).toHaveBeenCalledOnce();
    expect(store.getState().document?.dock.order).toEqual([{ kind: "space", spaceId: "blocker" }, { kind: "space", spaceId: "b" }]);
    expect((await store.getState().dropHomeSpace(account, "fresh", "b", "before", () => owners.isCurrent(currentA, account))).status).toBe("committed");
    expect(replace).toHaveBeenCalledTimes(2);
    expect(store.getState().document?.dock.order).toEqual([{ kind: "space", spaceId: "blocker" }, { kind: "space", spaceId: "fresh" }, { kind: "space", spaceId: "b" }]);
  });
});
