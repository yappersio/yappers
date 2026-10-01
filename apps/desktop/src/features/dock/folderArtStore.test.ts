import { describe, expect, it } from "vitest";

import { createFolderArtStore, FOLDER_ART_STORAGE_PREFIX, parseFolderArt } from "./folderArtStore";

function photo(side = 128) {
  const bytes = new Uint8Array(33);
  bytes.set([137, 80, 78, 71, 13, 10, 26, 10]);
  bytes.set([73, 72, 68, 82], 12);
  new DataView(bytes.buffer).setUint32(8, 13);
  new DataView(bytes.buffer).setUint32(16, side);
  new DataView(bytes.buffer).setUint32(20, side);
  return { kind: "photo" as const, url: `data:image/png;base64,${btoa(String.fromCharCode(...bytes))}` };
}
function setup() {
  const rows = new Map<string, string>();
  let fail = false;
  const store = createFolderArtStore(() => ({ getItem: (key) => rows.get(key) ?? null,
    setItem: (key, value) => { if (fail) throw new Error("quota"); rows.set(key, value); } }));
  return { rows, store, fail: () => { fail = true; } };
}

describe("local folder artwork", () => {
  it("stores bounded PNG and icon choices separately from the unchanged layout document", () => {
    const { store, rows } = setup();
    store.getState().hydrate("account-a", ["f1", "f2"]);
    expect(store.getState().set("account-a", "f1", photo())).toBe(true);
    expect(store.getState().set("account-a", "f2", { kind: "icon", iconId: "crown" })).toBe(true);
    expect([...rows.keys()]).toEqual([`${FOLDER_ART_STORAGE_PREFIX}account-a`]);
    store.getState().hydrate("account-a", ["f1", "f2"]);
    expect(store.getState().entries.f1).toEqual(photo());
  });
  it("isolates accounts and rejects late results for another account or a removed folder", () => {
    const { store } = setup();
    store.getState().hydrate("a", ["f1"]);
    store.getState().set("a", "f1", photo());
    store.getState().hydrate("b", ["f1"]);
    expect(store.getState().entries.f1).toBeUndefined();
    expect(store.getState().set("a", "f1", photo())).toBe(false);
    store.getState().hydrate("b", []);
    expect(store.getState().set("b", "f1", photo())).toBe(false);
  });
  it("prunes orphaned artwork only for the hydrated account and preserves other accounts", () => {
    const { store, rows } = setup();
    const other = `${FOLDER_ART_STORAGE_PREFIX}b`;
    rows.set(other, JSON.stringify({ f1: photo() }));
    store.getState().hydrate("a", ["f1"]);
    store.getState().set("a", "f1", photo());
    store.getState().hydrate("a", []);
    expect(store.getState().entries.f1).toBeUndefined();
    expect(rows.get(`${FOLDER_ART_STORAGE_PREFIX}a`)).toBe("{}");
    expect(rows.get(other)).toBe(JSON.stringify({ f1: photo() }));
  });
  it("keeps the previous photo when saving fails instead of silently accepting a session-only asset", () => {
    const { store, fail } = setup();
    store.getState().hydrate("a", ["f1"]);
    store.getState().set("a", "f1", photo());
    fail();
    expect(store.getState().set("a", "f1", { kind: "icon", iconId: "crown" })).toBe(false);
    expect(store.getState().entries.f1).toEqual(photo());
  });
  it("rejects unsafe media URLs, extra fields and decoded dimensions beyond the crop budget", () => {
    expect(parseFolderArt(photo())).toEqual(photo());
    for (const value of [photo(100_000), { kind: "photo", url: "javascript:alert(1)" },
      { ...photo(), path: "private" }, { kind: "icon", iconId: "<script>" }]) expect(parseFolderArt(value)).toBeNull();
  });
  it("rejects a map beyond the read budget and keeps the previous persisted artwork", () => {
    const { store, rows } = setup();
    const bytes = new Uint8Array(192 * 1_024);
    bytes.set([137, 80, 78, 71, 13, 10, 26, 10]);
    bytes.set([73, 72, 68, 82], 12);
    const view = new DataView(bytes.buffer);
    view.setUint32(8, 13); view.setUint32(16, 128); view.setUint32(20, 128);
    let raw = "";
    for (const byte of bytes) raw += String.fromCharCode(byte);
    const art = { kind: "photo" as const, url: `data:image/png;base64,${btoa(raw)}` };
    const folders = Array.from({ length: 32 }, (_, index) => `f${index}`);
    const previous = JSON.stringify(Object.fromEntries(folders.slice(0, 31).map((id) => [id, art])));
    rows.set(`${FOLDER_ART_STORAGE_PREFIX}a`, previous);
    store.getState().hydrate("a", folders);
    expect(store.getState().set("a", "f31", art)).toBe(false);
    expect(rows.get(`${FOLDER_ART_STORAGE_PREFIX}a`)).toBe(previous);
    expect(store.getState().entries.f31).toBeUndefined();
  });
});
