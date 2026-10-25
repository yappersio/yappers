import { describe, expect, it } from "vitest";

import { createDefaultUiLayout, parseUiLayoutDocument } from "./schema";

const ACCOUNT = "a".repeat(64);

describe("folder storage and retired Canvas disposal", () => {
  it("the current reader rejects unknown root and dock sync keys", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    expect(parseUiLayoutDocument(current, ACCOUNT)).not.toBeNull();
    expect(parseUiLayoutDocument({ ...current, syncedDock: {} }, ACCOUNT)).toBeNull();
    expect(parseUiLayoutDocument({ ...current, dock: { ...current.dock, syncedFolders: {} } }, ACCOUNT))
      .toBeNull();
  });

  it("the current folder reader rejects an added icon or photo field", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    const folder = { label: "Friends", children: [] };
    const dock = { ...current.dock, order: [{ kind: "folder", folderId: "folder-1" }],
      folders: { "folder-1": folder } };
    expect(parseUiLayoutDocument({ ...current, dock }, ACCOUNT)).not.toBeNull();
    for (const visual of [{ icon: "users" }, { photo: "managed-photo" }]) {
      expect(parseUiLayoutDocument({ ...current, dock: { ...dock,
        folders: { "folder-1": { ...folder, ...visual } } } }, ACCOUNT)).toBeNull();
    }
  });

  it("the current dock reader rejects a stored canvas reference", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    expect(parseUiLayoutDocument({ ...current,
      dock: { ...current.dock, order: [{ kind: "canvas", canvasId: "canvas-1" }] } }, ACCOUNT))
      .toBeNull();
  });

  it("discards all retired Canvas payloads without interpreting old pane sources", () => {
    const current = createDefaultUiLayout(ACCOUNT);
    for (const retired of [null, { legacy: { source: { type: "space-channel" } } }, ["malformed"]]) {
      const parsed = parseUiLayoutDocument({ ...current, messages: { ...current.messages,
        lastDestination: { type: "canvas", canvasId: "old" }, canvasOrder: ["old"], canvases: retired } }, ACCOUNT);
      expect(parsed).toEqual(current);
    }
  });
});
