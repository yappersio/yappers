import { describe, expect, it, vi } from "vitest";

import { createDefaultUiLayout } from "../../state/layout/schema";
import { createFolderArtLayoutSync } from "./folderArtLifecycle";
import { createFolderArtStore, FOLDER_ART_STORAGE_PREFIX, folderArtForAccount } from "./folderArtStore";

function setup() {
  const rows = new Map<string, string>();
  const read = vi.fn((key: string) => rows.get(key) ?? null);
  const store = createFolderArtStore(() => ({ getItem: read, setItem: (key, value) => { rows.set(key, value); } }));
  const document = createDefaultUiLayout("a");
  document.dock.folders.f1 = { label: "Folder", children: [] };
  const state = { accountId: "a", hydration: "ready" as const, document };
  const sync = createFolderArtLayoutSync("a", store);
  return { rows, read, store, state, sync };
}

describe("folder art committed-layout lifecycle", () => {
  it("does not parse photos again for unrelated appearance/canvas/error-only layout updates", () => {
    const { sync, state, read } = setup();
    sync.sync(state);
    sync.sync({ ...state });
    sync.sync({ ...state, document: { ...state.document, layoutRevision: 2 } });
    expect(read).toHaveBeenCalledTimes(1);
  });
  it("clears stale account drafts in memory while loading, without pruning their stored images", () => {
    const { sync, store, state, rows } = setup();
    sync.sync(state);
    store.getState().set("a", "f1", { kind: "icon", iconId: "crown" });
    expect(folderArtForAccount(store.getState(), "b", "f1")).toBeUndefined();
    sync.sync({ accountId: "b", hydration: "loading", document: null });
    expect(store.getState().accountId).toBeNull();
    expect(folderArtForAccount(store.getState(), "a", "f1")).toBeUndefined();
    expect(rows.get(`${FOLDER_ART_STORAGE_PREFIX}a`)).toContain("crown");
  });
  it("prunes only after a ready committed folder removal and releases only its own account", () => {
    const { sync, store, state, rows } = setup();
    sync.sync(state);
    store.getState().set("a", "f1", { kind: "icon", iconId: "crown" });
    sync.sync({ ...state, document: { ...state.document, dock: { ...state.document.dock, folders: {} } } });
    expect(rows.get(`${FOLDER_ART_STORAGE_PREFIX}a`)).toBe("{}");
    store.getState().hydrate("b", ["f1"]);
    sync.release();
    expect(store.getState().accountId).toBe("b");
  });
});
